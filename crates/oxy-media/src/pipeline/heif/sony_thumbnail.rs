//! Color exceptions for verified Sony camera sidebars. The ordinary path
//! publishes the original JPEG and never starts another decoder.
use crate::{
    MediaError,
    cache::{ArtifactPresentation, CacheColorState, OrientationState, SharpeningState},
    control::CancellationToken,
    decode_control::DecodePriority,
    formats::heif::quirks::sony::{EmbeddedJpeg, SidebarColor},
    types::{ArtifactFacts, ByteIntegrity, EncodedDimensions, ImageOperation},
};
use image::{DynamicImage, ImageEncoder, codecs::jpeg::JpegEncoder, metadata::Orientation};
use std::{path::Path, time::Instant};

pub(super) struct Prepared {
    pub bytes: Vec<u8>,
    pub facts: ArtifactFacts,
    pub presentation: ArtifactPresentation,
    pub backend: &'static str,
    pub encode_ms: u64,
    pub queue_wait_ms: u64,
}

pub(super) fn prepare(
    jpeg: EmbeddedJpeg,
    path: &Path,
    priority: DecodePriority,
    cancellation: &CancellationToken,
) -> Result<Prepared, MediaError> {
    #[cfg(not(target_os = "macos"))]
    let _ = (path, priority);
    let mut result = Prepared {
        bytes: jpeg.bytes,
        facts: jpeg.facts,
        presentation: ArtifactPresentation {
            geometry: jpeg.geometry,
            orientation: OrientationState::Metadata,
            color: CacheColorState::EmbeddedOrUnknown,
            sharpening: SharpeningState::None,
        },
        backend: "Sony HIF embedded JPEG",
        encode_ms: 0,
        queue_wait_ms: 0,
    };
    let pixels = match jpeg.color {
        SidebarColor::Original => None,
        SidebarColor::LimitedSrgb(image) => {
            let mut image = expand_studio_range(image);
            let facts = &mut result.facts;
            // This representation replaces the uncommitted EXIF-patched copy.
            facts.processing.clear();
            facts.processing.push(ImageOperation::Decode {
                backend: "JPEG".into(),
            });
            if facts.exif_orientation != 1 {
                image.apply_orientation(
                    Orientation::from_exif(facts.exif_orientation)
                        .ok_or(MediaError::UnqualifiedFrameRepresentation)?,
                );
                facts.processing.push(ImageOperation::Orient {
                    exif: facts.exif_orientation,
                });
                facts.encoded_dimensions = EncodedDimensions(facts.display_dimensions.0);
                facts.exif_orientation = 1;
            }
            Some(image)
        }
        #[cfg(target_os = "macos")]
        SidebarColor::Hlg => {
            let queued = Instant::now();
            let _permit = crate::decode_control::acquire_decode(
                crate::types::RenderLevel::Thumbnail,
                priority,
                &|| cancellation.is_cancelled(),
            )?;
            result.queue_wait_ms = crate::pipeline::artifact::duration_ms(queued);
            hlg_thumbnail(path, &mut result)
        }
    };
    if cancellation.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    if let Some(pixels) = pixels {
        let started = Instant::now();
        let profile = lcms2::Profile::new_srgb()
            .icc()
            .map_err(|error| MediaError::Color(error.to_string()))?;
        result.bytes.clear();
        let mut encoder = JpegEncoder::new_with_quality(&mut result.bytes, 95);
        encoder
            .set_icc_profile(profile)
            .map_err(image::ImageError::Unsupported)?;
        encoder.encode_image(&pixels)?;
        if cancellation.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        result.facts.processing.extend([
            ImageOperation::ColorConvert {
                target: "sRGB".into(),
            },
            ImageOperation::Encode {
                format: "jpeg".into(),
            },
        ]);
        result.facts.byte_integrity = ByteIntegrity::Reencoded;
        result.presentation.orientation = OrientationState::Applied;
        result.presentation.color = CacheColorState::Srgb;
        result.encode_ms = crate::pipeline::artifact::duration_ms(started);
    }
    Ok(result)
}

// JPEG decoding already applied the BT.601 matrix. Expand luma (16..235)
// and the residual chroma (16..240) separately, keeping the sRGB transfer.
fn expand_studio_range(image: DynamicImage) -> DynamicImage {
    let mut rgb = image.into_rgb8();
    for pixel in rgb.pixels_mut() {
        let [r, g, b] = pixel.0.map(f32::from);
        let y = 0.299 * r + 0.587 * g + 0.114 * b;
        let luma = (y - 16.) * (255. / 219.);
        pixel.0 = [r, g, b].map(|c| (luma + (c - y) * (255. / 224.)).round() as u8);
    }
    DynamicImage::ImageRgb8(rgb)
}

#[cfg(target_os = "macos")]
fn hlg_thumbnail(path: &Path, result: &mut Prepared) -> Option<DynamicImage> {
    use crate::{
        backends::{apple_image_io, libheif},
        delivery::THUMBNAIL_EDGE,
        types::DisplayDimensions,
    };
    let item = libheif::embedded::hlg_item(path)?;
    if item.primary != result.facts.detail.reference_dimensions.0 {
        return None;
    }
    // Both create-from-primary flags are disabled. Reject a smaller alternate
    // thumbnail; only the verified medium item can reach this edge.
    let pixels = apple_image_io::embedded_thumbnail(path, THUMBNAIL_EDGE).ok()?;
    let (w, h) = pixels.dimensions();
    if w.max(h) != THUMBNAIL_EDGE
        || !crate::preview_aspect_matches((w, h), (item.upright.width, item.upright.height))
    {
        return None;
    }
    result.backend = "Apple ImageIO embedded HLG thumbnail";
    result.facts = crate::media_source::decoded_facts(
        crate::types::ImageOrigin::EmbeddedPreview,
        format!("heif-thumbnail-item:{}", item.id),
        DisplayDimensions(item.upright),
        DisplayDimensions(item.primary),
        DisplayDimensions((w, h).into()),
        result.backend,
    );
    result.presentation.geometry = None;
    Some(DynamicImage::ImageRgba8(pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{DisplayDimensions, ImageOrigin};

    #[test]
    fn limited_black_and_white_are_preserved_after_rotation_and_encoding() {
        let mut image = image::RgbImage::from_fn(160, 120, |x, _| {
            image::Rgb([if x < 80 { 16 } else { 235 }; 3])
        });
        image.put_pixel(0, 0, image::Rgb([0, 0, 0]));
        let input = EmbeddedJpeg {
            facts: crate::media_source::source_facts(
                ImageOrigin::EmbeddedPreview,
                "camera".into(),
                EncodedDimensions((160, 120).into()),
                8,
                DisplayDimensions((4128, 6192).into()),
            ),
            bytes: vec![],
            geometry: None,
            rule: None,
            color: SidebarColor::LimitedSrgb(DynamicImage::ImageRgb8(image)),
        };
        let result = prepare(
            input,
            Path::new("unused"),
            DecodePriority::Visible,
            &CancellationToken::default(),
        )
        .unwrap();
        let rgb = image::load_from_memory(&result.bytes).unwrap().into_rgb8();
        assert_eq!(rgb.dimensions(), (120, 160));
        assert_eq!(rgb.get_pixel(30, 32).0, [255; 3]);
        assert_eq!(rgb.get_pixel(30, 128).0, [0; 3]);
        assert!(result.bytes.windows(12).any(|w| w == b"ICC_PROFILE\0"));
        assert_eq!(result.facts.exif_orientation, 1);
        assert_eq!(result.facts.source.exif_orientation, 8);
        assert_eq!(result.facts.byte_integrity, ByteIntegrity::Reencoded);
        assert!(result.facts.is_consistent());
        assert!(!result.facts.native_detail());
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires unmodified Sony SHIF fixtures"]
    fn camera_sidebars_distinguish_hlg_limited_and_full_range() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for (name, size, converted) in [
            ("DSC03385.HIF", (512, 342), true),
            ("FSC00119.HIF", (120, 160), true),
            ("sony_guitar_cw90.hif", (120, 160), true),
            ("A7C01843.hif", (160, 120), false),
        ] {
            let path = root.join(name);
            let sidebar = crate::formats::heif::quirks::sony::inspect(&path, None)
                .unwrap()
                .embedded_jpeg
                .unwrap();
            let original = sidebar.bytes.clone();
            let prepared = prepare(
                sidebar,
                &path,
                DecodePriority::Visible,
                &CancellationToken::default(),
            )
            .unwrap();
            assert_eq!(prepared.facts.encoded_dimensions.0, size.into(), "{name}");
            assert_eq!(prepared.bytes != original, converted, "{name}");
            assert_eq!(
                prepared.presentation.color == CacheColorState::Srgb,
                converted
            );
            assert!(prepared.facts.is_consistent());
            assert!(!prepared.facts.native_detail());
        }
    }
}
