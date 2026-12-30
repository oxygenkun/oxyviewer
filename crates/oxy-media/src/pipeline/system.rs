//! System image decoding with a portable raster fallback, shared by both deliveries.
mod hsp;
mod tiff;
use crate::control::CancellationToken;
use crate::types::{PreviewResult, RenderLevel};
use crate::{
    MediaError, MediaRequest, SourceRevision,
    cache::{
        ArtifactPresentation, ArtifactRequirement, DetailRequirement, OrientationState,
        SharpeningState,
    },
    decode_control::{self, DecodePriority},
    delivery::THUMBNAIL_EDGE,
    pipeline::{
        artifact::{ArtifactCache, ArtifactEncoding},
        input::MediaPixels,
        pixels,
    },
    policy::SYSTEM_PREVIEW,
};
use std::{path::Path, sync::Arc};
pub use tiff::TiffFull;
pub(super) use tiff::is_camera_payload;

pub(crate) fn preview(
    path: &Path,
    cache_dir: &Path,
    level: RenderLevel,
    priority: DecodePriority,
    allow_interim: bool,
    cancellation: &CancellationToken,
) -> Result<PreviewResult, MediaError> {
    let max_size = if crate::formats::is_hsp(path) {
        match level {
            RenderLevel::Thumbnail => THUMBNAIL_EDGE,
            RenderLevel::Preview => hsp::EDGE,
            RenderLevel::Full => return hsp::full(path, cache_dir, priority, cancellation),
        }
    } else if level == RenderLevel::Full {
        let size = source_dimensions(path)?;
        size.width.max(size.height)
    } else if level == RenderLevel::Preview {
        tiff::EDGE
    } else {
        512
    };
    preview_with_size(
        path,
        cache_dir,
        max_size,
        level,
        priority,
        allow_interim,
        cancellation,
    )
}

pub(crate) fn preview_with_size(
    path: &Path,
    cache_dir: &Path,
    max_size: u32,
    level: RenderLevel,
    priority: DecodePriority,
    allow_interim: bool,
    cancellation: &CancellationToken,
) -> Result<PreviewResult, MediaError> {
    let artifacts = ArtifactCache::new(path, cache_dir)?;
    let target = format!("{SYSTEM_PREVIEW}:{max_size}");
    // The HLG primary and camera SDR JPEG are distinct renditions. A
    // cached full transcode must not change the next thumbnail or preview.
    let hsp = crate::formats::is_hsp(path);
    let representation = if hsp {
        ArtifactRequirement::ExactVariant {
            origin: crate::types::ImageOrigin::EmbeddedPreview,
            target: target.clone(),
        }
    } else if level != RenderLevel::Full {
        // A large full PNG cannot replace a bounded grid or base preview.
        ArtifactRequirement::Target(target.clone())
    } else {
        ArtifactRequirement::AnyDisplay
    };
    let request = artifacts.request(
        if level == RenderLevel::Full {
            DetailRequirement::NativeDetail
        } else {
            DetailRequirement::Display {
                min_long_edge: max_size,
            }
        },
        representation,
        MediaRequest::unsharpened(),
        allow_interim,
    );
    artifacts.coordinate_work(
        &request,
        level,
        "system-compatible-development",
        || cancellation.is_cancelled(),
        |generation| {
            let source = &request.source_revision;
            let stream = hsp && level == RenderLevel::Preview && max_size == hsp::EDGE;
            let camera_thumbnail =
                hsp && level == RenderLevel::Thumbnail && max_size == THUMBNAIL_EDGE;
            let cost = if stream || camera_thumbnail {
                hsp::preview_cost(source.size_bytes)?
            } else {
                conversion_cost(path, source.size_bytes)?
            };
            let large = cost > decode_control::CONVERSION_BYTES && !hsp;
            if large && level == RenderLevel::Full {
                let (destination, facts) =
                    tiff::stage_full(path, &artifacts, source, cost, priority, cancellation)?;
                let result = artifacts.publish_staged(
                    destination,
                    facts,
                    tiff::presentation(),
                    target,
                    level,
                    generation,
                    &request,
                )?;
                if let Some(t) = cancellation.tiff_probe() {
                    t.published.get_or_init(std::time::Instant::now);
                }
                return Ok(result);
            }
            let reservation = if large {
                tiff::reservation(source, level)?
            } else {
                cost
            };
            let mut permit = decode_control::acquire_conversion(priority, reservation, &|| {
                cancellation.is_cancelled()
            })?;
            let frame = if large {
                cancellation.start_source();
                let input = crate::media_input::MediaInput::open_for_revision(path, source)?;
                let strip = tiff::strip(&input, cost)?;
                let pixels = tiff::preview(&strip, source, max_size, cancellation)?;
                if level == RenderLevel::Preview
                    && max_size == tiff::EDGE
                    && let Some((bytes, facts)) = tiff::camera_payload(&strip, &pixels.facts)
                {
                    super::input::check_cancelled(cancellation)?;
                    return artifacts.publish(
                        bytes,
                        facts,
                        tiff::presentation(),
                        target,
                        level,
                        generation,
                        &request,
                    );
                }
                pixels
            } else {
                decode_with_limit(path, source, max_size, cost, cancellation)?
            };
            let bytes = if stream {
                hsp::encode_preview(frame.image, frame.icc_profile, cancellation)?
            } else {
                pixels::encode_rgba_png(frame.image, frame.icc_profile)?
            };
            let mut facts = frame.facts;
            facts.processing.push(crate::types::ImageOperation::Encode {
                format: "png".into(),
            });
            facts.byte_integrity = crate::types::ByteIntegrity::Reencoded;
            let bytes: Arc<[u8]> = bytes.into();
            if large
                && level == RenderLevel::Thumbnail
                && let Ok(mapped) = usize::try_from(source.size_bytes)
            {
                // The resize and encoder buffers are gone. MediaReadScope can
                // retain the TIFF mapping alongside the PNG during publication.
                permit.shrink_bytes_to(mapped.saturating_add(bytes.len()));
            }
            artifacts.publish_encoded(
                bytes,
                facts,
                ArtifactPresentation {
                    geometry: None,
                    orientation: OrientationState::Applied,
                    color: frame.color,
                    sharpening: SharpeningState::None,
                },
                target,
                level,
                generation,
                &request,
                ArtifactEncoding::Png,
            )
        },
    )
}

fn conversion_cost(path: &Path, bytes: u64) -> Result<usize, MediaError> {
    if crate::formats::is_hsp(path) {
        hsp::cost(bytes)
    } else {
        pixels::estimate(source_dimensions(path)?, 16, bytes)
    }
}

fn source_dimensions(path: &Path) -> Result<crate::types::PixelDimensions, MediaError> {
    crate::media_source::raster_dimensions(path)
        .or_else(|_| crate::backends::libheif::dimensions(path))
}

pub(crate) fn decode_pixels(
    path: &Path,
    source: &SourceRevision,
    target: u32,
    cancellation: &CancellationToken,
) -> Result<MediaPixels, MediaError> {
    let cost = conversion_cost(path, source.size_bytes)?;
    let _permit = decode_control::acquire_pixel_input(cost, &|| cancellation.is_cancelled())?;
    decode_with_limit(path, source, target, cost, cancellation)
}

fn decode_with_limit(
    path: &Path,
    source: &SourceRevision,
    target: u32,
    cost: usize,
    cancellation: &CancellationToken,
) -> Result<MediaPixels, MediaError> {
    super::input::check_cancelled(cancellation)?;
    if crate::formats::is_hsp(path) {
        return hsp::decode(path, source, target, cancellation);
    }
    #[cfg(target_os = "macos")]
    if let Ok(image) = crate::backends::apple_image_io::decode_rgba8(path, target) {
        let encoded = crate::types::EncodedDimensions(source_dimensions(path)?);
        use image::ImageDecoder;
        let input = crate::media_input::MediaInput::open(path)?;
        let orientation = image::ImageReader::new(input.reader())
            .with_guessed_format()
            .ok()
            .and_then(|reader| reader.into_decoder().ok())
            .and_then(|mut decoder| decoder.orientation().ok())
            .map_or(1, image::metadata::Orientation::to_exif);
        let reference = encoded.to_display(orientation);
        let facts = crate::media_source::decoded_facts(
            crate::types::ImageOrigin::PrimaryImage,
            "primary".into(),
            reference,
            reference,
            crate::types::DisplayDimensions((image.width(), image.height()).into()),
            "Apple ImageIO",
        );
        return pixels::finish(
            image,
            facts,
            source,
            crate::CacheColorState::Srgb,
            None,
            target,
            cancellation,
        );
    }
    super::input::check_cancelled(cancellation)?;
    super::raster::decode_with_limit(path, source, target, cost, cancellation)
}
