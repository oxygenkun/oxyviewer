//! Presentation of uncropped JPEGs, including camera previews from RAW.
use super::{PREVIEW_EDGE, fit_image};
use crate::{MediaError, backends::libjpeg, types::EncodedDimensions};
use image::{DynamicImage, ImageDecoder, RgbImage, RgbaImage, metadata::Orientation};

pub(super) fn preview(
    bytes: &[u8],
    decoder: impl ImageDecoder,
    orientation: Orientation,
    cancelled: &impl Fn() -> bool,
) -> Result<RgbaImage, MediaError> {
    let (width, height) = decoder.dimensions();
    // Use 1:1 IDCT. Preserve the original samples for the triangle filter,
    // even if the input is more than twice the target edge.
    let plan = libjpeg::plan_decode(EncodedDimensions((width, height).into()), width.max(height));
    let image = match libjpeg::decode_cancellable(bytes, plan, cancelled) {
        Ok(image) => {
            drop(decoder);
            image
        }
        Err(MediaError::Cancelled) => return Err(MediaError::Cancelled),
        Err(_) if cancelled() => return Err(MediaError::Cancelled),
        // The native wrapper treats even libjpeg warnings as errors. Retain
        // compatibility with images accepted by the portable decoder.
        Err(_) => DynamicImage::from_decoder(decoder)?,
    };
    if cancelled() {
        return Err(MediaError::Cancelled);
    }

    // With no content rectangle the long-edge fit is invariant under EXIF.
    // Resize first so portrait previews never rotate the full camera raster.
    let mut image = fit_image(image, None, PREVIEW_EDGE)?;
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    if let Some(rgb) = image.as_rgb8()
        && matches!(orientation.to_exif(), 5..=8)
    {
        return transpose_rgba(rgb, orientation, cancelled);
    }
    image.apply_orientation(orientation);
    Ok(image.into_rgba8())
}

/// Transpose small strips of source rows into contiguous RGBA spans. This
/// avoids a strided write across the entire texture and a second RGB buffer.
fn transpose_rgba(
    source: &RgbImage,
    orientation: Orientation,
    cancelled: &impl Fn() -> bool,
) -> Result<RgbaImage, MediaError> {
    const ROWS: usize = 32;
    let reverse_x = matches!(
        orientation,
        Orientation::Rotate270 | Orientation::Rotate270FlipH
    );
    let reverse_y = matches!(
        orientation,
        Orientation::Rotate90 | Orientation::Rotate270FlipH
    );
    let (width, height) = source.dimensions();
    let mut output = RgbaImage::new(height, width);
    let (w, h) = (width as usize, height as usize);
    let pixels = source.as_raw().as_chunks::<3>().0;
    let destination = output.as_mut().as_chunks_mut::<4>().0;
    for (index, strip) in pixels.chunks(ROWS * w).enumerate() {
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        let y = index * ROWS;
        let rows = strip.len() / w;
        for (x, line) in destination.chunks_exact_mut(h).enumerate() {
            let x = if reverse_x { w - 1 - x } else { x };
            let span = if reverse_y {
                &mut line[h - y - rows..h - y]
            } else {
                &mut line[y..y + rows]
            };
            for (i, pixel) in span.iter_mut().enumerate() {
                let row = if reverse_y { rows - 1 - i } else { i };
                let [r, g, b] = strip[row * w + x];
                *pixel = [r, g, b, 255];
            }
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{full_pixels, preview_pixels, preview_pixels_cancellable};
    use image::{ImageEncoder, codecs::jpeg::JpegEncoder};
    use std::cell::Cell;

    fn pattern(width: u32, height: u32) -> RgbImage {
        RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x * 73) as u8, (y * 17) as u8, (x * y) as u8])
        })
    }

    #[test]
    fn mirrored_and_rotated_strips_match_upright_pixels_including_partial_rows() {
        let source = pattern(47, 69);
        for code in 5..=8 {
            let orientation = Orientation::from_exif(code).unwrap();
            let mut reference = DynamicImage::ImageRgb8(source.clone());
            reference.apply_orientation(orientation);
            assert_eq!(
                transpose_rgba(&source, orientation, &|| false).unwrap(),
                reference.into_rgba8()
            );
        }
    }

    #[test]
    fn large_preview_filters_native_samples_and_full_keeps_the_original_extent() {
        let source = pattern(8201, 19);
        let mut bytes = Vec::new();
        JpegEncoder::new(&mut bytes).encode_image(&source).unwrap();
        let plan = libjpeg::plan_decode(EncodedDimensions(source.dimensions().into()), 8201);
        let decoded = libjpeg::decode_cancellable(&bytes, plan, &|| false).unwrap();
        let expected = super::super::fit(decoded, None, PREVIEW_EDGE).unwrap();
        let result = preview_pixels(&bytes, None).unwrap();
        assert_eq!(result.dimensions(), (4096, 9));
        assert_eq!(result, expected);
        assert_eq!(full_pixels(&bytes, None).unwrap().dimensions(), (8201, 19));
    }

    #[test]
    fn native_decode_polls_cancellation_inside_the_scan() {
        let mut bytes = Vec::new();
        JpegEncoder::new(&mut bytes)
            .encode_image(&pattern(64, 128))
            .unwrap();
        let polls = Cell::new(0);
        let result = preview_pixels_cancellable(&bytes, None, || {
            polls.set(polls.get() + 1);
            polls.get() == 12
        });
        assert!(matches!(result, Err(MediaError::Cancelled)));
        assert_eq!(polls.get(), 12);
    }

    #[test]
    fn jpeg_preview_still_validates_icc_and_source_allocation() {
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new(&mut bytes);
        encoder.set_icc_profile(vec![0; 128]).unwrap();
        encoder.encode_image(&pattern(16, 16)).unwrap();
        assert!(matches!(
            preview_pixels(&bytes, None),
            Err(MediaError::Color(_))
        ));

        let frame = bytes
            .windows(2)
            .position(|mark| mark == [0xff, 0xc0])
            .unwrap();
        bytes[frame + 5..frame + 9].copy_from_slice(&[0x40, 0, 0x40, 0]);
        assert!(matches!(
            preview_pixels(&bytes, None),
            Err(MediaError::InvalidMediaRequest)
        ));
    }
}
