//! HSP stores its camera-rendered SDR view separately from the HLG primary.
//! Keep the primary canvas for coverage and never promote the JPEG to Full.
use crate::{
    MediaError, SourceRevision,
    backends::libjpeg,
    control::CancellationToken,
    decode_control::DecodePriority,
    formats::{hsp, jpeg},
    media_input::MediaInput,
    pipeline::{input::MediaPixels, jpeg_transform, pixels},
    types::EncodedDimensions,
};
use std::path::Path;

pub(super) const EDGE: u32 = 1620;
const PREVIEW: EncodedDimensions = EncodedDimensions(crate::types::PixelDimensions {
    width: EDGE,
    height: 1080,
});

pub(super) fn cost(bytes: u64) -> Result<usize, MediaError> {
    pixels::estimate(PREVIEW.0, 24, bytes)
}

pub(super) fn decode(
    path: &Path,
    source: &SourceRevision,
    target: u32,
    cancellation: &CancellationToken,
) -> Result<MediaPixels, MediaError> {
    let input = MediaInput::open_for_revision(path, source)?;
    let frame = hsp::probe(input.bytes()).ok_or(MediaError::UnqualifiedFrameRepresentation)?;
    let mut primary = jpeg::Header {
        encoded_dimensions: Some(frame.encoded),
        ..Default::default()
    };
    primary.exif.orientation = Some(frame.orientation.into());
    let mut decoded = jpeg_transform::decode_frame(
        frame.jpeg,
        &primary,
        Some(&frame.header),
        libjpeg::plan_decode(PREVIEW, target),
        target,
        cancellation,
    )?;
    decoded.facts.source.candidate_id = "hsp-ifd2".into();
    pixels::finish(
        decoded.image,
        decoded.facts,
        source,
        decoded.presentation.color,
        decoded.profile,
        target,
        cancellation,
    )
}

#[cfg(not(target_os = "macos"))]
pub(super) fn full(
    _path: &Path,
    _cache_dir: &Path,
    _priority: DecodePriority,
    _cancellation: &CancellationToken,
) -> Result<crate::types::PreviewResult, MediaError> {
    Err(MediaError::NativeDecoderUnavailable)
}

#[cfg(target_os = "macos")]
pub(super) fn full(
    path: &Path,
    cache_dir: &Path,
    priority: DecodePriority,
    cancellation: &CancellationToken,
) -> Result<crate::types::PreviewResult, MediaError> {
    use crate::{
        backends::apple_image_io,
        cache::{ArtifactRequirement, DetailRequirement},
        pipeline::{
            artifact::{ArtifactCache, applied_srgb, applied_srgb_requirement},
            input::check_cancelled,
        },
        types::{ByteIntegrity, ImageOperation, ImageOrigin, RenderLevel},
    };

    const TARGET: &str = "hsp-hlg-imageio-srgb-v1";
    let artifacts = ArtifactCache::new(path, cache_dir)?;
    let request = artifacts.request(
        DetailRequirement::NativeDetail,
        ArtifactRequirement::ExactVariant {
            origin: ImageOrigin::PrimaryImage,
            target: TARGET.into(),
        },
        applied_srgb_requirement(),
        false,
    );
    // Only an exact live app waiter can take the private JPEG after a
    // background transcode loses its selection during the ImageIO call.
    let stage = artifacts
        .publishes_to_app()
        .then(|| crate::pipeline::artifact::NativeStage::new(priority));
    artifacts.coordinate_staged_work(
        &request,
        RenderLevel::Full,
        TARGET,
        || cancellation.is_cancelled(),
        stage.as_ref(),
        |generation| {
            check_cancelled(cancellation)?;
            let input = MediaInput::open_for_revision(path, &request.source_revision)?;
            let frame =
                hsp::probe(input.bytes()).ok_or(MediaError::UnqualifiedFrameRepresentation)?;
            let display = frame.encoded.to_display(frame.orientation);
            let destination = if let Some(staged) = stage.as_ref().and_then(|s| s.take(generation))
            {
                artifacts.check_generation(generation)?;
                staged.output
            } else {
                // Reserve the encoded copy, decoded surface and sRGB raster
                // only while producing the JPEG, after staging its output.
                let cost = pixels::estimate(display.0, 8, frame.hevc.len() as u64)?;
                let destination = artifacts.temporary_jpeg()?;
                {
                    let _permit =
                        crate::decode_control::acquire_conversion(priority, cost, &|| {
                            cancellation.is_cancelled()
                        })?;
                    let wrapped = hsp::heif::wrap(&frame)
                        .ok_or(MediaError::UnqualifiedFrameRepresentation)?;
                    apple_image_io::transcode_jpeg_bytes(&wrapped, &destination, 95, &|| {
                        cancellation.is_cancelled()
                    })?;
                }
                if cancellation.is_cancelled() {
                    if let Some(stage) = &stage {
                        stage.offer(generation, destination, None);
                    }
                    return Err(MediaError::Cancelled);
                }
                destination
            };
            check_cancelled(cancellation)?;
            if image::image_dimensions(&destination)? != (display.0.width, display.0.height) {
                return Err(MediaError::UnqualifiedFrameRepresentation);
            }
            let mut facts = crate::media_source::source_facts(
                ImageOrigin::PrimaryImage,
                "hsp-hevc".into(),
                frame.encoded,
                frame.orientation,
                display,
            );
            facts.processing.push(ImageOperation::Decode {
                backend: "Apple ImageIO".into(),
            });
            if frame.orientation != 1 {
                facts.processing.push(ImageOperation::Orient {
                    exif: frame.orientation,
                });
            }
            facts.processing.push(ImageOperation::ColorConvert {
                target: "sRGB".into(),
            });
            facts.processing.push(ImageOperation::Encode {
                format: "jpeg".into(),
            });
            facts.encoded_dimensions = EncodedDimensions(display.0);
            facts.exif_orientation = 1;
            facts.byte_integrity = ByteIntegrity::Reencoded;
            artifacts.publish_staged(
                destination,
                facts,
                applied_srgb(),
                TARGET.into(),
                RenderLevel::Full,
                generation,
                &request,
            )
        },
    )
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use crate::decode_control::LAST_CONVERSION_PRIORITY;
    use crate::types::{AssetKind, ImageOrigin, PreviewPriority, RenderLevel};

    #[test]
    #[ignore = "requires the Panasonic S5 HSP fixture"]
    fn hsp_cached_full_does_not_replace_camera_sdr() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras/_PAN0301.HSP");
        let cache = tempfile::tempdir().unwrap();
        let token = CancellationToken::default();
        let load = |level, admission| {
            LAST_CONVERSION_PRIORITY.set(None);
            let result = crate::preview(
                &path,
                cache.path(),
                level,
                PreviewPriority::Preload,
                AssetKind::Tiff,
                &token,
            )
            .unwrap();
            assert_eq!(LAST_CONVERSION_PRIORITY.take(), admission, "{level:?}");
            let facts = result.image_facts.unwrap();
            assert!(facts.is_consistent());
            assert_eq!(facts.detail.reference_dimensions.0, (5984, 4000).into());
            assert_eq!(facts.native_detail(), level == RenderLevel::Full);
            (facts.source.origin, result.width, result.height)
        };
        for admission in [Some(DecodePriority::Background), None] {
            assert_eq!(
                load(RenderLevel::Full, admission),
                (ImageOrigin::PrimaryImage, 5984, 4000)
            );
            assert_eq!(
                load(RenderLevel::Preview, admission),
                (ImageOrigin::EmbeddedPreview, 1620, 1080)
            );
            assert_eq!(
                load(RenderLevel::Thumbnail, admission),
                (ImageOrigin::EmbeddedPreview, 512, 341)
            );
        }
    }
}
