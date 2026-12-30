use super::input::{MediaPixels, check_cancelled};
use crate::control::CancellationToken;
use crate::types::{
    ArtifactFacts, DisplayDimensions, EncodedDimensions, ImageOperation, PixelDimensions,
};
use crate::{CacheColorState, MediaError, SourceRevision};
use image::{DynamicImage, metadata::Orientation};

pub(super) const WORKSPACE_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn orient(
    image: &mut DynamicImage,
    facts: &mut ArtifactFacts,
    orientation: Orientation,
) {
    image.apply_orientation(orientation);
    if orientation != Orientation::NoTransforms {
        facts.processing.push(ImageOperation::Orient {
            exif: orientation.to_exif(),
        });
    }
}

pub(super) fn fit(image: DynamicImage, target: u32) -> DynamicImage {
    if image.width().max(image.height()) > target {
        image.resize(target, target, image::imageops::FilterType::Triangle)
    } else {
        image
    }
}

pub(super) fn finish(
    image: DynamicImage,
    mut facts: ArtifactFacts,
    revision: &SourceRevision,
    color: CacheColorState,
    icc_profile: Option<Vec<u8>>,
    target: u32,
    cancellation: &CancellationToken,
) -> Result<MediaPixels, MediaError> {
    check_cancelled(cancellation)?;
    let image = fit(image, target);
    facts.resize(DisplayDimensions((image.width(), image.height()).into()));
    facts.encoded_dimensions = EncodedDimensions(facts.display_dimensions.0);
    facts.exif_orientation = 1;
    check_cancelled(cancellation)?;
    Ok(MediaPixels {
        source_revision: revision.clone(),
        image,
        facts,
        color,
        icc_profile,
        cache_hit: false,
    })
}

pub(super) fn encode_rgba_png(
    image: DynamicImage,
    icc_profile: Option<Vec<u8>>,
) -> Result<Vec<u8>, MediaError> {
    use image::{ImageEncoder, codecs::png::PngEncoder};

    // Reuse an RGBA frame, or release the original before encoding the conversion.
    let rgba = image.into_rgba8();
    let mut bytes = Vec::new();
    let mut encoder = PngEncoder::new(&mut bytes);
    if let Some(profile) = icc_profile {
        encoder
            .set_icc_profile(profile)
            .map_err(|error| MediaError::Color(error.to_string()))?;
    }
    encoder.write_image(
        &rgba,
        rgba.width(),
        rgba.height(),
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(bytes)
}

pub(super) fn pixel_bytes(
    dimensions: PixelDimensions,
    bytes_per_pixel: u64,
) -> Result<u64, MediaError> {
    u64::from(dimensions.width)
        .checked_mul(u64::from(dimensions.height))
        .and_then(|n| n.checked_mul(bytes_per_pixel))
        .ok_or(MediaError::InvalidMediaRequest)
}

pub(super) fn estimate(
    dimensions: PixelDimensions,
    bytes_per_pixel: u64,
    encoded_bytes: u64,
) -> Result<usize, MediaError> {
    pixel_bytes(dimensions, bytes_per_pixel)?
        .checked_add(encoded_bytes)
        .and_then(|n| n.checked_add(WORKSPACE_BYTES as u64))
        .and_then(|n| usize::try_from(n).ok())
        .ok_or(MediaError::InvalidMediaRequest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageDecoder, codecs::png::PngDecoder};
    use std::io::Cursor;

    #[test]
    fn png_encoding_preserves_rgba_values_and_profile_after_consuming_the_frame() {
        let icc = lcms2::Profile::new_srgb().icc().unwrap();
        let rgba = image::RgbaImage::from_fn(3, 2, |x, y| {
            image::Rgba([12, x as u8, 255, (y * 127) as u8])
        });
        let rgb = DynamicImage::from(rgba.clone()).into_rgb8();
        for (frame, profile) in [
            (DynamicImage::from(rgba), Some(icc)),
            (DynamicImage::from(rgb), None),
        ] {
            let expected = frame.to_rgba8();
            let png = encode_rgba_png(frame, profile.clone()).unwrap();
            let mut decoder = PngDecoder::new(Cursor::new(&png)).unwrap();
            assert_eq!(decoder.icc_profile().unwrap(), profile);
            assert_eq!(
                image::load_from_memory(&png).unwrap().into_rgba8(),
                expected
            );
        }
    }
}
