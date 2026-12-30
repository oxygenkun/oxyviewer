//! Native Loupe admission. Capture the selection before blocking source reads,
//! so a late worker cannot select an older Full request over a newer one.
use super::{HeifFullInput, PreparedPreview, PreviewInput, ResourceService};
use crate::jobs::loupe_worker_count;
use crate::resources::types::{HeifFullPresentation, ImageProjection};
use oxy_media::types::{AssetKind, MediaSatisfaction, PreviewPriority, RenderLevel};
use parking_lot::{Condvar, Mutex};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc::Receiver},
    time::{Duration, Instant},
};

mod tiff;
pub use tiff::LoupeTiffFull;

#[derive(Clone)]
pub struct LoupeRequest {
    pub id: usize,
    pub path: PathBuf,
    pub level: RenderLevel,
}

impl LoupeRequest {
    pub fn new(id: usize, path: PathBuf) -> Self {
        let level = match AssetKind::from_path(&path) {
            Some(AssetKind::Jpeg | AssetKind::Png | AssetKind::Webp) => RenderLevel::Full,
            _ => RenderLevel::Preview,
        };
        Self { id, path, level }
    }

    fn key(&self) -> String {
        format!("loupe-{}", self.id)
    }

    pub fn cancel(&self, service: &ResourceService) {
        service.cancel_preview(self.path.clone(), self.level, &self.key());
    }

    fn prepare(&self, service: &ResourceService) -> Result<PreparedPreview, String> {
        service.prepare_preview(PreviewInput {
            request_id: self.key(),
            path: self.path.clone(),
            level: self.level,
            priority: PreviewPriority::Loupe,
            rank: 0,
            cross_folder: false,
        })
    }
}

/// A native client supplies its display preferences and registers both
/// receivers before submitting the selection. No source probing on the UI thread.
#[derive(Clone, Copy)]
pub struct LoupeOptions {
    pub has_thumbnail: bool,
    /// No filmstrip will request a thumbnail while Fit is decoding.
    pub standalone: bool,
    pub display_sharpening: bool,
}

impl Default for LoupeOptions {
    fn default() -> Self {
        Self {
            has_thumbnail: false,
            standalone: false,
            display_sharpening: true,
        }
    }
}

// The fitted frame and each full-size surface need four bytes per pixel.
fn overlap_bytes(width: u32, height: u32, copies: u64) -> Option<usize> {
    let long = width.max(height);
    let short = width.min(height);
    if !(4096..=16_384).contains(&long) || short == 0 {
        return None;
    }
    let fitted = (4096 * short).div_ceil(long);
    let native = u64::from(long) * u64::from(short);
    usize::try_from(4 * (copies * native + 4096 * u64::from(fitted))).ok()
}

impl LoupeRequest {
    /// Estimate the extra overlap against unused recent/neighbor capacity.
    /// Current Full still starts normally after Fit when there is no headroom.
    pub fn can_overlap_jpeg(
        &self,
        width: u32,
        height: u32,
        encoded: usize,
        interim: usize,
        free: usize,
    ) -> bool {
        // A standalone temporary base can coexist with the native source
        // and its tiles. A filmstrip JPEG uses the original admission rule.
        let copies = if interim == 0 { 1 } else { 2 };
        AssetKind::from_path(&self.path) == Some(AssetKind::Jpeg)
            && overlap_bytes(width, height, copies)
                .and_then(|size| size.checked_add(encoded)?.checked_add(interim))
                .is_some_and(|size| size <= free)
    }

    /// A resolved embedded Preview can predict the cost of starting Full
    /// during an explicit zoom. It does not establish native detail or
    /// authorize reusing the preview as the Full rendition.
    pub fn raw_zoom_bytes(
        &self,
        result: &oxy_media::types::PreviewResult,
        encoded: usize,
    ) -> Option<usize> {
        use oxy_media::types::{ImageOrigin, PreviewKind, Sampling};
        let facts = result.image_facts.as_ref()?;
        let size = facts.display_dimensions.0;
        let reference = facts.detail.reference_dimensions.0;
        // Allow small camera margins only. Leave cropped, reduced and
        // developed renditions on the usual path after Fit.
        if self.level != RenderLevel::Preview
            || AssetKind::from_path(&self.path) != Some(AssetKind::Raw)
            || result.render_level != self.level
            || result.kind != PreviewKind::Embedded
            || result.satisfaction != Some(MediaSatisfaction::Satisfied)
            || result.geometry.is_some()
            || facts.source.origin != ImageOrigin::EmbeddedPreview
            || !facts.processing.is_empty()
            || !facts.detail.covers_reference()
            || facts.detail.sampled_dimensions != facts.display_dimensions
            || facts.detail.sampling != Sampling::Native
            || size.width.abs_diff(reference.width) > size.width / 100
            || size.height.abs_diff(reference.height) > size.height / 100
            || oxy_media::raw_retry_revision(&facts.source.revision_id).is_some()
        {
            return None;
        }
        // Charge the larger extent plus both inputs and the portable
        // decoder's private compressed copy. Full still validates its lease.
        overlap_bytes(
            size.width.max(reference.width),
            size.height.max(reference.height),
            2,
        )?
        .checked_add(encoded.checked_mul(3)?)
    }

    /// Only a live, matching HSP transcode can hand its private output to a
    /// new HSP consumer. The selected request still validates its own source.
    pub fn can_join_hsp(&self, neighbor: &std::path::Path) -> bool {
        cfg!(any(target_os = "macos", windows))
            && self.level == RenderLevel::Preview
            && self.path == neighbor
            && oxy_media::is_hsp(neighbor)
    }

    pub fn parallel_full(&self) -> bool {
        AssetKind::from_path(&self.path) == Some(AssetKind::Heif)
    }

    pub fn cancel_full(&self, service: &ResourceService) {
        service.cancel_preview(
            self.path.clone(),
            RenderLevel::Full,
            &format!("full-{}", self.id),
        );
    }
}

type Load = Box<dyn FnOnce() + Send>;

/// Each lane admits one replaceable pending job. A slow preview must never
/// occupy the worker that starts a tile session (or vice versa).
#[derive(Default)]
pub(super) struct Lane {
    pending: Mutex<Option<Load>>,
    ready: Condvar,
}

impl Lane {
    pub(super) fn start(
        service: &ResourceService,
        name: &str,
        workers: usize,
    ) -> Result<Arc<Self>, String> {
        let queue = Arc::new(Self::default());
        let runtime = &service.runtime;
        let stop = Arc::downgrade(&queue);
        runtime.on_stop(move || {
            if let Some(queue) = stop.upgrade() {
                let abandoned = queue.pending.lock().take();
                queue.ready.notify_all();
                drop(abandoned);
            }
        });
        for _ in 0..workers {
            let worker = Arc::clone(&queue);
            let running = runtime.clone();
            runtime
                .spawn_named(name.into(), move || {
                    loop {
                        let mut pending = worker.pending.lock();
                        while pending.is_none() && !running.is_stopping() {
                            worker.ready.wait(&mut pending);
                        }
                        if running.is_stopping() {
                            break;
                        }
                        let load = pending.take().expect("pending loupe job");
                        drop(pending);
                        load();
                    }
                })
                .map_err(|error| error.to_string())?;
        }
        Ok(queue)
    }

    pub(super) fn submit(&self, service: &ResourceService, load: Load) {
        self.submit_if(service, || true, load);
    }

    pub(super) fn submit_if(
        &self,
        service: &ResourceService,
        current: impl FnOnce() -> bool,
        load: Load,
    ) {
        let mut pending = self.pending.lock();
        if service.runtime.is_stopping() || !current() {
            return;
        }
        let previous = pending.replace(load);
        drop(pending);
        self.ready.notify_one();
        drop(previous);
    }
}

pub struct LoupePreviews {
    service: Arc<ResourceService>,
    previews: Arc<Lane>,
    full: Arc<Lane>,
}

impl LoupePreviews {
    pub fn start(service: Arc<ResourceService>) -> Result<Arc<Self>, String> {
        Ok(Arc::new(Self {
            previews: Lane::start(&service, "oxy-loupe-preview", loupe_worker_count())?,
            full: Lane::start(&service, "oxy-loupe-full", 1)?,
            service,
        }))
    }

    pub fn submit(
        &self,
        request: LoupeRequest,
        load: impl FnOnce(LoupeRequest, Result<PreparedPreview, String>) + Send + 'static,
    ) {
        let prepared = request.prepare(&self.service);
        self.previews
            .submit(&self.service, Box::new(move || load(request, prepared)));
    }

    /// Capture selection in submission order before dispatch to a worker.
    pub fn submit_full(
        &self,
        request: LoupeRequest,
        options: LoupeOptions,
        present: impl FnOnce(Result<HeifFullPresentation, String>) + Send + 'static,
    ) {
        self.start_full(request, options, None, |_| {}, present);
    }

    fn start_full(
        &self,
        request: LoupeRequest,
        options: LoupeOptions,
        upgrade: Option<std::sync::mpsc::Sender<bool>>,
        on_prepared: impl FnOnce(&super::PreparedHeifFull),
        present: impl FnOnce(Result<HeifFullPresentation, String>) + Send + 'static,
    ) {
        let service = Arc::clone(&self.service);
        let request_id = format!("full-{}", request.id);
        let priority = PreviewPriority::Loupe;
        let load: Load = if request.parallel_full() {
            let prepared = service.prepare_heif_full(HeifFullInput {
                purpose: crate::resources::service::FullPurpose::Selected,
                request_id,
                path: request.path,
                generation: request.id as u64,
                priority,
                display_sharpening: options.display_sharpening,
            });
            if let Ok(input) = &prepared {
                on_prepared(input);
            }
            Box::new(move || {
                present(prepared.and_then(|mut input| {
                    input.upgrade = upgrade;
                    service.resolve_heif_tiles(input)
                }));
            })
        } else {
            let prepared = service.prepare_preview(PreviewInput {
                request_id,
                path: request.path,
                level: RenderLevel::Full,
                priority,
                rank: 0,
                cross_folder: false,
            });
            Box::new(move || {
                present(
                    prepared
                        .and_then(|input| service.resolve_preview(input))
                        .map(|projection| HeifFullPresentation::Artifact {
                            projection: Box::new(projection),
                        }),
                );
            })
        };
        self.full.submit(&self.service, load);
    }

    /// Full never waits for a base frame. macOS may upgrade to a regular
    /// Preview if the decoder falls back or the full consumer fails.
    pub fn open(
        &self,
        request: LoupeRequest,
        options: LoupeOptions,
        base: impl FnOnce(LoupeRequest, Result<PreparedPreview, String>) + Send + 'static,
        embedded: impl Fn(super::HeifBase) + Send + Sync + 'static,
        present: impl FnOnce(Result<HeifFullPresentation, String>) -> bool + Send + 'static,
    ) {
        if !request.parallel_full() {
            self.submit(request, base);
            return;
        }
        if !cfg!(any(target_os = "macos", target_os = "windows")) {
            self.submit(request.clone(), base);
            self.submit_full(request, options, move |result| {
                present(result);
            });
            return;
        }
        let (upgrade, decision) = std::sync::mpsc::channel();
        let service = Arc::clone(&self.service);
        let fallback = request.clone();
        // Windows normally uses FFmpeg for Full. Only ask for a second
        // primary decode if the associated preview is missing or Full fails.
        let backend_upgrade = cfg!(target_os = "macos").then(|| upgrade.clone());
        let mut selection = None;
        self.start_full(
            request,
            options,
            backend_upgrade,
            |input| {
                if cfg!(target_os = "windows") {
                    selection = service.register_heif_base(input, Arc::new(embedded));
                } else {
                    service.start_heif_bases(
                        input,
                        options.has_thumbnail,
                        super::ThumbnailLeaseOwner::NativeBase,
                        Arc::new(embedded),
                    );
                }
            },
            move |delivery| {
                let usable = present(delivery);
                let _ = upgrade.send(!usable);
            },
        );
        self.previews.submit(
            &self.service,
            Box::new(move || {
                let missing = selection.as_ref().is_some_and(|s| !s.medium());
                while !service.runtime.is_stopping()
                    && !selection.as_ref().is_some_and(|s| s.cancelled())
                {
                    if !missing {
                        match decision.recv_timeout(Duration::from_millis(50)) {
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                            Ok(true) => {}
                            _ => return,
                        }
                    }
                    let prepared = fallback.prepare(&service);
                    base(fallback, prepared);
                    break;
                }
            }),
        );
    }
}

impl ResourceService {
    /// A cached projection can still require a file read after the original
    /// worker's quiet period. Protect only the selected Fit or Full read.
    pub fn materialize_loupe(
        &self,
        registry: &oxy_media::ResourceRegistry,
        lease: &oxy_media::ResourceReadLease,
        cancelled: impl Fn() -> bool,
    ) -> Result<Vec<u8>, oxy_media::MediaError> {
        let _foreground = matches!(lease.payload, oxy_media::ResourcePayload::File(_))
            .then(|| self.queue.continue_loupe_read());
        registry.materialize_cancellable(lease, cancelled)
    }

    /// Thumbnail Interim is terminal. Other levels must be upgraded against
    /// the exact same projection before handing the lease to the renderer.
    pub fn resolve_loupe_base(
        &self,
        request: &LoupeRequest,
        prepared: PreparedPreview,
        events: &Receiver<Box<ImageProjection>>,
    ) -> Result<ImageProjection, String> {
        let projection = self.resolve_preview(prepared)?;
        let result = projection.result.as_ref().ok_or("Missing preview")?;
        if request.level != RenderLevel::Thumbnail
            && result.satisfaction == Some(MediaSatisfaction::Interim)
        {
            if let Some(resource) = &result.resource {
                oxy_media::shared_resource_registry().release(&resource.resource_id);
            }
            return await_upgrade(events, &projection)
                .inspect_err(|_| {
                    request.cancel(self);
                })
                .map(|p| *p);
        }
        Ok(projection)
    }
}

fn await_upgrade(
    events: &Receiver<Box<ImageProjection>>,
    first: &ImageProjection,
) -> Result<Box<ImageProjection>, String> {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let projection = events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|e| format!("Waiting for stable preview: {e}"))?;
        if projection.path != first.path
            || projection.level != first.level
            || projection.source_revision != first.source_revision
            || projection.valid_at != first.valid_at
            || projection.state_revision <= first.state_revision
        {
            continue;
        }
        if let Some(error) = projection.error {
            return Err(error);
        }
        if projection
            .result
            .as_ref()
            .is_some_and(|result| result.satisfaction == Some(MediaSatisfaction::Satisfied))
        {
            return Ok(projection);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppPaths, OxyApp};
    use std::sync::mpsc;

    #[test]
    fn cached_loupe_file_read_protects_only_the_copy_and_source_check() {
        use oxy_media::MediaError;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("selected.png");
        image::RgbImage::new(8, 4).save(&path).unwrap();
        let (app, _events) = OxyApp::open(AppPaths::from_roots(
            dir.path().join("data"),
            dir.path().join("cache"),
        ))
        .unwrap();
        let service = &app.resource_service;
        let load = |id| {
            let request = LoupeRequest::new(id, path.clone());
            service
                .resolve_preview(request.prepare(service).unwrap())
                .unwrap()
        };
        let first = load(1);
        let gate = &app.browse.library.foreground;
        let deadline = Instant::now() + Duration::from_secs(3);
        gate.wait_for_background_or_cancel(&|| Instant::now() >= deadline);
        let hit = load(2);
        assert_eq!(hit.valid_at, first.valid_at);
        let registry = &app.media_resources;
        let key = hit.result.unwrap().resource.unwrap().resource_id;
        assert_eq!(key, first.result.unwrap().resource.unwrap().resource_id);
        let lease = registry.resolve(&key).unwrap();
        registry.release(&key);
        assert!(!gate.is_busy());

        let read = || {
            service.materialize_loupe(registry, &lease, || {
                assert!(gate.is_busy());
                false
            })
        };
        assert_eq!(read().unwrap(), std::fs::read(&path).unwrap());
        assert!(!gate.is_busy());
        let started = std::cell::Cell::new(false);
        let cancelled = service.materialize_loupe(registry, &lease, || {
            assert!(gate.is_busy());
            started.replace(true)
        });
        assert!(matches!(cancelled, Err(MediaError::Cancelled)));
        assert!(!gate.is_busy());
        std::fs::write(&path, b"replaced").unwrap();
        assert!(matches!(read(), Err(MediaError::StaleSourceRevision)));
        assert!(!gate.is_busy());
        drop(lease);
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn encoded_loupe_read_leaves_background_work_admitted() {
        use oxy_media::{ImageOrigin, ResourceRegistry, ResourceRegistryLimits};

        let dir = tempfile::tempdir().unwrap();
        let (app, _events) = OxyApp::open(AppPaths::from_roots(
            dir.path().join("data"),
            dir.path().join("cache"),
        ))
        .unwrap();
        let registry = ResourceRegistry::new(ResourceRegistryLimits::new(2, 1024));
        let handle = registry
            .register_encoded(
                vec![1, 2, 3, 4].into(),
                "image/jpeg",
                (1, 1).into(),
                ImageOrigin::EmbeddedPreview,
            )
            .unwrap();
        let lease = registry.resolve(&handle.descriptor.resource_id).unwrap();
        registry.release(&handle.descriptor.resource_id);
        drop(handle);
        let gate = &app.browse.library.foreground;
        let bytes = app
            .resource_service
            .materialize_loupe(&registry, &lease, || {
                assert!(!gate.is_busy());
                false
            });
        assert_eq!(bytes.unwrap(), [1, 2, 3, 4]);
        assert!(!gate.is_busy());
        drop(lease);
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn jpeg_overlap_counts_source_fit_and_native_before_admission() {
        let req = LoupeRequest::new(1, "photo.jpg".into());
        let needed = 123 + 4 * (6000 * 4000 + 4096 * 2731);
        assert!(req.can_overlap_jpeg(6000, 4000, 123, 0, needed));
        assert!(req.can_overlap_jpeg(4000, 6000, 123, 0, needed));
        assert!(!req.can_overlap_jpeg(6000, 4000, 123, 0, needed - 1));
        assert!(!req.can_overlap_jpeg(6000, 4000, usize::MAX, 0, needed));
        assert!(!req.can_overlap_jpeg(4095, 3000, 123, 0, needed));
        assert!(!req.can_overlap_jpeg(4096, 0, 0, 0, needed));
        assert!(!req.can_overlap_jpeg(u32::MAX, u32::MAX, 0, 0, needed));
        let raw = LoupeRequest::new(2, "photo.nef".into());
        assert!(!raw.can_overlap_jpeg(6000, 4000, 123, 0, needed));
    }

    #[test]
    fn standalone_jpeg_reserves_the_interim_and_native_decode_before_overlap() {
        let req = LoupeRequest::new(1, "photo.jpg".into());
        let interim = 810 * 540 * 4;
        let encoded = 8_975_811;
        let needed = encoded + interim + 4 * (2 * 5568 * 3712 + 4096 * 2731);
        assert!(req.can_overlap_jpeg(3712, 5568, encoded, interim, needed));
        assert!(!req.can_overlap_jpeg(5568, 3712, encoded, interim, needed - 1));
        assert!(!req.can_overlap_jpeg(5568, 3712, encoded, usize::MAX, needed));
        let free = 256 * 1024 * 1024;
        assert!(req.can_overlap_jpeg(8256, 5504, 18_490_190, 0, free));
        assert!(!req.can_overlap_jpeg(8256, 5504, 18_490_190, interim, free));
    }

    #[test]
    fn a_replacement_bypasses_one_blocked_preview_and_only_the_latest_waits() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = OxyApp::open(AppPaths::from_roots(
            dir.path().join("data"),
            dir.path().join("cache"),
        ))
        .unwrap();
        let queue = LoupePreviews::start(Arc::clone(&app.resource_service)).unwrap();
        let timeout = Duration::from_secs(5);
        let request = |id| LoupeRequest::new(id, format!("{id}.ARW").into());
        let (tx, rx) = mpsc::channel();
        let mut gates = Vec::new();
        for id in 1..=2 {
            let (release, hold) = mpsc::channel();
            gates.push(release);
            let tx = tx.clone();
            queue.submit(request(id), move |req, prepared| {
                let input = prepared.unwrap().request;
                assert_eq!(input.priority, PreviewPriority::Loupe);
                assert_eq!(input.level, RenderLevel::Preview);
                tx.send(req.id).unwrap();
                let _ = hold.recv_timeout(timeout);
            });
            assert_eq!(rx.recv_timeout(timeout).unwrap(), id);
        }
        let (stale, discarded) = mpsc::channel();
        queue.submit(request(3), move |_, _| {
            let _ = stale.send(());
        });
        queue.submit(
            LoupeRequest::new(4, "last.jpg".into()),
            move |req, prepared| {
                assert_eq!(prepared.unwrap().request.level, RenderLevel::Full);
                tx.send(req.id).unwrap();
            },
        );
        assert_eq!(
            discarded.recv_timeout(timeout),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        gates.pop().unwrap().send(()).unwrap();
        assert_eq!(rx.recv_timeout(timeout).unwrap(), 4);
        drop(gates);
        assert!(app.shutdown(timeout));
        let (tx, rx) = mpsc::channel();
        queue.submit(request(5), move |_, _| {
            let _ = tx.send(());
        });
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
    #[test]
    fn upgrade_ignores_other_sources_and_old_revisions() {
        use crate::resources::types::ResourceLoadStatus;
        let first = ImageProjection {
            path: "photo.HIF".into(),
            source_revision: "current".into(),
            state_revision: 10,
            valid_at: 7,
            status: ResourceLoadStatus::Ready,
            level: RenderLevel::Preview,
            result: None,
            error: None,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let send = |revision, valid_at, source: &str, error: &str| {
            tx.send(Box::new(ImageProjection {
                state_revision: revision,
                source_revision: source.into(),
                valid_at,
                status: ResourceLoadStatus::Error,
                error: Some(error.into()),
                ..first.clone()
            }))
            .unwrap();
        };
        send(11, 6, "current", "old request");
        send(12, 7, "other", "old source");
        send(9, 7, "current", "old state");
        send(13, 7, "current", "current error");
        assert_eq!(await_upgrade(&rx, &first).unwrap_err(), "current error");
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn preview_and_full_can_each_start_before_the_other_returns() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = OxyApp::open(AppPaths::from_roots(
            dir.path().join("data"),
            dir.path().join("cache"),
        ))
        .unwrap();
        let queue = LoupePreviews::start(Arc::clone(&app.resource_service)).unwrap();
        let timeout = Duration::from_secs(5);
        let (tx, rx) = mpsc::channel();
        let full = tx.clone();
        let (release, hold) = mpsc::channel();
        let (release_full, hold_full) = mpsc::channel();
        let request = LoupeRequest::new(1, dir.path().join("missing.HIF"));

        queue.open(
            request,
            LoupeOptions {
                display_sharpening: false,
                ..Default::default()
            },
            move |req, input| {
                assert_eq!(req.level, RenderLevel::Preview);
                assert!(input.is_ok());
                tx.send("preview").unwrap();
                let _ = hold.recv_timeout(timeout);
            },
            |_| {},
            move |delivery| {
                assert!(delivery.is_err());
                full.send("full").unwrap();
                let _ = hold_full.recv_timeout(timeout);
                false
            },
        );
        let a = rx.recv_timeout(timeout).unwrap();
        let b = rx.recv_timeout(timeout).unwrap();
        assert_ne!(a, b);
        release.send(()).unwrap();
        release_full.send(()).unwrap();
        assert!(app.shutdown(timeout));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn failed_native_full_requests_one_preview() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = OxyApp::open(AppPaths::from_roots(
            dir.path().join("data"),
            dir.path().join("cache"),
        ))
        .unwrap();
        let queue = LoupePreviews::start(Arc::clone(&app.resource_service)).unwrap();
        let (tx, rx) = mpsc::channel();
        queue.open(
            LoupeRequest::new(1, dir.path().join("missing.HIF")),
            LoupeOptions::default(),
            move |req, _| tx.send(req.level).unwrap(),
            |_| {},
            |delivery| delivery.is_ok(),
        );
        let timeout = Duration::from_secs(5);
        assert_eq!(rx.recv_timeout(timeout).unwrap(), RenderLevel::Preview);
        assert_eq!(
            rx.recv_timeout(timeout),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        assert!(app.shutdown(timeout));
    }
}
