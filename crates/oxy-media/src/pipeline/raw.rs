#[cfg(any(target_os = "macos", windows))]
mod hdr;
mod pixels;
pub(crate) use pixels::decode_pixels;
pub(crate) mod planner;

use planner::preview_request;
use planner::{
    LARGEST_EMBEDDED_JPEG_TARGET, RawBackend, RawFullPlan, display_requirement, plan_backends,
};

#[cfg(target_os = "macos")]
use crate::backends::{apple_core_image, apple_image_io};
use crate::control::CancellationToken;
use crate::types::{PreviewResult, RenderLevel};
use crate::{
    ImageDimensions, MediaError,
    backends::libraw,
    cache::write_jpeg_atomically,
    cache::{
        ArtifactPresentation, ArtifactRequirement, CacheColorState, DetailRequirement, ImageOrigin,
        OrientationState, SharpeningState,
    },
    decode_control::{
        DecodePriority, acquire_decode, acquire_file_lock, acquire_raw_full_decode, file_lock,
    },
    formats::raw::{RawFormat, RawSource, x3f},
    media_source::has_complete_jpeg_markers,
    pipeline::artifact::{ArtifactCache, ArtifactPreparation, applied_srgb},
    policy::{RAW_PREVIEW, RAW_THUMBNAIL},
    presentation::{CAMERA_JPEG, RAW_DEVELOPED_JPEG},
    publication::ArtifactDelivery,
};
#[cfg(test)]
use image::metadata::Orientation;
use image::{ImageDecoder, ImageReader};
use std::{
    collections::VecDeque,
    io::Cursor,
    path::Path,
    sync::{Arc, Mutex, OnceLock},
};

const FAILED_EMBEDDED_CAPACITY: usize = 256;
static FAILED_EMBEDDED_REVISIONS: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();

pub(crate) fn dimensions(path: &Path) -> Result<ImageDimensions, MediaError> {
    crate::media_input::MediaInput::open(path)?
        .raw_dimensions()
        .map_err(|message| MediaError::LibRaw {
            path: path.to_owned(),
            message,
        })
}

pub(crate) fn preview(
    path: &Path,
    cache_dir: &Path,
    level: RenderLevel,
    priority: DecodePriority,
    allow_interim: bool,
    cancellation: &CancellationToken,
) -> Result<PreviewResult, MediaError> {
    if let Some(max_size) = planner::preview_max_size(level) {
        preview_with_priority(
            path,
            cache_dir,
            max_size,
            priority,
            allow_interim,
            cancellation,
        )
    } else {
        full_with_interim(path, cache_dir, priority, allow_interim, cancellation)
    }
}

pub(crate) fn preview_with_priority(
    path: &Path,
    cache_dir: &Path,
    max_size: u32,
    priority: DecodePriority,
    allow_interim: bool,
    cancellation: &CancellationToken,
) -> Result<PreviewResult, MediaError> {
    let max_size = max_size.max(1);
    let level = if max_size <= 512 {
        RenderLevel::Thumbnail
    } else {
        RenderLevel::Preview
    };
    let artifacts = ArtifactCache::new(path, cache_dir)?;
    if level == RenderLevel::Preview {
        // Preview means the best camera JPEG, even when it is below 4096 px.
        // Its exact target proves that selection is complete; a thumbnail or
        // a merely adequate JPEG must not satisfy this request.
        let request = planner::largest_preview_request(&artifacts);
        match produce_embedded_with_request(
            path,
            &artifacts,
            0,
            level,
            &request,
            priority,
            cancellation,
        ) {
            Ok(result) => return Ok(result),
            Err(MediaError::LibRaw { .. }) => {}
            Err(error) => return Err(error),
        }
    }
    let mut request = preview_request(&artifacts, max_size, allow_interim);
    if level == RenderLevel::Thumbnail {
        request.artifact = ArtifactRequirement::BoundedThumbnail {
            target: RAW_THUMBNAIL,
        };
        request.allow_interim = false;
    }
    if let Some(result) = artifacts.lookup(&request, level)? {
        return Ok(result);
    }

    let embedded = produce_embedded(path, &artifacts, max_size, level, priority, cancellation);
    if let Ok(result) = &embedded
        && (allow_interim
            || result.satisfaction == Some(crate::types::MediaSatisfaction::Satisfied))
    {
        return Ok(result.clone());
    }
    if let Err(error) = &embedded
        && matches!(
            error,
            MediaError::Cancelled
                | MediaError::ResourceBudgetExhausted { .. }
                | MediaError::StaleSourceRevision
                | MediaError::StaleCacheGeneration
                | MediaError::Io(_)
        )
    {
        return embedded;
    }
    artifacts.coordinate_work(
        &request,
        level,
        "raw-compatible-development",
        || cancellation.is_cancelled(),
        |generation| {
            let _decode_permit = acquire_decode(level, priority, &|| cancellation.is_cancelled())?;
            render_developed(
                path,
                &artifacts,
                Some(max_size),
                level,
                priority,
                embedded.err().map(|error| error.to_string()),
                generation,
                &request,
                cancellation,
                #[cfg(any(target_os = "macos", windows))]
                None,
            )
        },
    )
}

#[cfg(test)]
pub(crate) fn full(
    path: &Path,
    cache_dir: &Path,
    cancellation: &CancellationToken,
) -> Result<PreviewResult, MediaError> {
    full_with_interim(
        path,
        cache_dir,
        DecodePriority::Foreground,
        false,
        cancellation,
    )
}

pub(crate) fn full_with_interim(
    path: &Path,
    cache_dir: &Path,
    priority: DecodePriority,
    allow_interim: bool,
    cancellation: &CancellationToken,
) -> Result<PreviewResult, MediaError> {
    let artifacts = ArtifactCache::new(path, cache_dir)?;
    cancellation.start_source();
    let source = dimensions(path);
    #[cfg(target_os = "windows")]
    let source = source.or_else(|_| crate::backends::windows_wic::raw::dimensions(path));
    let canvas = source?;
    let mut plan = RawFullPlan::new(&artifacts, canvas);
    if !plan.regenerate
        && let Some(frame) =
            RawSource::new(path, &plan.embedded.source_revision).embedded_frame(canvas)?
        && !plan
            .embedded
            .detail
            .accepts(crate::types::DisplayDimensions(frame), false)
    {
        plan.embedded.detail = DetailRequirement::MinimumDimensions {
            min_long_edge: frame.width.max(frame.height),
            min_short_edge: frame.width.min(frame.height),
        };
    }
    let retry_development = plan.regenerate;
    if retry_development {
        if let Some(result) = artifacts.lookup(&plan.developed, RenderLevel::Full)? {
            return Ok(result);
        }
    } else if let ArtifactPreparation::Cached(result) = artifacts.prepare_candidates(
        &plan.embedded,
        std::slice::from_ref(&plan.developed),
        RenderLevel::Full,
    )? {
        return Ok(*result);
    }
    #[cfg(any(target_os = "macos", windows))]
    if !retry_development
        && let Some(result) = hdr::full(path, &artifacts, &plan.embedded, priority, cancellation)?
    {
        return Ok(result);
    }
    let production_request = plan.embedded_production(&artifacts, allow_interim);
    if (!retry_development || allow_interim)
        && let Ok(mut embedded) = produce_embedded_with_request(
            path,
            &artifacts,
            0,
            RenderLevel::Full,
            &production_request,
            priority,
            cancellation,
        )
    {
        if !retry_development
            && embedded.satisfaction == Some(crate::types::MediaSatisfaction::Satisfied)
        {
            return Ok(embedded);
        }
        if allow_interim {
            // Loupe already retains its thumbnail. Publish the largest camera
            // JPEG before the queue starts WIC/LibRaw's terminal upgrade.
            embedded.satisfaction = Some(crate::types::MediaSatisfaction::Interim);
            return Ok(embedded);
        }
    }
    super::input::check_cancelled(cancellation)?;
    if let Some(result) = artifacts.lookup(&plan.developed, RenderLevel::Full)? {
        return Ok(result);
    }
    // An uninterruptible native call may finish after the selection
    // changes. Only matching terminal app requests participate.
    #[cfg(any(target_os = "macos", windows))]
    let stage = (!allow_interim && artifacts.publishes_to_app())
        .then(|| super::artifact::NativeStage::new(priority));
    artifacts.coordinate_staged_work(
        &plan.developed,
        RenderLevel::Full,
        "raw-compatible-development",
        || cancellation.is_cancelled(),
        #[cfg(any(target_os = "macos", windows))]
        stage.as_ref(),
        |generation| {
            render_developed(
                path,
                &artifacts,
                None,
                RenderLevel::Full,
                priority,
                None,
                generation,
                &plan.developed,
                cancellation,
                #[cfg(any(target_os = "macos", windows))]
                stage.as_ref(),
            )
        },
    )
}

/// Resolve framing only for a newly produced artifact. A cache hit already
/// carries the geometry bound to its source revision and presentation.
fn camera_geometry(
    path: &Path,
    request: &crate::cache::CacheRequest,
    facts: &crate::types::ArtifactFacts,
) -> Result<Option<crate::types::PreviewGeometry>, MediaError> {
    let developed = (facts.source.origin == ImageOrigin::RawSensor)
        .then_some(facts.source.display_dimensions.0);
    RawSource::new(path, &request.source_revision).geometry(facts.display_dimensions.0, developed)
}

fn produce_embedded(
    path: &Path,
    artifacts: &ArtifactCache,
    max_size: u32,
    level: RenderLevel,
    priority: DecodePriority,
    cancellation: &CancellationToken,
) -> Result<PreviewResult, MediaError> {
    let request = artifacts.request(
        DetailRequirement::Display {
            min_long_edge: max_size,
        },
        if level == RenderLevel::Thumbnail {
            ArtifactRequirement::BoundedThumbnail {
                target: RAW_THUMBNAIL,
            }
        } else {
            ArtifactRequirement::Exact(ImageOrigin::EmbeddedPreview)
        },
        display_requirement(),
        level != RenderLevel::Thumbnail,
    );
    produce_embedded_with_request(
        path,
        artifacts,
        max_size,
        level,
        &request,
        priority,
        cancellation,
    )
}

#[allow(clippy::too_many_arguments)]
fn produce_embedded_with_request(
    path: &Path,
    artifacts: &ArtifactCache,
    max_size: u32,
    level: RenderLevel,
    request: &crate::cache::CacheRequest,
    priority: DecodePriority,
    cancellation: &CancellationToken,
) -> Result<PreviewResult, MediaError> {
    let embedded_lock = file_lock(&artifacts.source_lock_key("raw-embedded-extract"));
    #[cfg(any(target_os = "macos", windows))]
    let lock_started = std::time::Instant::now();
    let _embedded_guard = acquire_file_lock(&embedded_lock, &|| cancellation.is_cancelled())?;
    #[cfg(any(target_os = "macos", windows))]
    let source_wait_ms = super::artifact::duration_ms(lock_started);
    // Ordinary interim previews must not suppress extraction of better pixels.
    // The planner target proves embedded selection is exhausted, even when the
    // largest JPEG is too small for full; reuse it before development fallback.
    let mut completed_request = request.clone();
    completed_request.allow_interim = max_size == 0;
    let delivery = if level == RenderLevel::Full && !request.allow_interim {
        ArtifactDelivery::SatisfiedOnly
    } else {
        ArtifactDelivery::AnyMatch
    };
    let generation =
        match artifacts.prepare_for_delivery(&completed_request, &[], level, delivery)? {
            ArtifactPreparation::Cached(result) => return Ok(*result),
            ArtifactPreparation::Generate { cache_generation } => cache_generation,
        };
    // If selection changed during lookup, let the new reader acquire the
    // extraction lock without waiting for another LibRaw call.
    super::input::check_cancelled(cancellation)?;
    #[cfg(any(target_os = "macos", windows))]
    if (level == RenderLevel::Thumbnail || level == RenderLevel::Preview && max_size == 0)
        && let Some(candidate) = hdr::Candidate::open(path, request, level)?
        && let Some(mut result) =
            candidate.preview(artifacts, request, generation, priority, cancellation)?
    {
        if let Some(diagnostics) = &mut result.diagnostics {
            diagnostics.source_wait_ms = Some(source_wait_ms);
        }
        return Ok(result);
    }
    let revision_id = artifacts.source_revision_id();
    if level == RenderLevel::Thumbnail {
        let derivation = preview_request(artifacts, max_size, false);
        if let Some((input, input_facts)) = artifacts.read_derivation(&derivation)? {
            let super::jpeg_transform::EncodedJpegThumbnail {
                facts,
                bytes,
                dimensions: _,
                mut presentation,
            } = super::thumbnail::encode_derived_thumbnail(
                input,
                input_facts,
                priority,
                cancellation,
            )?;
            // Preserve the existing RAW cache presentation identity.
            presentation.color = CacheColorState::EmbeddedOrUnknown;
            presentation.geometry = camera_geometry(path, request, &facts)?;
            return artifacts.publish(
                bytes,
                facts,
                presentation,
                RAW_THUMBNAIL.into(),
                level,
                generation,
                request,
            );
        }
    }
    if max_size != 0 && embedded_extraction_failed(revision_id) {
        return Err(MediaError::CacheArtifact(
            "embedded RAW extraction previously failed for this source revision".into(),
        ));
    }
    cancellation.start_source();
    let extracted = extract_embedded(path, max_size);
    super::input::check_cancelled(cancellation)?;
    let (extracted, reference) = match extracted {
        Ok(extracted) => extracted,
        Err(error) => {
            if max_size != 0 {
                record_embedded_extraction_failure(revision_id);
            }
            return Err(error);
        }
    };
    let (bytes, mut facts) = match extracted {
        libraw::Preview::EmbeddedJpeg(data) => {
            if level == RenderLevel::Thumbnail {
                let candidate_id = camera_jpeg_id(&data);
                let super::jpeg_transform::EncodedJpegThumbnail {
                    bytes, mut facts, ..
                } = super::jpeg_transform::encode_jpeg_thumbnail(data, priority, cancellation)?;
                facts.source.candidate_id = candidate_id;
                (bytes, facts)
            } else {
                let facts = camera_jpeg_facts(&data, reference)?;
                // LibRaw may add orientation metadata. Do not claim original payload bytes.
                (Arc::from(data), facts)
            }
        }
        libraw::Preview::EmbeddedImage(decoded) => {
            let destination = artifacts.temporary_jpeg()?;
            write_jpeg_atomically(&decoded.image, &destination, 90, CAMERA_JPEG)?;
            let mut facts = decoded.facts;
            facts.processing.push(crate::types::ImageOperation::Encode {
                format: "jpeg".into(),
            });
            facts.byte_integrity = crate::types::ByteIntegrity::Reencoded;
            (Arc::from(std::fs::read(&destination)?), facts)
        }
    };
    // Reject invalid icons before publication, including interim frames.
    if RawSource::new(path, &request.source_revision)
        .padded_icon(facts.display_dimensions.0, reference.0)?
    {
        return Err(MediaError::LibRaw {
            path: path.into(),
            message: "embedded thumbnail does not match the active area".into(),
        });
    }
    facts.source.origin = ImageOrigin::EmbeddedPreview;
    facts.detail.reference_dimensions = reference;
    facts.detail.region = crate::types::PreviewContentRect {
        x: 0,
        y: 0,
        width: reference.0.width,
        height: reference.0.height,
    };
    if cancellation.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    let geometry = camera_geometry(path, request, &facts)?;
    artifacts.publish(
        bytes,
        facts,
        ArtifactPresentation {
            geometry,
            orientation: if level == RenderLevel::Thumbnail {
                OrientationState::Applied
            } else {
                OrientationState::Metadata
            },
            color: CacheColorState::EmbeddedOrUnknown,
            sharpening: SharpeningState::None,
        },
        if level == RenderLevel::Thumbnail {
            RAW_THUMBNAIL.into()
        } else if max_size == 0 {
            LARGEST_EMBEDDED_JPEG_TARGET.into()
        } else {
            format!("{RAW_PREVIEW}:embedded:{max_size}")
        },
        level,
        generation,
        request,
    )
}

fn embedded_extraction_failed(revision_id: &str) -> bool {
    FAILED_EMBEDDED_REVISIONS
        .get_or_init(|| Mutex::new(VecDeque::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|candidate| candidate == revision_id)
}

fn record_embedded_extraction_failure(revision_id: &str) {
    let mut failed = FAILED_EMBEDDED_REVISIONS
        .get_or_init(|| Mutex::new(VecDeque::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    failed.retain(|candidate| candidate != revision_id);
    failed.push_back(revision_id.to_owned());
    while failed.len() > FAILED_EMBEDDED_CAPACITY {
        failed.pop_front();
    }
}

fn camera_jpeg_id(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("camera-jpeg:{}", hex::encode(Sha256::digest(bytes)))
}

fn camera_jpeg_facts(
    bytes: &[u8],
    reference: crate::types::DisplayDimensions,
) -> Result<crate::types::ArtifactFacts, MediaError> {
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()?;
    let encoded = crate::types::EncodedDimensions(decoder.dimensions().into());
    let orientation = decoder.orientation()?.to_exif();
    Ok(crate::media_source::source_facts(
        ImageOrigin::EmbeddedPreview,
        camera_jpeg_id(bytes),
        encoded,
        orientation,
        reference,
    ))
}

fn extract_embedded(
    path: &Path,
    max_size: u32,
) -> Result<(libraw::Preview, crate::types::DisplayDimensions), MediaError> {
    if RawFormat::from_path(path) == Some(RawFormat::X3f) {
        let input = crate::media_input::MediaInput::open(path)?;
        let (jpeg, dimensions) =
            x3f::preview(input.bytes()).map_err(|_| MediaError::NativeDecoderUnavailable)?;
        return Ok((libraw::Preview::EmbeddedJpeg(jpeg.to_vec()), dimensions));
    }
    libraw::embedded(path, max_size).map_err(|message| MediaError::LibRaw {
        path: path.into(),
        message,
    })
}

fn decode_backend(
    path: &Path,
    backend: RawBackend,
    max_size: Option<u32>,
    cancellation: &CancellationToken,
    #[cfg(windows)] keep_for_waiter: &dyn Fn() -> bool,
) -> Result<crate::media_source::DecodedImage, MediaError> {
    cancellation.start_decode();
    match backend {
        #[cfg(target_os = "windows")]
        RawBackend::WindowsWic => crate::raw_support::decode(path, cancellation, keep_for_waiter),
        RawBackend::LibRawDevelopment => {
            libraw::developed(path, max_size, cancellation).map_err(|message| MediaError::LibRaw {
                path: path.into(),
                message,
            })
        }
        #[cfg(target_os = "macos")]
        RawBackend::AppleImageIo => {
            let image = apple_image_io::decode_rgba8(path, max_size.unwrap_or(0))?;
            let reference = crate::types::DisplayDimensions(dimensions(path)?);
            let facts = crate::media_source::decoded_facts(
                ImageOrigin::RawSensor,
                "raw-sensor".into(),
                reference,
                reference,
                crate::types::DisplayDimensions((image.width(), image.height()).into()),
                "Apple ImageIO",
            );
            Ok(crate::media_source::DecodedImage { image, facts })
        }
        #[cfg(target_os = "macos")]
        RawBackend::AppleCoreImage => Err(MediaError::NativeDecoderUnavailable), // Native adapter currently exposes JPEG delivery only.
    }
}

fn decode_developed_pixels(
    path: &Path,
    max_size: Option<u32>,
    cancellation: &CancellationToken,
) -> Result<crate::media_source::DecodedImage, MediaError> {
    let level = if max_size.is_none() {
        RenderLevel::Full
    } else if max_size.is_some_and(|size| size <= 512) {
        RenderLevel::Thumbnail
    } else {
        RenderLevel::Preview
    };
    let mut errors = Vec::new();
    for backend in plan_backends(level) {
        if cancellation.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        match decode_backend(
            path,
            backend,
            max_size,
            cancellation,
            #[cfg(windows)]
            &|| false,
        ) {
            Ok(decoded) => return Ok(decoded),
            Err(MediaError::Cancelled) => return Err(MediaError::Cancelled),
            Err(error) => errors.push(format!("{backend:?}: {error}")),
        }
    }
    Err(MediaError::BackendAttempts {
        attempts: errors.join("; "),
        source: Box::new(MediaError::NativeDecoderUnavailable),
    })
}

fn decode_for_artifact(
    path: &Path,
    backend: RawBackend,
    max_size: Option<u32>,
    priority: DecodePriority,
    cancellation: &CancellationToken,
    #[cfg(windows)] keep_for_waiter: &dyn Fn() -> bool,
) -> Result<crate::media_source::DecodedImage, MediaError> {
    if backend == RawBackend::LibRawDevelopment
        && let Some(target) = max_size
        && planner::needs_full_sampling(dimensions(path)?, target)
    {
        // Full requests and analysis inputs already hold this permit. A
        // bounded display fallback using the full sensor needs it too.
        let _guard = acquire_raw_full_decode(priority, &|| cancellation.is_cancelled())?;
        let mut decoded = decode_backend(
            path,
            backend,
            None,
            cancellation,
            #[cfg(windows)]
            &|| false,
        )?;
        if cancellation.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        decoded.image = super::pixels::fit(decoded.image, target);
        let size = (decoded.image.width(), decoded.image.height()).into();
        decoded.facts.resize(crate::types::DisplayDimensions(size));
        decoded.facts.encoded_dimensions = crate::types::EncodedDimensions(size);
        return Ok(decoded);
    }
    decode_backend(
        path,
        backend,
        max_size,
        cancellation,
        #[cfg(windows)]
        keep_for_waiter,
    )
}

const fn developed_jpeg_quality(backend: RawBackend, level: RenderLevel) -> u8 {
    match (backend, level) {
        // Core Image subsamples chroma even at Q99. Its maximum quality
        // preserves 4:4:4 detail without a second full-size pixel buffer.
        #[cfg(target_os = "macos")]
        (RawBackend::AppleCoreImage, RenderLevel::Full) => 100,
        // A low-contrast D6 frame loses a quarter of its luma detail at
        // Q95 after sRGB development. Q98 retains it without sharpening.
        (RawBackend::LibRawDevelopment, RenderLevel::Full) => 98,
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        (_, RenderLevel::Full) => 95,
        _ => 90,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_developed(
    path: &Path,
    artifacts: &ArtifactCache,
    max_size: Option<u32>,
    level: RenderLevel,
    priority: DecodePriority,
    initial_error: Option<String>,
    generation: u64,
    request: &crate::cache::CacheRequest,
    cancellation: &CancellationToken,
    #[cfg(any(target_os = "macos", windows))] stage: Option<&super::artifact::NativeStage>,
) -> Result<PreviewResult, MediaError> {
    let mut errors = initial_error.into_iter().collect::<Vec<_>>();
    let started = std::time::Instant::now();
    let mut sensor_wait = std::time::Duration::ZERO;
    for backend in plan_backends(level) {
        if cancellation.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        let quality = developed_jpeg_quality(backend, level);
        #[cfg(target_os = "macos")]
        let stage = stage.filter(|_| backend == RawBackend::AppleCoreImage);
        #[cfg(windows)]
        let stage = stage.filter(|_| backend == RawBackend::WindowsWic);
        #[cfg(not(any(target_os = "macos", windows)))]
        let destination = artifacts.temporary_jpeg()?;
        #[cfg(any(target_os = "macos", windows))]
        let (destination, reused, origin_job, mut completed_facts) =
            match stage.and_then(|stage| stage.take(generation)) {
                Some(file) => (
                    file.output,
                    true,
                    file.trace_job,
                    file.facts.map(|facts| *facts),
                ),
                None => (artifacts.temporary_jpeg()?, false, None, None),
            };
        #[cfg(not(any(target_os = "macos", windows)))]
        let mut completed_facts = None;
        super::input::check_cancelled(cancellation)?;
        // Neither staging nor opening the Apple input needs a sensor working
        // set. Queue each backend separately, after its input is ready.
        let mut sensor = None;
        let mut enter_sensor = || -> Result<_, MediaError> {
            if level != RenderLevel::Full {
                return Ok(None);
            }
            let queued = std::time::Instant::now();
            let permit = acquire_raw_full_decode(priority, &|| cancellation.is_cancelled())?;
            let granted = std::time::Instant::now();
            sensor_wait += granted.duration_since(queued);
            super::input::check_cancelled(cancellation)?;
            sensor = Some((queued, granted));
            Ok(Some(permit))
        };
        let mut decode_ms = None;
        let mut encode_ms = None;
        let result = match backend {
            #[cfg(any(target_os = "macos", windows))]
            _ if reused => Ok(()),
            #[cfg(target_os = "macos")]
            RawBackend::AppleCoreImage | RawBackend::AppleImageIo => {
                // Full has already probed this mapping for its dimensions.
                // Validate the same bytes that the synchronous renderer uses.
                let input = crate::media_input::MediaInput::open_for_revision(
                    path,
                    &request.source_revision,
                );
                super::input::check_cancelled(cancellation)?;
                let input = match input {
                    Ok(input) => input,
                    Err(MediaError::StaleSourceRevision) => {
                        return Err(MediaError::StaleSourceRevision);
                    }
                    Err(error) => {
                        errors.push(format!("{backend:?}: {error}"));
                        continue;
                    }
                };
                let render = if backend == RawBackend::AppleCoreImage {
                    apple_core_image::render_raw_jpeg
                } else {
                    apple_image_io::render_jpeg
                };
                let _sensor = enter_sensor()?;
                cancellation.start_decode();
                render(path, &input, &destination, max_size, quality)
            }
            _ => {
                let _sensor = enter_sensor()?;
                let decoding = std::time::Instant::now();
                #[cfg(windows)]
                let keep_for_waiter = || stage.is_some_and(|stage| stage.has_recipient(generation));
                #[cfg(windows)]
                let stop_encoding = || cancellation.is_cancelled() && !keep_for_waiter();
                #[cfg(not(windows))]
                let stop_encoding = || cancellation.is_cancelled();
                decode_for_artifact(
                    path,
                    backend,
                    max_size,
                    priority,
                    cancellation,
                    #[cfg(windows)]
                    &keep_for_waiter,
                )
                .and_then(|decoded| {
                    decode_ms = Some(decoding.elapsed().as_millis() as u64);
                    let encoding = std::time::Instant::now();
                    completed_facts = Some(encode_developed(
                        decoded,
                        &destination,
                        quality,
                        stop_encoding,
                    )?);
                    encode_ms = Some(encoding.elapsed().as_millis() as u64);
                    Ok(())
                })
            }
        };
        // All backend pixels have been consumed by the encoder. File
        // validation and publication no longer need a sensor working set.
        if let Some((queued, granted)) = sensor {
            cancellation.raw_permit_returned(queued, granted);
        }
        if cancellation.is_cancelled() {
            // The producer publishes nothing. Its waiter validates the
            // private file under its own generation, revision and lease.
            #[cfg(any(target_os = "macos", windows))]
            if result.is_ok()
                && let Some(stage) = stage
            {
                stage.offer(
                    generation,
                    destination,
                    cancellation.trace_job(),
                    completed_facts,
                );
            }
            return Err(MediaError::Cancelled);
        }
        match result {
            Ok(()) if has_complete_jpeg_markers(&destination)? => {
                if cancellation.is_cancelled() {
                    return Err(MediaError::Cancelled);
                }
                let facts = if let Some(facts) = completed_facts {
                    #[cfg(windows)]
                    if reused
                        && crate::types::EncodedDimensions(
                            image::image_dimensions(&destination)?.into(),
                        ) != facts.encoded_dimensions
                    {
                        return Err(MediaError::UnqualifiedFrameRepresentation);
                    }
                    facts
                } else {
                    let dimensions = image::image_dimensions(&destination)?.into();
                    let reference =
                        developed_reference(path, &request.source_revision, level, dimensions)?;
                    let mut facts = crate::media_source::source_facts(
                        ImageOrigin::RawSensor,
                        "raw-sensor".into(),
                        crate::types::EncodedDimensions(reference.0),
                        1,
                        reference,
                    );
                    facts.source.encoded_dimensions = None;
                    facts
                        .processing
                        .push(crate::types::ImageOperation::Develop {
                            backend: format!("{backend:?}"),
                        });
                    facts
                        .processing
                        .push(crate::types::ImageOperation::ColorConvert {
                            target: "sRGB".into(),
                        });
                    facts.resize(crate::types::DisplayDimensions(dimensions));
                    facts.processing.push(crate::types::ImageOperation::Encode {
                        format: "jpeg".into(),
                    });
                    facts.encoded_dimensions = crate::types::EncodedDimensions(dimensions);
                    facts.exif_orientation = 1;
                    facts.byte_integrity = crate::types::ByteIntegrity::Reencoded;

                    facts
                };

                // A decoder may return a smaller active area or preview than
                // requested. Try the next backend before terminal publication.
                if !request.allow_interim
                    && !request
                        .detail
                        .accepts(facts.detail.sampled_dimensions, facts.native_detail())
                {
                    errors.push(format!(
                        "{backend:?}: insufficient detail {:?} for {:?}",
                        facts.detail.sampled_dimensions, request.detail
                    ));
                    continue;
                }
                let target = if level == RenderLevel::Full {
                    let ArtifactRequirement::ExactVariant { target, .. } = &request.artifact else {
                        return Err(MediaError::CacheArtifact(
                            "full development requires an exact target".into(),
                        ));
                    };
                    target.clone()
                } else if level == RenderLevel::Thumbnail {
                    RAW_THUMBNAIL.into()
                } else {
                    format!("{RAW_PREVIEW}:{backend:?}:{}", max_size.unwrap_or_default())
                };
                let geometry = camera_geometry(path, request, &facts)?;
                #[cfg(any(target_os = "macos", windows))]
                if reused {
                    artifacts.check_generation(generation)?;
                    if cancellation.is_cancelled() {
                        return Err(MediaError::Cancelled);
                    }
                }
                let mut result = artifacts.publish_staged(
                    destination,
                    facts,
                    ArtifactPresentation {
                        geometry,
                        ..applied_srgb()
                    },
                    target,
                    level,
                    generation,
                    request,
                )?;
                #[cfg(any(target_os = "macos", windows))]
                if let Some(job) = origin_job {
                    cancellation.record_jpeg_reuse(crate::control::ReusedJpeg::Raw(job));
                }
                result.diagnostics = Some(crate::types::PreviewDiagnostics {
                    backend: Some(format!("{backend:?}")),
                    decode_ms,
                    encode_ms,
                    // Include unsuccessful attempts in total, but keep the
                    // successful backend's decode and encode phases separate.
                    total_ms: Some(started.elapsed().saturating_sub(sensor_wait).as_millis() as u64),
                    fallback_reason: (!errors.is_empty()).then(|| errors.join("; ")),
                    ..Default::default()
                });
                return Ok(result);
            }
            Ok(()) => errors.push(format!("{backend:?}: produced a truncated JPEG")),
            Err(error) => errors.push(format!("{backend:?}: {error}")),
        }
    }
    Err(MediaError::BackendAttempts {
        attempts: errors.join("; "),
        source: Box::new(MediaError::NativeDecoderUnavailable),
    })
}

/// A platform developer may omit sensor margins or apply the camera crop.
/// Only an exact match to a verified frame can establish native sampling.
fn developed_reference(
    path: &Path,
    source: &crate::SourceRevision,
    level: RenderLevel,
    output: ImageDimensions,
) -> Result<crate::types::DisplayDimensions, MediaError> {
    RawSource::new(path, source)
        .developed_reference(level, dimensions(path)?, output)
        .map(crate::types::DisplayDimensions)
}

fn encode_developed(
    decoded: crate::media_source::DecodedImage,
    destination: &Path,
    quality: u8,
    cancelled: impl Fn() -> bool,
) -> Result<crate::types::ArtifactFacts, MediaError> {
    let mut facts = decoded.facts;
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    // Preserve decoder pixels. Display sharpening was validated only for Sony HIF.
    crate::cache::write_jpeg_atomically_cancelled(
        &decoded.image,
        destination,
        quality,
        RAW_DEVELOPED_JPEG,
        &cancelled,
    )?;
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    facts.processing.push(crate::types::ImageOperation::Encode {
        format: "jpeg".into(),
    });
    facts.byte_integrity = crate::types::ByteIntegrity::Reencoded;
    Ok(facts)
}

#[cfg(test)]
fn oriented_dimensions(dimensions: (u32, u32), orientation: Orientation) -> (u32, u32) {
    if matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    ) {
        (dimensions.1, dimensions.0)
    } else {
        dimensions
    }
}

#[cfg(test)]
pub(crate) fn covers_source(candidate: ImageDimensions, source: ImageDimensions) -> bool {
    planner::camera_preview_detail(source)
        .accepts(crate::types::DisplayDimensions(candidate), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancelled_embedded_lookup_skips_raw_extraction() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("neighbor.arw");
        std::fs::write(&path, []).unwrap();
        cancel_during_embedded_lookup(&path, directory.path());
    }

    #[test]
    #[ignore = "requires cameras/2043.ARW"]
    fn cancelled_embedded_lookup_leaves_camera_preview_available() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("neighbor.arw");
        let camera =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras/2043.ARW");
        std::fs::copy(camera, &path).unwrap();
        cancel_during_embedded_lookup(&path, directory.path());
        let preview = preview(
            &path,
            directory.path(),
            RenderLevel::Preview,
            DecodePriority::Foreground,
            true,
            &CancellationToken::default(),
        )
        .unwrap();
        assert_eq!((preview.width, preview.height), (1616, 1080));
        assert_eq!(preview.kind, crate::types::PreviewKind::Embedded);
    }

    fn cancel_during_embedded_lookup(path: &Path, directory: &Path) {
        use crate::{DiskMediaCache, pipeline::artifact::with_app_publication};
        use fs2::FileExt;
        use std::{
            sync::mpsc,
            thread,
            time::{Duration, Instant},
        };

        let cache = DiskMediaCache::new(directory, 8).unwrap();
        let (artifacts, _) = with_app_publication(|| ArtifactCache::new(path, directory).unwrap());
        let plan = RawFullPlan::new(&artifacts, (7952, 5304).into());
        let request = plan.embedded_production(&artifacts, true);
        let extraction = file_lock(&artifacts.source_lock_key("raw-embedded-extract"));
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(cache.root().join(".cache.lock"))
            .unwrap();
        FileExt::try_lock_exclusive(&lock).unwrap();
        let token = CancellationToken::timed();
        let neighbor = token.clone();
        let path = path.to_owned();
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            let result = produce_embedded_with_request(
                &path,
                &artifacts,
                0,
                RenderLevel::Full,
                &request,
                DecodePriority::Background,
                &neighbor,
            );
            let _ = tx.send(result);
        });

        // A selected Preview uses this same lock. Hold the disk lookup
        // open until the neighbor owns it, then cancel before the miss.
        let timeout = Duration::from_secs(2);
        let deadline = Instant::now() + timeout;
        let blocked = loop {
            if extraction.try_lock().is_none() {
                break true;
            }
            if worker.is_finished() || Instant::now() >= deadline {
                break false;
            }
            thread::sleep(Duration::from_millis(1));
        };
        token.cancel();
        drop(lock);
        let result = rx.recv_timeout(timeout).unwrap();
        worker.join().unwrap();
        assert!(blocked, "neighbor never acquired the extraction lock");
        assert!(extraction.try_lock().is_some());
        assert!(
            token.source_started_at().is_none(),
            "started RAW extraction after cancellation"
        );
        assert!(matches!(result, Err(MediaError::Cancelled)));
        assert_eq!(cache.usage().unwrap().artifact_count, 0);
    }

    #[cfg(target_os = "macos")]
    fn render_neighbor(
        path: &Path,
        artifacts: &ArtifactCache,
        generation: u64,
        token: &CancellationToken,
    ) -> Result<PreviewResult, MediaError> {
        render_developed(
            path,
            artifacts,
            None,
            RenderLevel::Full,
            DecodePriority::Background,
            None,
            generation,
            &planner::full_developed_request(artifacts),
            token,
            None,
        )
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "run alone with --test-threads=1 for exclusive use of the RAW sensor slot"]
    fn blocked_neighbor_staging_leaves_the_raw_sensor_slot_free() {
        use crate::{
            DiskMediaCache, MediaCache,
            pipeline::artifact::{assert_foreground_during_staging, with_app_publication},
        };
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("neighbor.arw");
        std::fs::write(&path, []).unwrap();
        let cache = DiskMediaCache::new(directory.path(), 8).unwrap();
        let generation = cache.generation().unwrap();
        let (artifacts, _) =
            with_app_publication(|| ArtifactCache::new(&path, directory.path()).unwrap());
        assert_foreground_during_staging(
            &cache,
            move |neighbor| render_neighbor(&path, &artifacts, generation, neighbor),
            |stop| acquire_raw_full_decode(DecodePriority::Foreground, &stop).is_ok(),
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "run alone with --test-threads=1 for exclusive use of the RAW sensor slot"]
    fn blocked_neighbor_mapping_leaves_the_raw_sensor_slot_free() {
        use crate::{DiskMediaCache, MediaCache, MediaReadScope};
        use std::{
            cell::Cell,
            thread,
            time::{Duration, Instant},
        };

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("neighbor.arw");
        std::fs::write(&path, b"source").unwrap();
        let cache = DiskMediaCache::new(dir.path(), 8).unwrap();
        let generation = cache.generation().unwrap();
        let artifacts = ArtifactCache::new(&path, dir.path()).unwrap();
        let selected = MediaReadScope::for_path(&path).unwrap();
        // The earlier Full dimension probe leaves this mapping in the scope.
        drop(crate::media_input::MediaInput::open(&path).unwrap());
        let lock = selected.hold_mapping_lock();
        let token = CancellationToken::timed();
        thread::scope(|scope| {
            let worker = scope.spawn(|| render_neighbor(&path, &artifacts, generation, &token));
            let deadline = Instant::now() + Duration::from_secs(5);
            while !selected.has_another_reader()
                && !worker.is_finished()
                && Instant::now() < deadline
            {
                thread::sleep(Duration::from_millis(1));
            }
            // A different file needs the sole sensor slot while this reader
            // is waiting for its mapping. Try only once before cancellation.
            let blocked = selected.has_another_reader() && !worker.is_finished();
            let tried = Cell::new(false);
            let admitted =
                acquire_raw_full_decode(DecodePriority::Foreground, &|| tried.replace(true))
                    .is_ok();
            token.cancel();
            drop(lock);
            let result = worker.join().unwrap();
            assert!(blocked, "missed the mapping wait");
            assert!(matches!(result, Err(MediaError::Cancelled)));
            assert_eq!(
                (admitted, token.decode_started_at().is_some()),
                (true, false)
            );
        });
        assert_eq!(selected.content_opens(), 1);
        assert_eq!(cache.usage().unwrap().artifact_count, 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn replaced_raw_source_does_not_reach_the_native_developer() {
        use crate::{DiskMediaCache, MediaCache};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("neighbor.arw");
        std::fs::write(&path, b"source").unwrap();
        let cache = DiskMediaCache::new(dir.path(), 8).unwrap();
        let artifacts = ArtifactCache::new(&path, dir.path()).unwrap();
        std::fs::write(&path, b"replacement").unwrap();
        let token = CancellationToken::timed();
        let result = render_neighbor(&path, &artifacts, cache.generation().unwrap(), &token);
        assert!(matches!(result, Err(MediaError::StaleSourceRevision)));
        assert!(token.decode_started_at().is_none());
        assert_eq!(cache.usage().unwrap().artifact_count, 0);
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    #[ignore = "requires cameras/2043.ARW and native RAW development"]
    fn selecting_a_raw_during_neighbor_development_avoids_a_second_decode() {
        use crate::types::PreviewPriority::{Loupe, Preload};
        check_raw_handoff(Preload, Loupe);
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    #[ignore = "requires cameras/2043.ARW and native RAW development"]
    fn advancing_to_the_same_raw_neighbor_avoids_a_second_decode() {
        use crate::types::PreviewPriority::Preload;
        check_raw_handoff(Preload, Preload);
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    #[ignore = "requires cameras/2043.ARW and native RAW development"]
    fn returning_to_a_raw_during_foreground_development_avoids_a_second_decode() {
        use crate::types::PreviewPriority::Loupe;
        check_raw_handoff(Loupe, Loupe);
    }

    #[cfg(any(target_os = "macos", windows))]
    fn check_raw_handoff(
        priority: crate::types::PreviewPriority,
        next: crate::types::PreviewPriority,
    ) {
        use crate::{
            control::ReusedJpeg,
            pipeline::handoff_test::{check_handoff_between, settle},
            types::{AssetKind, MediaSatisfaction},
        };

        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/2043.ARW")
            .canonicalize()
            .unwrap();
        let cache = tempfile::tempdir().unwrap();
        let interim = settle(
            crate::preview_for_app_with_completion(
                &path,
                cache.path(),
                RenderLevel::Full,
                priority,
                AssetKind::Raw,
                &CancellationToken::default(),
            )
            .unwrap(),
        );
        assert_eq!(interim.satisfaction, Some(MediaSatisfaction::Interim));

        let upgrade = |priority, token: &CancellationToken| {
            crate::preview_for_app_upgrade(
                &path,
                cache.path(),
                RenderLevel::Full,
                priority,
                AssetKind::Raw,
                token,
            )
        };
        let full = check_handoff_between(priority, next, upgrade, ReusedJpeg::Raw);
        assert_eq!(full.satisfaction, Some(MediaSatisfaction::Satisfied));
        #[cfg(windows)]
        {
            let facts = full.image_facts.as_ref().unwrap();
            assert!(facts.processing.iter().any(|op| matches!(
                op, crate::types::ImageOperation::Develop { backend } if backend == "Windows WIC RAW"
            )));
            assert!(facts.native_detail());
            // WIC includes sensor margins that Core Image crops on this ARW.
            assert_eq!((full.width, full.height), (7968, 5320));
        }
        #[cfg(target_os = "macos")]
        assert_eq!((full.width, full.height), (7952, 5304));
        let source = full.image_facts.unwrap().source;
        assert_eq!(source.origin, ImageOrigin::RawSensor);
        assert_eq!(
            source.revision_id,
            interim.image_facts.unwrap().source.revision_id
        );
    }

    #[test]
    #[ignore = "requires OXY_RW2_SQUARE pointing to the Lumix FZ80 2713.RW2 fixture"]
    fn square_rw2_keeps_the_frame_through_derivation_and_cache_hits() {
        use crate::types::{AssetKind, PreviewDisplaySize, PreviewPriority};
        let path = std::path::PathBuf::from(std::env::var_os("OXY_RW2_SQUARE").unwrap());
        let cache = tempfile::tempdir().unwrap();
        let token = CancellationToken::default();
        for level in [
            RenderLevel::Preview,
            RenderLevel::Thumbnail,
            RenderLevel::Full,
        ] {
            for _ in 0..2 {
                let result = if level == RenderLevel::Full {
                    full(&path, cache.path(), &token).unwrap()
                } else {
                    crate::preview(
                        &path,
                        cache.path(),
                        level,
                        PreviewPriority::Visible,
                        AssetKind::Raw,
                        &token,
                    )
                    .unwrap()
                };
                // Core Image may already deliver the exact camera crop. A
                // second crop would be wrong even after a cache hit.
                if level == RenderLevel::Full && (result.width, result.height) == (3664, 3664) {
                    assert_eq!(result.geometry, None);
                } else {
                    let view = result.geometry.expect("uncropped raster needs framing");
                    assert_eq!(
                        view.display_size,
                        PreviewDisplaySize {
                            width: 3664,
                            height: 3664
                        }
                    );
                }
                let bytes = std::fs::read(&result.path).unwrap();
                let pixels = crate::full_artifact_pixels(&bytes, &result, || false).unwrap();
                assert_eq!(pixels.width(), pixels.height());
                if level == RenderLevel::Full {
                    assert_eq!(pixels.width(), 3664);
                }
            }
        }
    }

    #[test]
    fn z8_native_detail_requires_exact_active_area_and_full_delivery() {
        verify_native_area("DSC_0090.NEF", (8256, 5504), (160, 120));
    }

    #[test]
    fn gfx_native_detail_checks_both_landscape_and_rotated_raf_frames() {
        verify_native_area("3772.RAF", (11648, 8736), (4000, 3000));
        verify_native_area("fujifilm_gfx_100_ii.RAF", (8736, 11648), (3000, 4000));
    }

    #[test]
    fn s1rm2_native_detail_requires_exact_active_area_and_full_delivery() {
        verify_native_area("7724.RW2", (16288, 10848), (1920, 1280));
    }

    #[test]
    fn gh6_native_detail_requires_exact_camera_framing_and_full_delivery() {
        verify_native_area("5336.RW2", (8672, 8672), (1920, 1440));
    }

    fn verify_native_area(file: &str, (width, height): (u32, u32), preview: (u32, u32)) {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras")
            .join(file);
        if !path.is_file() {
            eprintln!("skipping {file}: camera fixture not available");
            return;
        }
        let _scope = crate::MediaReadScope::for_path(&path);
        let source = crate::SourceRevision::observe(&path).unwrap();
        for (level, output, accepted) in [
            (RenderLevel::Full, (width, height), true),
            (RenderLevel::Full, (width - 1, height), false),
            (RenderLevel::Full, (width, height - 1), false),
            (RenderLevel::Full, preview, false),
            (RenderLevel::Preview, (width, height), false),
        ] {
            let reference = developed_reference(&path, &source, level, output.into()).unwrap();
            let mut facts =
                crate::media_source::test_facts(ImageOrigin::RawSensor, reference.0, true);
            facts.resize(crate::types::DisplayDimensions(output.into()));
            assert_eq!(facts.native_detail(), accepted, "{level:?} {output:?}");
        }
    }

    #[test]
    fn cinema_dng_native_preview_and_full_require_the_entire_video_frame() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for index in 7278..=7283 {
            let path = folder.join(format!("{index}.DNG"));
            if !path.is_file() {
                continue;
            }
            let _scope = crate::MediaReadScope::for_path(&path);
            let source = crate::SourceRevision::observe(&path).unwrap();
            let (w, h) = if index <= 7280 {
                (1920, 1080)
            } else {
                (3840, 2160)
            };
            for level in [RenderLevel::Preview, RenderLevel::Full] {
                for size in [(w, h), (w - 1, h), (w, h - 1), (512, 288)] {
                    let reference =
                        developed_reference(&path, &source, level, size.into()).unwrap();
                    let mut facts =
                        crate::media_source::test_facts(ImageOrigin::RawSensor, reference.0, true);
                    facts.resize(crate::types::DisplayDimensions(size.into()));
                    assert_eq!(
                        facts.native_detail(),
                        size == (w, h),
                        "{index} {level:?} {size:?}"
                    );
                }
            }
        }
    }

    #[test]
    #[ignore = "requires Canon HDR CR3 and Sigma CinemaDNG camera fixtures"]
    fn raw_without_camera_jpeg_delivers_a_stable_preview_after_thumbnail() {
        use crate::types::{ImageOperation, MediaSatisfaction};
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        let cache = tempfile::tempdir().unwrap();
        let token = CancellationToken::default();
        for (name, expected_edge) in [
            #[cfg(not(target_os = "macos"))]
            ("AJKC0638.CR3", 4096),
            (
                "7278.DNG",
                if cfg!(target_os = "macos") {
                    1920
                } else {
                    1936
                },
            ),
            (
                "7281.DNG",
                if cfg!(target_os = "macos") {
                    3840
                } else {
                    3856
                },
            ),
        ] {
            let path = root.join(name);
            let load = |edge| {
                preview_with_priority(
                    &path,
                    cache.path(),
                    edge,
                    DecodePriority::Foreground,
                    false,
                    &token,
                )
                .unwrap()
            };
            load(512);
            for _ in 0..2 {
                let result = load(4096);
                let facts = result.image_facts.unwrap();
                assert_eq!(result.satisfaction, Some(MediaSatisfaction::Satisfied));
                assert_eq!(result.width.max(result.height), expected_edge, "{name}");
                assert!(facts.is_consistent());
                assert_eq!(facts.detail.sampled_dimensions, facts.display_dimensions);
                assert_eq!(facts.native_detail(), expected_edge < 4096);
                if expected_edge == 4096 {
                    assert!(facts.processing.iter().any(|op| matches!(
                        op,
                        ImageOperation::Resize { from, to }
                            if from.0.width > to.0.width && *to == facts.display_dimensions
                    )));
                }
            }
        }
    }

    #[test]
    fn developed_output_encodes_decoder_pixels_without_postprocessing() {
        let directory = tempfile::tempdir().unwrap();
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(32, 32, |x, y| {
            image::Rgb([if x < 16 { 35 } else { 195 }, (y * 7) as u8, 90])
        }));
        let expected = directory.path().join("decoder.jpg");
        write_jpeg_atomically(&image, &expected, 95, RAW_DEVELOPED_JPEG).unwrap();
        let decoded = crate::media_source::DecodedImage {
            facts: crate::media_source::test_facts(ImageOrigin::RawSensor, (32, 32).into(), true),
            image,
        };
        let actual = directory.path().join("output.jpg");
        let facts = encode_developed(decoded, &actual, 95, || false).unwrap();
        // Little CMS stamps the creation time in ICC header bytes 24..36.
        // Two encodes may straddle a second. Compare every other byte,
        // including the color transform and the complete JPEG scan.
        let normalized = |path| {
            let mut bytes = std::fs::read(path).unwrap();
            let marker = b"ICC_PROFILE\0\x01\x01";
            let start = bytes
                .windows(marker.len())
                .position(|chunk| chunk == marker)
                .expect("single APP2 profile")
                + marker.len();
            bytes[start + 24..start + 36].fill(0);
            bytes
        };
        assert_eq!(normalized(actual), normalized(expected));
        assert_eq!(
            facts.processing,
            vec![crate::types::ImageOperation::Encode {
                format: "jpeg".into()
            }]
        );
    }

    #[test]
    fn failed_embedded_extraction_is_not_repeated_and_metadata_is_bounded() {
        let prefix = format!("raw-failure-test-{:?}-", std::thread::current().id());
        let first = format!("{prefix}0");
        record_embedded_extraction_failure(&first);
        record_embedded_extraction_failure(&first);
        assert!(embedded_extraction_failed(&first));
        for index in 1..=FAILED_EMBEDDED_CAPACITY {
            record_embedded_extraction_failure(&format!("{prefix}{index}"));
        }
        assert!(!embedded_extraction_failed(&first));
        let failed = FAILED_EMBEDDED_REVISIONS
            .get()
            .unwrap()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(failed.len() <= FAILED_EMBEDDED_CAPACITY);
    }

    #[test]
    fn embedded_jpeg_dimensions_follow_exif_orientation() {
        assert_eq!(
            oriented_dimensions((6_192, 4_128), Orientation::Rotate90),
            (4_128, 6_192)
        );
        assert_eq!(
            oriented_dimensions((6_192, 4_128), Orientation::FlipHorizontal),
            (6_192, 4_128)
        );
    }

    #[test]
    fn libraw_extra_precision_is_limited_to_native_detail() {
        let quality = |level| developed_jpeg_quality(RawBackend::LibRawDevelopment, level);
        assert_eq!(quality(RenderLevel::Thumbnail), 90);
        assert_eq!(quality(RenderLevel::Preview), 90);
        assert_eq!(quality(RenderLevel::Full), 98);
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn only_core_image_full_uses_maximum_jpeg_quality() {
        for level in [RenderLevel::Thumbnail, RenderLevel::Preview] {
            for backend in plan_backends(level) {
                assert_eq!(developed_jpeg_quality(backend, level), 90);
            }
        }
        let full = |backend| developed_jpeg_quality(backend, RenderLevel::Full);
        assert_eq!(full(RawBackend::AppleCoreImage), 100);
        assert_eq!(full(RawBackend::AppleImageIo), 95);
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires the Sony RX10 IV 2247.ARW camera fixture"]
    fn core_image_full_preserves_native_chroma_sampling() {
        use crate::metadata::{MetadataReader, NativeMetadataReader};

        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras/2247.ARW");
        let cache = tempfile::tempdir().unwrap();
        let token = CancellationToken::timed();
        let result = full(&path, cache.path(), &token).unwrap();
        assert_eq!(
            result.diagnostics.unwrap().backend.as_deref(),
            Some("AppleCoreImage")
        );
        assert!(token.source_started_at().unwrap() <= token.decode_started_at().unwrap());
        let facts = result.image_facts.unwrap();
        assert_eq!(facts.source.origin, ImageOrigin::RawSensor);
        assert!(facts.native_detail());
        assert_eq!((result.width, result.height), (5472, 3648));
        let document = NativeMetadataReader.read(&result.path, None).unwrap();
        assert_eq!(
            document.capture.chroma_subsampling.as_deref(),
            Some("4:4:4")
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn macos_thumbnail_prefers_measured_image_io_path() {
        assert_eq!(
            plan_backends(RenderLevel::Thumbnail),
            vec![
                RawBackend::AppleImageIo,
                RawBackend::AppleCoreImage,
                RawBackend::LibRawDevelopment,
            ]
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn macos_detail_prefers_measured_core_image_path() {
        for level in [RenderLevel::Preview, RenderLevel::Full] {
            assert_eq!(
                plan_backends(level),
                vec![
                    RawBackend::AppleCoreImage,
                    RawBackend::AppleImageIo,
                    RawBackend::LibRawDevelopment,
                ]
            );
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn portable_platforms_use_libraw_development() {
        for level in [
            RenderLevel::Thumbnail,
            RenderLevel::Preview,
            RenderLevel::Full,
        ] {
            assert_eq!(plan_backends(level), vec![RawBackend::LibRawDevelopment]);
        }
    }
}
