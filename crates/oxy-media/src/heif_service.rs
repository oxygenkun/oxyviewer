mod dct_cache;
mod store_observer;
mod tile_cache;
pub use store_observer::HeifStoreUsage;

use crate::types::{
    HeifBackendKind, HeifCapabilities, HeifDecodeSession, HeifDecodeStatus, HeifDiagnostics,
    HeifTilePayload,
};
use crate::{
    MediaError,
    backends::libheif,
    control::CancellationToken,
    decode_control::{DecodePriority, acquire_decode, try_acquire_heif_session_cache_write},
    pipeline::heif::{
        BackendExecutionError, HeifBackend as PlannedHeifBackend, HeifBackendPlan, HeifOperation,
        capabilities as backend_capabilities, execute_backend_plan_with_fallback_policy,
        format_attempt_diagnostics, probe_backend_plan,
    },
};
use image::{DynamicImage, RgbaImage};
use std::{
    cell::Cell,
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

#[cfg(target_os = "windows")]
pub const DEFAULT_TILE_SIZE: u32 = 1_024;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub const DEFAULT_TILE_SIZE: u32 = 512;
#[derive(Debug, Clone)]
pub struct HeifTile {
    pub width: u32,
    pub height: u32,
    pub payload: HeifTileData,
}

#[derive(Debug, Clone)]
pub enum HeifTileData {
    Rgba { stride: u32, bytes: Arc<[u8]> },
    Jpeg(Arc<[u8]>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeifTileAccess {
    /// The protocol can read a tile repeatedly until the session changes.
    Shared,
    /// One native consumer removes each tile as it prepares the upload.
    Take,
}

#[derive(Clone)]
enum StoredTile {
    Ready(HeifTile),
    // Keep the independently cropped buffer movable until the native reader
    // takes it. A concurrent tile() lookup can still borrow the original RGBA.
    #[cfg(any(target_os = "macos", windows))]
    Native(Arc<RgbaImage>),
    // The published coordinates address the exact pixels used for the
    // Display cache. No tile-sized allocation until the native reader runs.
    Display {
        image: Arc<DynamicImage>,
        width: u32,
        height: u32,
    },
}

impl StoredTile {
    #[cfg(any(target_os = "macos", windows))]
    fn native_crop(
        image: &RgbaImage,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> Result<Self, MediaError> {
        let rgba = crop_rgba_bytes(image, x, y, width, height, false);
        let pixels =
            RgbaImage::from_raw(width, height, rgba).ok_or(MediaError::InvalidMediaRequest)?;
        Ok(Self::Native(Arc::new(pixels)))
    }

    fn into_tile(self, x: u32, y: u32) -> HeifTile {
        match self {
            Self::Ready(tile) => tile,
            #[cfg(any(target_os = "macos", windows))]
            Self::Native(pixels) => rgba_tile(
                pixels.width(),
                pixels.height(),
                Arc::from(pixels.as_raw().as_slice()),
            ),
            Self::Display {
                image,
                width,
                height,
            } => crop_rgba_rect(
                image.as_rgba8().expect("display RGBA"),
                x,
                y,
                width,
                height,
                false,
            ),
        }
    }

    fn into_frame(self, x: u32, y: u32) -> Result<image::Frame, MediaError> {
        match self {
            Self::Ready(tile) => crate::tile_pixels(tile).map(crate::into_bgra_frame),
            #[cfg(any(target_os = "macos", windows))]
            Self::Native(pixels) => Ok(crate::into_bgra_frame(Arc::unwrap_or_clone(pixels))),
            Self::Display {
                image,
                width,
                height,
            } => {
                crate::copy_bgra_frame(image.as_rgba8().expect("display RGBA"), x, y, width, height)
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct HeifTilePublication {
    pub session_id: String,
    pub generation: u64,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub payload: HeifTilePayload,
}

#[derive(Default)]
struct ServiceState {
    active: Option<ActiveSession>,
    tiles: HashMap<(String, u64, u32, u32), StoredTile>,
    observer: Option<Box<store_observer::Observer>>,
}

struct ActiveSession {
    id: String,
    generation: u64,
    access: HeifTileAccess,
    path: PathBuf,
    decode_path: PathBuf,
    source_revision: crate::cache::SourceRevision,
    display_sharpening: bool,
    cancellation: CancellationToken,
    backend_plan: HeifBackendPlan,
}

enum SessionDecode {
    Image {
        image: DynamicImage,
        codec: &'static str,
        presentation: crate::cache::ArtifactPresentation,
    },
    #[cfg(target_os = "windows")]
    PublishedTiles,
}

#[derive(Default)]
pub struct HeifDecodeService {
    next_session: AtomicU64,
    state: Mutex<ServiceState>,
    publication: Mutex<()>,
}

impl HeifDecodeService {
    pub fn capabilities(&self) -> Vec<HeifCapabilities> {
        backend_capabilities()
    }

    pub fn begin(
        &self,
        path: &Path,
        cache_dir: &Path,
        generation: u64,
        display_sharpening: bool,
    ) -> Result<HeifDecodeSession, MediaError> {
        self.begin_cancellable(
            path,
            cache_dir,
            generation,
            display_sharpening,
            CancellationToken::default().with_wait_signal(),
        )
    }

    pub fn begin_cancellable(
        &self,
        path: &Path,
        cache_dir: &Path,
        generation: u64,
        display_sharpening: bool,
        cancellation: CancellationToken,
    ) -> Result<HeifDecodeSession, MediaError> {
        if cancellation.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        // Capture the identity before any source probing or decode. Session
        // pixels may be persisted after a dwell, but always retain this fence.
        let source_revision = crate::cache::SourceRevision::observe(path)?;
        let display_sharpening =
            crate::formats::heif::quirks::sony::display_sharpening(path, display_sharpening);
        if cancellation.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        let size = libheif::dimensions(path)?;
        if cancellation.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        let cached = crate::pipeline::heif::artifact::cached_heif_full_display(
            path,
            cache_dir,
            display_sharpening,
        )?;
        // A matching artifact already contains the requested sharpening.
        let apply_sharpening = display_sharpening && cached.is_none();
        let (decode_path, backend_plan) = cached.map_or_else(
            || {
                (
                    path.to_owned(),
                    probe_backend_plan(path, HeifOperation::Session),
                )
            },
            |result| (result.path, HeifBackendPlan::cached_artifact()),
        );
        let selected_backend = backend_plan.first();
        // FFmpeg may read the source to count tiles. Probe before taking
        // publication and state locks, then recheck selection under the locks.
        let backend = selected_backend.kind();
        #[cfg(target_os = "windows")]
        let expected_tiles = if backend == HeifBackendKind::FfmpegSoftware {
            crate::backends::ffmpeg_heif::tile_count(path, &|| cancellation.is_cancelled())
                .unwrap_or_else(|_| {
                    tile_coordinates(size.width, size.height, DEFAULT_TILE_SIZE).len()
                })
        } else {
            tile_coordinates(size.width, size.height, DEFAULT_TILE_SIZE).len()
        } as u32;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let expected_tiles =
            tile_coordinates(size.width, size.height, DEFAULT_TILE_SIZE).len() as u32;
        let id = format!(
            "heif-{}",
            self.next_session.fetch_add(1, Ordering::Relaxed) + 1
        );
        self.install(ActiveSession {
            id: id.clone(),
            generation,
            access: HeifTileAccess::Shared,
            path: path.to_owned(),
            decode_path,
            source_revision,
            display_sharpening: apply_sharpening,
            cancellation,
            backend_plan,
        })?;
        Ok(HeifDecodeSession {
            id,
            generation,
            width: size.width,
            height: size.height,
            tile_size: DEFAULT_TILE_SIZE,
            expected_tiles,
            backend,
            acceleration: selected_backend.acceleration(),
            status: HeifDecodeStatus::Decoding,
        })
    }

    fn install(&self, next: ActiveSession) -> Result<(), MediaError> {
        let publication = self
            .publication
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if next.cancellation.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        if let Some(active) = state.active.take() {
            active.cancellation.cancel();
        }
        let notice = state.observe_replacement(&next);
        let retired = std::mem::take(&mut state.tiles);
        state.active = Some(next);
        // A single pending region may be the last owner of a native frame.
        drop(state);
        drop(publication);
        drop(retired);
        drop(notice);
        Ok(())
    }

    pub fn decode<F, G>(
        &self,
        session: &HeifDecodeSession,
        cache_dir: &Path,
        publish: F,
        complete: G,
    ) -> Result<HeifDiagnostics, MediaError>
    where
        F: FnMut(HeifTilePublication),
        G: FnMut(&HeifDiagnostics),
    {
        self.decode_with_backend(
            session,
            cache_dir,
            HeifTileAccess::Shared,
            |_| {},
            publish,
            complete,
        )
    }

    /// Report each actual attempt, including a fallback after a successful
    /// platform probe, before entering its blocking native decode.
    pub fn decode_with_backend(
        &self,
        session: &HeifDecodeSession,
        cache_dir: &Path,
        access: HeifTileAccess,
        attempting: impl FnMut(HeifBackendKind),
        publish: impl FnMut(HeifTilePublication),
        complete: impl FnMut(&HeifDiagnostics),
    ) -> Result<HeifDiagnostics, MediaError> {
        self.decode_with_cache_path(session, cache_dir, access, attempting, publish, complete)
            .map(|(diagnostics, _)| diagnostics)
    }

    /// The optional path is only a hint for cache maintenance after the
    /// delayed write. A future display request still needs a validated lease.
    pub fn decode_with_cache_path(
        &self,
        session: &HeifDecodeSession,
        cache_dir: &Path,
        access: HeifTileAccess,
        mut attempting: impl FnMut(HeifBackendKind),
        mut publish: impl FnMut(HeifTilePublication),
        mut complete: impl FnMut(&HeifDiagnostics),
    ) -> Result<(HeifDiagnostics, Option<PathBuf>), MediaError> {
        let started = Instant::now();
        let (path, decode_path, source_revision, cancellation, display_sharpening, backend_plan) = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(active) = &mut state.active else {
                return Err(MediaError::Cancelled);
            };
            if active.id != session.id
                || active.generation != session.generation
                || active.cancellation.is_cancelled()
            {
                return Err(MediaError::Cancelled);
            }
            // Bind the consumer before any backend can publish a tile.
            active.access = access;
            (
                active.path.clone(),
                active.decode_path.clone(),
                active.source_revision.clone(),
                active.cancellation.clone(),
                active.display_sharpening,
                active.backend_plan.clone(),
            )
        };
        let cancelled = cancellation.shared_flag();
        let decode_permit = acquire_decode(
            crate::types::RenderLevel::Full,
            DecodePriority::Foreground,
            &|| cancelled.load(Ordering::Acquire),
        )?;
        let queue_wait_ms = elapsed_ms(started);
        if cancelled.load(Ordering::Acquire) {
            return Err(MediaError::Cancelled);
        }
        if crate::cache::SourceRevision::observe(&path)? != source_revision {
            return Err(MediaError::StaleSourceRevision);
        }
        let decode_started = Instant::now();
        let mut cache_tiles = Vec::new();
        let published_tiles = Cell::new(false);
        let mut streaming_publish_time = Duration::ZERO;
        let decoded = execute_backend_plan_with_fallback_policy(
            &backend_plan,
            || cancelled.load(Ordering::Acquire),
            || !published_tiles.get(),
            |backend| {
                attempting(backend.kind());
                decode_session_backend(
                    backend,
                    session,
                    &decode_path,
                    display_sharpening,
                    &|| cancelled.load(Ordering::Acquire),
                    &mut |tile| {
                        let publish_started = Instant::now();
                        let event =
                            tile_event(session, tile.x, tile.y, tile.width, tile.height, true);
                        let stored = HeifTile {
                            width: tile.width,
                            height: tile.height,
                            payload: HeifTileData::Jpeg(Arc::from(tile.jpeg)),
                        };
                        if !self.publish_tile_if_current(
                            session,
                            &cancelled,
                            StoredTile::Ready(stored.clone()),
                            event,
                            &mut publish,
                        ) {
                            return Err(MediaError::Cancelled);
                        }
                        published_tiles.set(true);
                        cache_tiles.push(tile_cache::PositionedTile {
                            x: tile.x,
                            y: tile.y,
                            tile: stored,
                        });
                        streaming_publish_time += publish_started.elapsed();
                        Ok(())
                    },
                )
            },
        )
        .map_err(BackendExecutionError::into_media_error)?;
        let streaming_publish_ms = streaming_publish_time.as_millis() as u64;
        let decode_ms = elapsed_ms(decode_started).saturating_sub(streaming_publish_ms);
        let backend = decoded.backend.kind();
        let acceleration = decoded.backend.acceleration();
        let fallback_reason = format_attempt_diagnostics(&decoded.diagnostics);
        let tile_started = Instant::now();
        let (codec, cache_image) = match decoded.value {
            #[cfg(target_os = "windows")]
            SessionDecode::PublishedTiles => {
                // Only Arc references are retained here. DCT stitching (or pixel
                // fallback) happens after completion and background admission.
                ("FFmpeg HEVC tile-grid", None)
            }
            SessionDecode::Image {
                image,
                codec,
                mut presentation,
            } => {
                let image = image.into_rgba8();
                #[cfg(target_os = "macos")]
                let (image, sharpen_on_crop) = {
                    let mut image = image;
                    let cpu = display_sharpening
                        && !crate::backends::apple_image_io::sharpen_display(&mut image);
                    (image, cpu)
                };
                #[cfg(not(target_os = "macos"))]
                let sharpen_on_crop = display_sharpening;
                let coordinates =
                    tile_coordinates(image.width(), image.height(), session.tile_size);
                // Only whole-frame sharpening leaves the displayed RGBA in
                // the source buffer. CPU sharpening still occurs in the crop.
                // A constraint on cache assembly must not prevent delivery.
                // Keep the existing path for oversize frames or a fallback
                // backend that changed the session's layout.
                let share_display = access == HeifTileAccess::Take
                    && display_sharpening
                    && !sharpen_on_crop
                    && image.dimensions() == (session.width, session.height)
                    && coordinates.len() == session.expected_tiles as usize
                    && image.as_raw().len() as u64 <= tile_cache::MAX_ASSEMBLY_BYTES;
                if share_display {
                    presentation.sharpening = crate::cache::SharpeningState::Display;
                }
                let image = Arc::new(DynamicImage::ImageRgba8(image));
                let rgba = image.as_rgba8().expect("session RGBA");
                for (x, y) in coordinates {
                    if cancelled.load(Ordering::Acquire) {
                        return Err(MediaError::Cancelled);
                    }
                    let width = session.tile_size.min(rgba.width() - x);
                    let height = session.tile_size.min(rgba.height() - y);
                    let event = tile_event(session, x, y, width, height, false);
                    let tile = match (access, display_sharpening) {
                        _ if share_display => StoredTile::Display {
                            image: Arc::clone(&image),
                            width,
                            height,
                        },
                        #[cfg(any(target_os = "macos", windows))]
                        (HeifTileAccess::Take, false) => {
                            StoredTile::native_crop(rgba, x, y, width, height)?
                        }
                        _ => {
                            let tile = crop_rgba_rect(rgba, x, y, width, height, sharpen_on_crop);
                            if display_sharpening {
                                cache_tiles.push(tile_cache::PositionedTile {
                                    x,
                                    y,
                                    tile: tile.clone(),
                                });
                            }
                            StoredTile::Ready(tile)
                        }
                    };
                    if !self.publish_tile_if_current(session, &cancelled, tile, event, &mut publish)
                    {
                        return Err(MediaError::Cancelled);
                    }
                }
                let frame = (!display_sharpening || share_display).then_some((image, presentation));
                (codec, frame)
            }
        };
        // Do not let a large JPEG encode or fsync serialize the next selected
        // image behind this session's foreground decode permit.
        drop(decode_permit);
        let diagnostics = HeifDiagnostics {
            backend,
            acceleration,
            codec: Some(codec.into()),
            queue_wait_ms,
            decode_ms,
            tile_publish_ms: streaming_publish_ms + elapsed_ms(tile_started),
            total_ms: elapsed_ms(started),
            fallback_reason,
        };
        if !self.complete_if_current(session, &cancelled, diagnostics.clone(), &mut complete) {
            return Err(MediaError::Cancelled);
        }
        let cached = if backend == HeifBackendKind::CachedArtifact {
            None
        } else {
            cache_session_artifact_if_stable(&cancellation, &source_revision, || {
                if let Some((image, presentation)) = cache_image {
                    crate::pipeline::heif::artifact::cache_full_image(
                        &source_revision,
                        cache_dir,
                        image,
                        presentation,
                        codec,
                        // Only Display writes were previously cancellable
                        // after their cache permit had been acquired.
                        || display_sharpening && cancelled.load(Ordering::Acquire),
                    )
                } else {
                    let mut presentation =
                        crate::pipeline::heif::artifact::backend_presentation(decoded.backend);
                    presentation.sharpening =
                        crate::pipeline::heif::planner::display_sharpening_state(
                            display_sharpening,
                        );
                    crate::pipeline::heif::artifact::cache_full_output(
                        &source_revision,
                        cache_dir,
                        presentation,
                        codec,
                        || cancelled.load(Ordering::Acquire),
                        |destination| {
                            if dct_cache::write_tiles(
                                session.width,
                                session.height,
                                &cache_tiles,
                                destination,
                                &cancelled,
                            )? {
                                return Ok(vec![
                                    crate::types::ImageOperation::Encode {
                                        format: "jpeg".into(),
                                    },
                                    crate::types::ImageOperation::Assemble {
                                        mode: "jpeg-dct-tiles".into(),
                                    },
                                ]);
                            }
                            let image = tile_cache::assemble(
                                session.width,
                                session.height,
                                &cache_tiles,
                                &cancelled,
                            )?;
                            dct_cache::write_pixel_fallback(
                                &image,
                                destination,
                                presentation,
                                &cancelled,
                            )?;
                            let mut operations = Vec::new();
                            if cache_tiles
                                .iter()
                                .any(|tile| matches!(tile.tile.payload, HeifTileData::Jpeg(_)))
                            {
                                operations.push(crate::types::ImageOperation::Encode {
                                    format: "jpeg tiles".into(),
                                });
                                operations.push(crate::types::ImageOperation::Decode {
                                    backend: "image/jpeg tiles".into(),
                                });
                            }
                            operations.push(crate::types::ImageOperation::Assemble {
                                mode: "pixel-tiles".into(),
                            });
                            operations.push(crate::types::ImageOperation::Encode {
                                format: "jpeg".into(),
                            });
                            Ok(operations)
                        },
                    )
                }
            })
        };
        Ok((diagnostics, cached))
    }

    #[cfg(test)]
    fn insert_tile_if_current(
        &self,
        session: &HeifDecodeSession,
        cancelled: &AtomicBool,
        x: u32,
        y: u32,
        tile: HeifTile,
    ) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cancelled.load(Ordering::Acquire) || !active_matches(&state, session) {
            return false;
        }
        state.store_tile(
            (session.id.clone(), session.generation, x, y),
            StoredTile::Ready(tile),
        );
        true
    }

    fn publish_tile_if_current<F>(
        &self,
        session: &HeifDecodeSession,
        cancelled: &AtomicBool,
        tile: StoredTile,
        event: HeifTilePublication,
        publish: &mut F,
    ) -> bool
    where
        F: FnMut(HeifTilePublication),
    {
        // A consumer may cancel from publish(). Declare the notice first
        // so even an unwinding callback releases publication before reporting.
        let _notice;
        let _publication = self
            .publication
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if cancelled.load(Ordering::Acquire) || !active_matches(&state, session) {
                return false;
            }
            _notice = state.observe_publication();
            state.store_tile(
                (session.id.clone(), session.generation, event.x, event.y),
                tile,
            );
        }
        // Session replacement uses the same publication lock, so a newer
        // generation cannot be installed before this callback returns.
        publish(event);
        true
    }

    fn complete_if_current<G>(
        &self,
        session: &HeifDecodeSession,
        cancelled: &AtomicBool,
        diagnostics: HeifDiagnostics,
        complete: &mut G,
    ) -> bool
    where
        G: FnMut(&HeifDiagnostics),
    {
        let _notice;
        let _publication = self
            .publication
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if cancelled.load(Ordering::Acquire) || !active_matches(&state, session) {
                return false;
            }
            _notice = state.observe_completion();
        }
        complete(&diagnostics);
        true
    }

    pub fn cancel(&self, session_id: &str) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(active) = &state.active else {
            return false;
        };
        if active.id != session_id {
            return false;
        }
        active.cancellation.cancel();
        // Native consumers abandon every unread region, including standalone
        // RGBA and JPEG buffers. Protocol readers can revisit published tiles.
        if active.access == HeifTileAccess::Take {
            let notice = state.observe_cancel();
            let retired = std::mem::take(&mut state.tiles);
            drop(state);
            drop(retired);
            drop(notice);
        }
        true
    }

    /// Transfer a tile to a single native consumer after publication.
    pub fn take_tile(&self, session: &str, generation: u64, x: u32, y: u32) -> Option<HeifTile> {
        self.remove_tile(session, generation, x, y)
            .map(|tile| tile.into_tile(x, y))
    }

    /// Take one published region and convert to BGRA outside the store lock.
    pub fn take_tile_frame(
        &self,
        session: &str,
        generation: u64,
        x: u32,
        y: u32,
    ) -> Result<Option<image::Frame>, MediaError> {
        self.remove_tile(session, generation, x, y)
            .map(|tile| tile.into_frame(x, y))
            .transpose()
    }

    fn remove_tile(&self, session: &str, generation: u64, x: u32, y: u32) -> Option<StoredTile> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let tile = state
            .tiles
            .remove(&(session.to_owned(), generation, x, y))?;
        let notice = state.observe_removal(&tile);
        drop(state);
        drop(notice);
        Some(tile)
    }

    pub fn tile(&self, session: &str, generation: u64, x: u32, y: u32) -> Option<HeifTile> {
        let stored = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .tiles
            .get(&(session.to_owned(), generation, x, y))
            .cloned()?;
        Some(stored.into_tile(x, y))
    }
}

fn active_matches(state: &ServiceState, session: &HeifDecodeSession) -> bool {
    state
        .active
        .as_ref()
        .is_some_and(|active| active.id == session.id && active.generation == session.generation)
}

fn tile_event(
    session: &HeifDecodeSession,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    encoded: bool,
) -> HeifTilePublication {
    HeifTilePublication {
        session_id: session.id.clone(),
        generation: session.generation,
        x,
        y,
        width,
        height,
        payload: if encoded {
            HeifTilePayload::Jpeg
        } else {
            HeifTilePayload::Rgba
        },
    }
}

fn decode_session_backend(
    backend: PlannedHeifBackend,
    session: &HeifDecodeSession,
    path: &Path,
    _display_sharpening: bool,
    cancelled: &impl Fn() -> bool,
    _publish_jpeg: &mut impl FnMut(crate::backends::ffmpeg_heif::EncodedTile) -> Result<(), MediaError>,
) -> Result<SessionDecode, MediaError> {
    let presentation = crate::pipeline::heif::artifact::backend_presentation(backend);
    match backend {
        PlannedHeifBackend::CachedArtifact => Ok(SessionDecode::Image {
            image: image::ImageReader::open(path)?.decode()?,
            codec: "cached full JPEG",
            presentation,
        }),
        #[cfg(target_os = "windows")]
        PlannedHeifBackend::Platform(_) => Ok(SessionDecode::Image {
            image: crate::backends::windows_wic::decode_full_rgba8(path)?,
            codec: "Windows WIC HEIF decoder",
            presentation,
        }),
        #[cfg(target_os = "macos")]
        PlannedHeifBackend::Platform(_) => Ok(SessionDecode::Image {
            image: crate::backends::apple_image_io::decode_rgba8_cancellable(
                path,
                session.width.max(session.height),
                cancelled,
            )?,
            codec: "Apple ImageIO HEIF decoder",
            presentation,
        }),
        #[cfg(target_os = "linux")]
        PlannedHeifBackend::Platform(_) => Err(MediaError::NativeDecoderUnavailable),
        PlannedHeifBackend::Ffmpeg => {
            #[cfg(target_os = "windows")]
            {
                crate::backends::ffmpeg_heif::decode_full_jpeg_tiles(
                    path,
                    crate::ImageDimensions {
                        width: session.width,
                        height: session.height,
                    },
                    _display_sharpening,
                    cancelled,
                    _publish_jpeg,
                )?;
                Ok(SessionDecode::PublishedTiles)
            }
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            {
                Ok(SessionDecode::Image {
                    image: crate::backends::ffmpeg_heif::decode_full_rgba8(
                        path,
                        crate::ImageDimensions {
                            width: session.width,
                            height: session.height,
                        },
                        false,
                        cancelled,
                    )?,
                    codec: "FFmpeg HEVC tile-grid",
                    presentation,
                })
            }
        }
        PlannedHeifBackend::FfmpegRgbaFallback => Ok(SessionDecode::Image {
            image: crate::backends::ffmpeg_heif::decode_full_rgba8(
                path,
                crate::ImageDimensions {
                    width: session.width,
                    height: session.height,
                },
                false,
                cancelled,
            )?,
            codec: "FFmpeg HEVC tile-grid",
            presentation,
        }),
        PlannedHeifBackend::Libheif => Ok(SessionDecode::Image {
            image: libheif::decode_full_rgb8(path)?,
            codec: "libheif/libde265",
            presentation,
        }),
    }
}

#[cfg(test)]
fn cache_session_image_if_stable(
    cancellation: &CancellationToken,
    source_revision: &crate::cache::SourceRevision,
    cache_dir: &Path,
    image: Arc<DynamicImage>,
    presentation: crate::cache::ArtifactPresentation,
) -> bool {
    cache_session_artifact_if_stable(cancellation, source_revision, || {
        crate::pipeline::heif::artifact::cache_full_image(
            source_revision,
            cache_dir,
            image,
            presentation,
            "test decoder",
            || false,
        )
    })
    .is_some()
}

fn cache_session_artifact_if_stable(
    cancellation: &CancellationToken,
    source_revision: &crate::cache::SourceRevision,
    persist: impl FnOnce() -> Result<PathBuf, MediaError>,
) -> Option<PathBuf> {
    // A short dwell period prevents a fast arrow-key sweep from launching a
    // full-resolution JPEG encode for every transient selection.
    for _ in 0..25 {
        if cancellation.is_cancelled() {
            return None;
        }
        cancellation.wait_for_cancel(Duration::from_millis(40));
    }
    let _cache_write_permit = loop {
        if cancellation.is_cancelled() {
            return None;
        }
        if let Some(permit) = try_acquire_heif_session_cache_write() {
            break permit;
        }
        cancellation.wait_for_cancel(Duration::from_millis(20));
    };
    if cancellation.is_cancelled()
        || crate::cache::SourceRevision::observe(&source_revision.canonical_path)
            .map_or(true, |revision| revision != *source_revision)
    {
        return None;
    }
    match persist() {
        Ok(path) => Some(path),
        Err(error) => {
            eprintln!(
                "failed to cache HEIF loupe image {}: {error}",
                source_revision.canonical_path.display()
            );
            None
        }
    }
}

#[cfg(test)]
fn crop_rgba(
    image: &RgbaImage,
    x: u32,
    y: u32,
    tile_size: u32,
    display_sharpening: bool,
) -> HeifTile {
    let width = tile_size.min(image.width() - x);
    let height = tile_size.min(image.height() - y);
    crop_rgba_rect(image, x, y, width, height, display_sharpening)
}

fn crop_rgba_rect(
    image: &RgbaImage,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    display_sharpening: bool,
) -> HeifTile {
    let rgba = crop_rgba_bytes(image, x, y, width, height, display_sharpening);
    rgba_tile(width, height, Arc::from(rgba))
}

fn rgba_tile(width: u32, height: u32, bytes: Arc<[u8]>) -> HeifTile {
    HeifTile {
        width,
        height,
        payload: HeifTileData::Rgba {
            stride: width * 4,
            bytes,
        },
    }
}

fn crop_rgba_bytes(
    image: &RgbaImage,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    display_sharpening: bool,
) -> Vec<u8> {
    let row_bytes = width as usize * 4;
    let source_stride = image.width() as usize * 4;
    let source = image.as_raw();
    let mut rgba = Vec::with_capacity(row_bytes * height as usize);
    if !display_sharpening {
        for row in y..(y + height) {
            let start = row as usize * source_stride + x as usize * 4;
            rgba.extend_from_slice(&source[start..start + row_bytes]);
        }
    } else {
        for source_y in y..(y + height) {
            let up = source_y.saturating_sub(1);
            let down = (source_y + 1).min(image.height() - 1);
            for source_x in x..(x + width) {
                let left = source_x.saturating_sub(1);
                let right = (source_x + 1).min(image.width() - 1);
                let center_index = source_y as usize * source_stride + source_x as usize * 4;
                let laplacian = 4 * pixel_luma(source, center_index)
                    - pixel_luma(
                        source,
                        source_y as usize * source_stride + left as usize * 4,
                    )
                    - pixel_luma(
                        source,
                        source_y as usize * source_stride + right as usize * 4,
                    )
                    - pixel_luma(source, up as usize * source_stride + source_x as usize * 4)
                    - pixel_luma(
                        source,
                        down as usize * source_stride + source_x as usize * 4,
                    );
                // A one-fifth luma unsharp mask gives Sony-like edge definition
                // without color halos. Persisted display tiles carry the Display variant.
                let delta = laplacian / 5;
                rgba.extend_from_slice(&[
                    (source[center_index] as i32 + delta).clamp(0, 255) as u8,
                    (source[center_index + 1] as i32 + delta).clamp(0, 255) as u8,
                    (source[center_index + 2] as i32 + delta).clamp(0, 255) as u8,
                    source[center_index + 3],
                ]);
            }
        }
    }
    rgba
}

#[inline]
fn pixel_luma(source: &[u8], index: usize) -> i32 {
    (2 * source[index] as i32 + 5 * source[index + 1] as i32 + source[index + 2] as i32) / 8
}

fn tile_coordinates(width: u32, height: u32, tile_size: u32) -> Vec<(u32, u32)> {
    let mut result = Vec::new();
    for y in (0..height).step_by(tile_size as usize) {
        for x in (0..width).step_by(tile_size as usize) {
            result.push((x, y));
        }
    }
    let center = (width as i64 / 2, height as i64 / 2);
    result.sort_by_key(|(x, y)| {
        let tile_center = (
            i64::from(*x + tile_size.min(width - *x) / 2),
            i64::from(*y + tile_size.min(height - *y) / 2),
        );
        (tile_center.0 - center.0).pow(2) + (tile_center.1 - center.1).pow(2)
    });
    result
}

fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis().try_into().unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    use crate::types::AccelerationKind;

    fn rgba_payload(tile: &HeifTile) -> (u32, &[u8]) {
        match &tile.payload {
            HeifTileData::Rgba { stride, bytes } => (*stride, bytes),
            HeifTileData::Jpeg(_) => panic!("expected RGBA tile"),
        }
    }

    fn begin(
        service: &HeifDecodeService,
        path: &Path,
        generation: u64,
        display_sharpening: bool,
    ) -> Result<HeifDecodeSession, MediaError> {
        let cache = tempfile::tempdir()?;
        service.begin(path, cache.path(), generation, display_sharpening)
    }

    #[test]
    fn tile_order_starts_near_center_and_covers_edges() {
        let coordinates = tile_coordinates(1_200, 800, 512);
        assert_eq!(coordinates.len(), 6);
        assert!(coordinates[0].0 > 0);
        assert!(coordinates.contains(&(1_024, 512)));
    }

    #[test]
    fn default_tiles_preserve_the_platform_progressive_policy() {
        let coordinates = tile_coordinates(7_008, 4_672, DEFAULT_TILE_SIZE);
        #[cfg(target_os = "windows")]
        {
            assert_eq!(DEFAULT_TILE_SIZE, 1_024);
            assert_eq!(coordinates.len(), 35);
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            assert_eq!(DEFAULT_TILE_SIZE, 512);
            assert_eq!(coordinates.len(), 140);
        }
    }

    #[test]
    fn crop_produces_tightly_packed_edge_tile() {
        let image = DynamicImage::new_rgb8(600, 550).into_rgba8();
        let tile = crop_rgba(&image, 512, 512, 512, false);
        let (stride, bytes) = rgba_payload(&tile);
        assert_eq!((tile.width, tile.height, stride), (88, 38, 352));
        assert_eq!(bytes.len(), 88 * 38 * 4);
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn native_crop_reuses_the_allocation_unless_an_rgba_reader_is_active() {
        let service = HeifDecodeService::default();
        let edge = DEFAULT_TILE_SIZE;
        let image = RgbaImage::from_fn(edge + 5, edge + 7, |x, y| {
            image::Rgba([x as u8, 41, y as u8, (x + y) as u8])
        });
        for (x, y) in tile_coordinates(image.width(), image.height(), edge) {
            let width = edge.min(image.width() - x);
            let height = edge.min(image.height() - y);
            let expected = crate::copy_bgra_frame(&image, x, y, width, height).unwrap();
            for concurrent in [false, true] {
                let tile = StoredTile::native_crop(&image, x, y, width, height).unwrap();
                let StoredTile::Native(pixels) = &tile else {
                    panic!("expected an independent crop");
                };
                let allocation = pixels.as_raw().as_ptr();
                // A tile() reader has cloned the handle but not yet made its RGBA copy.
                let reader = concurrent.then(|| tile.clone());
                service
                    .state
                    .lock()
                    .unwrap()
                    .tiles
                    .insert(("test".into(), 7, x, y), tile);
                assert!(service.take_tile_frame("test", 6, x, y).unwrap().is_none());
                let frame = service.take_tile_frame("test", 7, x, y).unwrap().unwrap();
                assert_eq!(frame.buffer(), expected.buffer());
                assert!(service.take_tile_frame("test", 7, x, y).unwrap().is_none());
                if let Some(reader) = reader {
                    assert_ne!(frame.buffer().as_raw().as_ptr(), allocation);
                    let original = crop_rgba(&image, x, y, edge, false);
                    assert_eq!(
                        rgba_payload(&reader.into_tile(x, y)),
                        rgba_payload(&original)
                    );
                } else {
                    assert_eq!(frame.buffer().as_raw().as_ptr(), allocation);
                }
            }
        }
    }

    #[test]
    fn native_display_regions_transfer_once_in_upload_order() {
        let service = HeifDecodeService::default();
        let image = Arc::new(DynamicImage::ImageRgba8(RgbaImage::from_fn(
            517,
            519,
            |x, y| image::Rgba([x as u8, 41, y as u8, (x + y) as u8]),
        )));
        let rgba = image.as_rgba8().unwrap();
        for (x, y) in tile_coordinates(517, 519, 512) {
            let original = crop_rgba(rgba, x, y, 512, false);
            let region = StoredTile::Display {
                image: Arc::clone(&image),
                width: original.width,
                height: original.height,
            };
            service
                .state
                .lock()
                .unwrap()
                .tiles
                .insert(("test".into(), 7, x, y), region);
            assert!(service.take_tile_frame("test", 6, x, y).unwrap().is_none());
            let shared = service.tile("test", 7, x, y).unwrap();
            assert_eq!(rgba_payload(&shared), rgba_payload(&original));
            let expected = crate::into_bgra_frame(crate::tile_pixels(original).unwrap());
            let actual = service.take_tile_frame("test", 7, x, y).unwrap().unwrap();
            assert!(actual.buffer() == expected.buffer(), "tile {x},{y}");
            assert!(service.take_tile_frame("test", 7, x, y).unwrap().is_none());
            assert_eq!(Arc::strong_count(&image), 1);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a Metal device"]
    fn metal_matches_cpu_at_edges_and_tile_boundaries() {
        let compare = |w, h| {
            let mut image = RgbaImage::from_fn(w, h, |x, y| {
                // Exercise both luma extremes across workgroup and tile edges.
                if matches!(x, 15 | 511) {
                    return image::Rgba([255, 255, 255, 0]);
                }
                if matches!(x, 16 | 512) {
                    return image::Rgba([0, 0, 0, 255]);
                }
                image::Rgba([
                    (x * 17 + y * 31) as u8,
                    (x ^ y) as u8,
                    (x * 113 + y * 67) as u8,
                    (x + y) as u8,
                ])
            });
            let HeifTileData::Rgba { bytes, .. } = crop_rgba_rect(&image, 0, 0, w, h, true).payload
            else {
                unreachable!()
            };
            assert!(crate::backends::apple_image_io::sharpen_display(&mut image));
            assert_eq!(image.as_raw().as_slice(), bytes.as_ref());
        };
        for (w, h) in [(1, 1), (1, 31), (31, 1)] {
            compare(w, h);
        }
        // The queue and pipeline are shared, but each call owns its luma.
        std::thread::scope(|scope| {
            scope.spawn(|| compare(517, 523));
            compare(523, 517);
        });
    }

    #[test]
    fn display_sharpening_preserves_flat_pixels_and_alpha() {
        let image = RgbaImage::from_pixel(3, 3, image::Rgba([80, 120, 160, 77]));
        let tile = crop_rgba(&image, 0, 0, 3, true);
        assert_eq!(rgba_payload(&tile).1, image.as_raw());
    }

    #[test]
    fn display_sharpening_increases_edge_definition() {
        let mut image = RgbaImage::from_pixel(3, 3, image::Rgba([64, 64, 64, 255]));
        image.put_pixel(1, 1, image::Rgba([128, 128, 128, 255]));
        let tile = crop_rgba(&image, 0, 0, 3, true);
        let bytes = rgba_payload(&tile).1;
        let center = (3 + 1) * 4;
        assert!(bytes[center] > 128);
        assert_eq!(bytes[center + 3], 255);
    }

    #[test]
    fn successful_begin_supersedes_old_session_and_rejects_late_tiles() {
        let Some(fixture) = crate::sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        let service = HeifDecodeService::default();
        let first = begin(&service, &fixture, 1, false).unwrap();
        let first_cancelled = {
            let state = service.state.lock().unwrap();
            state.active.as_ref().unwrap().cancellation.shared_flag()
        };
        assert!(service.insert_tile_if_current(
            &first,
            &first_cancelled,
            0,
            0,
            HeifTile {
                width: 1,
                height: 1,
                payload: HeifTileData::Rgba {
                    stride: 4,
                    bytes: Arc::from([0, 0, 0, 255]),
                },
            },
        ));

        let second = begin(&service, &fixture, 2, false).unwrap();
        assert!(first_cancelled.load(Ordering::Acquire));
        assert!(service.tile(&first.id, first.generation, 0, 0).is_none());
        assert!(!service.insert_tile_if_current(
            &first,
            &first_cancelled,
            0,
            0,
            HeifTile {
                width: 1,
                height: 1,
                payload: HeifTileData::Rgba {
                    stride: 4,
                    bytes: Arc::from([0, 0, 0, 255]),
                },
            },
        ));
        assert!(!service.cancel(&first.id));
        assert!(service.cancel(&second.id));
    }

    #[test]
    fn failed_begin_does_not_replace_the_active_session() {
        let Some(fixture) = crate::sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        let service = HeifDecodeService::default();
        let first = begin(&service, &fixture, 1, false).unwrap();

        let missing = fixture.with_file_name("missing-phase-c-fixture.hif");
        assert!(begin(&service, &missing, 2, false).is_err());
        assert!(service.cancel(&first.id));
    }

    #[test]
    fn cancelled_session_does_not_publish_completion() {
        let Some(fixture) = crate::sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        let service = HeifDecodeService::default();
        let session = begin(&service, &fixture, 1, false).unwrap();
        let cancelled = {
            let mut state = service.state.lock().unwrap();
            let active = state.active.as_mut().unwrap();
            active.access = HeifTileAccess::Take;
            active.cancellation.shared_flag()
        };
        let image = Arc::new(DynamicImage::new_rgba8(1, 1));
        let retained = Arc::downgrade(&image);
        let publish = |image| {
            service.publish_tile_if_current(
                &session,
                &cancelled,
                StoredTile::Display {
                    image,
                    width: 1,
                    height: 1,
                },
                tile_event(&session, 0, 0, 1, 1, false),
                &mut |_| {},
            )
        };
        assert!(publish(image));
        assert!(!service.cancel("older selection"));
        assert!(retained.upgrade().is_some());
        assert!(service.cancel(&session.id));
        assert!(retained.upgrade().is_none());
        assert!(!publish(Arc::new(DynamicImage::new_rgba8(1, 1))));
        let mut completed = false;
        let diagnostics = HeifDiagnostics {
            backend: session.backend,
            acceleration: session.acceleration,
            codec: None,
            queue_wait_ms: 0,
            decode_ms: 0,
            tile_publish_ms: 0,
            total_ms: 0,
            fallback_reason: None,
        };
        assert!(
            !service
                .complete_if_current(&session, &cancelled, diagnostics, &mut |_| completed = true,)
        );
        assert!(!completed);
    }

    #[test]
    fn native_session_cancel_releases_only_unread_tiles() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let revision = crate::cache::SourceRevision::observe(file.path()).unwrap();
        for access in [HeifTileAccess::Shared, HeifTileAccess::Take] {
            let service = HeifDecodeService::default();
            let payload = |x| {
                let bytes: Arc<[u8]> = Arc::from([x, 2, 3, 255]);
                let weak = Arc::downgrade(&bytes);
                let payload = if x == 1 {
                    HeifTileData::Jpeg(bytes)
                } else {
                    HeifTileData::Rgba { stride: 4, bytes }
                };
                let tile = HeifTile {
                    width: 1,
                    height: 1,
                    payload,
                };
                service.state.lock().unwrap().tiles.insert(
                    ("current".into(), 9, u32::from(x), 0),
                    StoredTile::Ready(tile),
                );
                weak
            };
            service.state.lock().unwrap().active = Some(ActiveSession {
                id: "current".into(),
                generation: 9,
                access,
                path: file.path().to_owned(),
                decode_path: file.path().to_owned(),
                source_revision: revision.clone(),
                display_sharpening: false,
                cancellation: CancellationToken::default(),
                backend_plan: HeifBackendPlan::cached_artifact(),
            });
            let reader = payload(0);
            let jpeg = payload(1);
            let rgba = payload(2);
            let held = service.take_tile("current", 9, 0, 0).unwrap();
            assert!(!service.cancel("old"));
            assert!(jpeg.upgrade().is_some() && rgba.upgrade().is_some());
            assert!(service.cancel("current"));
            assert!(reader.upgrade().is_some());
            drop(held);
            assert!(reader.upgrade().is_none());
            let shared = access == HeifTileAccess::Shared;
            assert_eq!(jpeg.upgrade().is_some(), shared);
            assert_eq!(rgba.upgrade().is_some(), shared);
            for _ in 0..2 {
                assert_eq!(service.tile("current", 9, 2, 0).is_some(), shared);
            }
        }
    }

    #[test]
    #[ignore = "requires a multi-tile HIF fixture"]
    fn native_session_cancel_after_camera_publication() {
        let fixture = crate::sony_hif_fixture().expect("set OXY_HIF_FIXTURE");
        let cache = tempfile::tempdir().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let service =
            HeifDecodeService::with_store_usage_observer(move |_, _, reason, _, usage| {
                tx.send((reason, usage)).unwrap();
            });
        let session = service.begin(&fixture, cache.path(), 1, false).unwrap();
        let bytes = || {
            let state = service.state.lock().unwrap();
            state
                .tiles
                .values()
                .map(|tile| match tile {
                    #[cfg(any(target_os = "macos", windows))]
                    StoredTile::Native(pixels) => pixels.as_raw().len(),
                    #[cfg(not(target_os = "macos"))]
                    StoredTile::Ready(tile) => match &tile.payload {
                        HeifTileData::Jpeg(bytes) | HeifTileData::Rgba { bytes, .. } => bytes.len(),
                    },
                    _ => panic!("expected independent tiles"),
                })
                .sum::<usize>()
        };
        let mut unread_at_cancel = 0;
        let mut first = None;
        service
            .decode_with_backend(
                &session,
                cache.path(),
                HeifTileAccess::Take,
                |_| {},
                |event| {
                    if first.is_none() {
                        first =
                            service.take_tile(&session.id, session.generation, event.x, event.y);
                        assert!(first.is_some());
                    }
                },
                |_| {
                    let unread = bytes();
                    unread_at_cancel = unread;
                    assert!(unread > 0);
                    assert!(service.cancel(&session.id));
                    let retained = bytes();
                    eprintln!("HEIF unread tile bytes {unread} -> {retained}");
                    assert_eq!(retained, 0);
                },
            )
            .unwrap();
        assert!(first.is_some());
        let (reason, usage) = rx.try_recv().unwrap();
        assert_eq!(reason, "cancelled");
        assert_eq!(usage.unread_bytes, unread_at_cancel);
        assert!(usage.peak_bytes >= unread_at_cancel);
        assert_eq!(usage.shared_frame_bytes, 0);
    }

    fn interrupt_session_cache_wait(interval: Duration, delay: Duration) -> Duration {
        let token = CancellationToken::default().with_wait_signal();
        let waiter = token.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            // The session just checked its flag before waiting to cache.
            assert!(!waiter.is_cancelled());
            tx.send(()).unwrap();
            waiter.wait_for_cancel(interval);
            Instant::now()
        });
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        std::thread::sleep(delay);
        let cancelled = Instant::now();
        token.cancel();
        worker
            .join()
            .unwrap()
            .checked_duration_since(cancelled)
            .expect("cache wait ended before cancellation")
    }

    #[test]
    fn session_cache_wait_releases_worker_on_cancel() {
        // Stretch one interval to distinguish a wake from the next poll
        // without making a single display frame a test deadline.
        let tail = interrupt_session_cache_wait(Duration::from_secs(2), Duration::from_millis(5));
        assert!(
            tail < Duration::from_secs(1),
            "cancelled worker waited {tail:?}"
        );
    }

    #[test]
    fn session_cache_wait_respects_early_cancellation_and_other_sessions() {
        let token = CancellationToken::timed().with_wait_signal();
        let worker = token.clone();
        token.cancel();
        let started = Instant::now();
        worker.wait_for_cancel(Duration::from_secs(2));
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(worker.cancelled_at(), token.cancelled_at());

        let next = CancellationToken::default().with_wait_signal();
        let interval = Duration::from_millis(20);
        let started = Instant::now();
        next.wait_for_cancel(interval);
        assert!(started.elapsed() >= interval);
        assert!(!next.is_cancelled());
    }

    #[test]
    #[ignore = "isolated HEIF cache cancellation timing probe"]
    fn session_cache_wait_latency() {
        for interval in [40, 20] {
            for delay in [1, 5, 10] {
                let tail = interrupt_session_cache_wait(
                    Duration::from_millis(interval),
                    Duration::from_millis(delay),
                );
                eprintln!(
                    "interval_ms={interval} delay_ms={delay} tail_us={}",
                    tail.as_micros()
                );
            }
        }
    }

    #[test]
    fn cancelled_session_never_starts_artifact_preparation() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("cancelled.hif");
        std::fs::write(&source, b"source identity").unwrap();
        let revision = crate::cache::SourceRevision::observe(&source).unwrap();
        let token = CancellationToken::default().with_wait_signal();
        token.cancel();
        assert!(
            cache_session_artifact_if_stable(&token, &revision, || panic!(
                "cancelled screen session must not start canonical work"
            ),)
            .is_none()
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn sharpened_windows_session_publishes_jpeg_before_cache_work() {
        let Some(fixture) = crate::sony_hif_fixture() else {
            return;
        };
        if crate::backends::ffmpeg_heif::can_decode(&fixture).is_err() {
            return;
        }
        let service = HeifDecodeService::default();
        let cache = tempfile::tempdir().unwrap();
        let session = service.begin(&fixture, cache.path(), 1, true).unwrap();
        let mut count = 0;
        service
            .decode(
                &session,
                cache.path(),
                |event| {
                    assert_eq!(event.payload, HeifTilePayload::Jpeg);
                    count += 1;
                },
                |_| {
                    assert!(
                        crate::pipeline::heif::artifact::cached_heif_full(&fixture, cache.path())
                            .unwrap()
                            .is_none()
                    );
                    service.cancel(&session.id);
                },
            )
            .unwrap();
        assert_eq!(count, session.expected_tiles);
        assert!(
            crate::pipeline::heif::artifact::cached_heif_full(&fixture, cache.path())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn cancelled_transient_session_skips_full_jpeg_cache() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("transient.hif");
        let cache = directory.path().join("previews");
        std::fs::write(&source, b"cache identity fixture").unwrap();
        let cancellation = CancellationToken::default().with_wait_signal();
        cancellation.cancel();
        let source_revision = crate::cache::SourceRevision::observe(&source).unwrap();

        assert!(!cache_session_image_if_stable(
            &cancellation,
            &source_revision,
            &cache,
            Arc::new(DynamicImage::new_rgb8(8, 4)),
            crate::pipeline::heif::artifact::backend_presentation(PlannedHeifBackend::Libheif,),
        ));
        assert!(
            crate::pipeline::heif::artifact::cached_heif_full(&source, &cache)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn source_replacement_during_session_dwell_cannot_publish_old_pixels() {
        let Some(fixture) = crate::sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("replacement.HIF");
        std::fs::copy(&fixture, &source).unwrap();
        let revision = crate::cache::SourceRevision::observe(&source).unwrap();
        let dimensions = libheif::dimensions(&source).unwrap();
        let image = DynamicImage::new_rgb8(dimensions.width, dimensions.height);
        let cache = directory.path().join("previews");
        let cancellation = CancellationToken::default().with_wait_signal();
        let replacement = std::fs::read(&fixture).unwrap();
        let replacer = {
            let source = source.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                std::fs::write(source, replacement).unwrap();
            })
        };

        assert!(!cache_session_image_if_stable(
            &cancellation,
            &revision,
            &cache,
            Arc::new(image),
            crate::pipeline::heif::artifact::backend_presentation(PlannedHeifBackend::Libheif,),
        ));
        replacer.join().unwrap();
        assert!(
            crate::pipeline::heif::artifact::cached_heif_full(&source, &cache)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn completed_session_cache_work_does_not_block_next_selection_decode() {
        if crate::backends::ffmpeg_heif::capability().is_err() {
            return;
        }
        let Some(fixture) = crate::sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        let service = Arc::new(HeifDecodeService::default());
        let first_session = begin(&service, &fixture, 1, true).unwrap();
        let first_cache = tempfile::tempdir().unwrap();
        let first_cache_path = first_cache.path().to_owned();
        let first_service = service.clone();
        let (completed_tx, completed_rx) = std::sync::mpsc::channel();
        let first_worker = std::thread::spawn(move || {
            first_service.decode(
                &first_session,
                &first_cache_path,
                |_| {},
                |_| {
                    let _ = completed_tx.send(());
                },
            )
        });

        completed_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("first selection should publish completion before cache encoding");

        let second_session = begin(&service, &fixture, 2, true).unwrap();
        let second_cache = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let mut first_tile_elapsed = None;
        let second_result = service.decode(
            &second_session,
            second_cache.path(),
            |_| {
                if first_tile_elapsed.is_none() {
                    first_tile_elapsed = Some(started.elapsed());
                    service.cancel(&second_session.id);
                }
            },
            |_| {},
        );

        assert!(matches!(second_result, Err(MediaError::Cancelled)));
        assert!(
            first_tile_elapsed.expect("second selection should publish a tile")
                < std::time::Duration::from_secs(5),
            "cache work from the previous selection blocked the foreground decode gate"
        );
        first_worker.join().unwrap().unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a Metal device and the Sony HIF fixture"]
    fn native_display_session_shares_one_frame_and_caches_only_display() {
        use crate::types::ImageOperation;
        let fixture = crate::sony_hif_fixture().expect("set OXY_HIF_FIXTURE");
        let cache = tempfile::tempdir().unwrap();
        let service = HeifDecodeService::default();
        let session = service.begin(&fixture, cache.path(), 1, true).unwrap();
        let mut source = None;
        let mut count = 0;
        let (_, cached) = service
            .decode_with_cache_path(
                &session,
                cache.path(),
                HeifTileAccess::Take,
                |_| {},
                |event| {
                    {
                        let state = service.state.lock().unwrap();
                        let key = (session.id.clone(), session.generation, event.x, event.y);
                        let StoredTile::Display { image, .. } = &state.tiles[&key] else {
                            panic!("expected a Metal display region");
                        };
                        let first = source.get_or_insert_with(|| Arc::downgrade(image));
                        assert!(first.ptr_eq(&Arc::downgrade(image)));
                    }
                    let frame = service
                        .take_tile_frame(&session.id, session.generation, event.x, event.y)
                        .unwrap()
                        .unwrap();
                    assert_eq!(frame.buffer().dimensions(), (event.width, event.height));
                    count += 1;
                },
                |_| {},
            )
            .unwrap();
        assert_eq!(count, session.expected_tiles);
        assert!(source.unwrap().upgrade().is_none());
        let display = crate::cached_heif_full_for_display(&fixture, cache.path(), true)
            .unwrap()
            .unwrap();
        assert_eq!(cached.as_deref(), Some(display.path.as_path()));
        let steps = display.image_facts.unwrap().processing;
        assert!(steps.ends_with(&[
            ImageOperation::Sharpen,
            ImageOperation::Encode {
                format: "jpeg".into()
            }
        ]));
        assert!(
            !steps
                .iter()
                .any(|op| matches!(op, ImageOperation::Assemble { .. }))
        );
        crate::shared_resource_registry().release(&display.resource.unwrap().resource_id);
        assert!(
            crate::cached_heif_full_for_display(&fixture, cache.path(), false)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn sharpened_session_persists_display_and_cached_session_does_not_resharpen() {
        let Some(fixture) = crate::sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        let cache = tempfile::tempdir().unwrap();
        let service = HeifDecodeService::default();
        let session = service.begin(&fixture, cache.path(), 1, true).unwrap();
        let mut published = 0;
        service
            .decode(&session, cache.path(), |_| published += 1, |_| {})
            .unwrap();
        assert!(published > 0);
        let display = crate::cached_heif_full_for_display(&fixture, cache.path(), true)
            .unwrap()
            .expect("sharpened tiles must persist a Display artifact");
        assert!(display.resource.is_some());
        assert!(
            crate::cached_heif_full_for_display(&fixture, cache.path(), false)
                .unwrap()
                .is_none()
        );
        assert!(crate::full_uses_artifact(&fixture, cache.path(), true).unwrap());
        let expected = image::open(&display.path).unwrap().into_rgba8();
        let cached_session = service.begin(&fixture, cache.path(), 2, true).unwrap();
        assert_eq!(cached_session.backend, HeifBackendKind::CachedArtifact);
        let mut checked = false;
        let result = service.decode(
            &cached_session,
            cache.path(),
            |event| {
                let actual = service
                    .tile(&cached_session.id, 2, event.x, event.y)
                    .unwrap();
                let original = crop_rgba_rect(
                    &expected,
                    event.x,
                    event.y,
                    event.width,
                    event.height,
                    false,
                );
                assert_eq!(rgba_payload(&actual), rgba_payload(&original));
                checked = true;
                service.cancel(&cached_session.id);
            },
            |_| {},
        );
        assert!(checked);
        assert!(matches!(result, Err(MediaError::Cancelled)));
        crate::shared_resource_registry().release(&display.resource.unwrap().resource_id);
    }

    #[test]
    fn selects_and_decodes_full_tile_fixture() {
        if crate::backends::ffmpeg_heif::capability().is_err() {
            return;
        }
        let Some(fixture) = crate::sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        let service = HeifDecodeService::default();
        let session = begin(&service, &fixture, 1, false).unwrap();
        let mut events = Vec::new();
        let cache = tempfile::tempdir().unwrap();
        let diagnostics = service
            .decode(&session, cache.path(), |event| events.push(event), |_| {})
            .unwrap();
        assert_eq!(diagnostics.backend, session.backend);
        assert_eq!(events.len(), session.expected_tiles as usize);
        let mut covered_pixels = 0_u64;
        for event in events {
            #[cfg(target_os = "windows")]
            assert_eq!(event.payload, HeifTilePayload::Jpeg);
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            assert_eq!(event.payload, HeifTilePayload::Rgba);
            assert!(event.x + event.width <= session.width);
            assert!(event.y + event.height <= session.height);
            let tile = service
                .tile(&session.id, session.generation, event.x, event.y)
                .unwrap();
            #[cfg(target_os = "windows")]
            {
                let HeifTileData::Jpeg(jpeg) = tile.payload else {
                    panic!("expected JPEG tile");
                };
                let decoded = image::load_from_memory(&jpeg).unwrap();
                assert_eq!(decoded.width(), event.width);
                assert_eq!(decoded.height(), event.height);
            }
            #[cfg(any(target_os = "macos", target_os = "linux"))]
            {
                assert_eq!(
                    rgba_payload(&tile).1.len(),
                    (event.width * event.height * 4) as usize
                );
            }
            covered_pixels += u64::from(event.width) * u64::from(event.height);
        }
        assert_eq!(
            covered_pixels,
            u64::from(session.width) * u64::from(session.height)
        );
        assert!(
            crate::pipeline::heif::artifact::cached_heif_full(&fixture, cache.path())
                .unwrap()
                .is_some()
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn prefers_qualified_ffmpeg_tile_grid_over_slower_wic() {
        if crate::backends::ffmpeg_heif::capability().is_err() {
            return;
        }
        let Some(fixture) = crate::sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        let service = HeifDecodeService::default();
        let session = begin(&service, &fixture, 1, true).unwrap();
        assert_eq!(session.backend, HeifBackendKind::FfmpegSoftware);
        assert_eq!(session.acceleration, AccelerationKind::Software);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn selects_and_decodes_apple_image_io_fixture() {
        let Some(fixture) = crate::sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        if crate::backends::apple_image_io::can_decode(&fixture).is_err() {
            return;
        }
        let service = HeifDecodeService::default();
        let session = begin(&service, &fixture, 1, true).unwrap();
        assert_eq!(session.backend, HeifBackendKind::AppleImageIo);
        assert_eq!(session.acceleration, AccelerationKind::Unknown);
        let mut tiles = 0;
        let cache = tempfile::tempdir().unwrap();
        let diagnostics = service
            .decode(&session, cache.path(), |_| tiles += 1, |_| {})
            .unwrap();
        assert_eq!(diagnostics.backend, HeifBackendKind::AppleImageIo);
        assert_eq!(tiles, session.expected_tiles);
    }
}
