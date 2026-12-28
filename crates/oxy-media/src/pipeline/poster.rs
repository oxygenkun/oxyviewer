//! Static video posters share thumbnail cache generations and delivery leases.
//! Only cache misses start a muted, paused, bounded-size decoder.
use super::artifact::{ArtifactCache, ArtifactEncoding};
use crate::{
    MediaError,
    cache::{
        ArtifactPresentation, ArtifactRequirement, CacheColorState, ColorRequirement,
        DetailRequirement, OrientationRequirement, OrientationState, PresentationRequirement,
        SharpeningState,
    },
    control::CancellationToken,
    decode_control::DecodePriority,
    delivery::THUMBNAIL_EDGE,
    policy::VIDEO_POSTER,
    types::{
        ByteIntegrity, DisplayDimensions, ImageOperation, ImageOrigin, PixelDimensions,
        PreviewResult, RenderLevel,
    },
};
use image::{ImageEncoder, codecs::png::PngEncoder};
use std::path::Path;

pub(super) fn thumbnail(
    path: &Path,
    cache_dir: &Path,
    priority: DecodePriority,
    cancellation: &CancellationToken,
) -> Result<PreviewResult, MediaError> {
    let artifacts = ArtifactCache::new(path, cache_dir)?;
    let request = artifacts.request(
        DetailRequirement::Display {
            min_long_edge: THUMBNAIL_EDGE,
        },
        ArtifactRequirement::BoundedThumbnail {
            target: VIDEO_POSTER,
        },
        PresentationRequirement {
            orientation: OrientationRequirement::DisplayCorrect,
            color: ColorRequirement::Any,
            sharpening: SharpeningState::None,
        },
        false,
    );
    let cancelled = || cancellation.is_cancelled();
    let level = RenderLevel::Thumbnail;
    artifacts.coordinate_work(&request, level, VIDEO_POSTER, cancelled, |generation| {
        // Only the producer needs a decoder input. Recheck the original path
        // after waiting for other producers, before opening a replacement.
        let source = crate::source::observe_media_file(path)?;
        if source.revision_id() != artifacts.source_revision_id() {
            return Err(MediaError::StaleSourceRevision);
        }
        let frame = crate::video::poster(&source, priority, cancelled)?;
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        let mut rgba = frame.pixels;
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let layout = frame.status.layout;
        let dimensions = DisplayDimensions(PixelDimensions {
            width: layout.width,
            height: layout.height,
        });
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes).write_image(
            &rgba,
            layout.width,
            layout.height,
            image::ExtendedColorType::Rgba8,
        )?;
        let mut facts = crate::media_source::decoded_facts(
            ImageOrigin::PrimaryImage,
            VIDEO_POSTER.into(),
            dimensions,
            dimensions,
            dimensions,
            "libmpv",
        );
        facts.processing.push(ImageOperation::Encode {
            format: "png".into(),
        });
        facts.byte_integrity = ByteIntegrity::Reencoded;
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        artifacts.publish_encoded(
            bytes.into(),
            facts,
            ArtifactPresentation {
                geometry: None,
                orientation: OrientationState::Applied,
                color: CacheColorState::EmbeddedOrUnknown,
                sharpening: SharpeningState::None,
            },
            VIDEO_POSTER.into(),
            level,
            generation,
            &request,
            ArtifactEncoding::Png,
        )
    })
}
