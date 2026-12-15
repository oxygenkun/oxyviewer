//! Presentation of an already admitted, encoded preview for native windows.
use crate::{MediaError, types::PreviewGeometry};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage, imageops::FilterType};
use lcms2::{Flags, Intent, PixelFormat, Profile, Transform};
use std::io::Cursor;

/// Decode one leased preview off the UI thread. Keep a single texture below
/// 64 MiB even when the preview is a passthrough camera original.
pub fn preview_pixels(
    bytes: &[u8],
    geometry: Option<PreviewGeometry>,
) -> Result<RgbaImage, MediaError> {
    preview_pixels_cancellable(bytes, geometry, || false)
}

/// Stop superseded preview work between native decode, orientation, resizing and color conversion.
pub fn preview_pixels_cancellable(
    bytes: &[u8],
    geometry: Option<PreviewGeometry>,
    cancelled: impl Fn() -> bool,
) -> Result<RgbaImage, MediaError> {
    pixels(bytes, geometry, 4096, cancelled)
}

/// Native loupe: retain source pixels within the decoder allocation budget.
/// Callers must split the result before uploading large textures.
pub fn full_pixels(
    bytes: &[u8],
    geometry: Option<PreviewGeometry>,
) -> Result<RgbaImage, MediaError> {
    full_pixels_cancellable(bytes, geometry, || false)
}

/// Stop superseded full work between native decode, orientation, resizing and color conversion.
pub fn full_pixels_cancellable(
    bytes: &[u8],
    geometry: Option<PreviewGeometry>,
    cancelled: impl Fn() -> bool,
) -> Result<RgbaImage, MediaError> {
    pixels(bytes, geometry, 16_384, cancelled)
}

fn pixels(
    bytes: &[u8],
    geometry: Option<PreviewGeometry>,
    edge: u32,
    cancelled: impl Fn() -> bool,
) -> Result<RgbaImage, MediaError> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 * 1024 * 1024);
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    if decoder.total_bytes() > 256 * 1024 * 1024 {
        return Err(MediaError::InvalidMediaRequest);
    }
    let orientation = decoder.orientation()?;
    let profile = decoder.icc_profile()?;
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    let mut image = DynamicImage::from_decoder(decoder)?;
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    image.apply_orientation(orientation);
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    let mut pixels = fit(image, geometry, edge)?;
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    if let Some(bytes) = profile {
        let profile = Profile::new_icc(&bytes).map_err(|e| MediaError::Color(e.to_string()))?;
        if profile.color_space() != lcms2::ColorSpaceSignature::RgbData {
            return Err(MediaError::Color("expected an RGB preview profile".into()));
        }
        let transform = Transform::<u8, u8>::new_flags(
            &profile,
            PixelFormat::RGBA_8,
            &Profile::new_srgb(),
            PixelFormat::RGBA_8,
            Intent::RelativeColorimetric,
            Flags::COPY_ALPHA,
        )
        .map_err(|e| MediaError::Color(e.to_string()))?;
        transform.transform_in_place(pixels.as_mut());
    }
    Ok(pixels)
}

fn fit(
    mut image: DynamicImage,
    geometry: Option<PreviewGeometry>,
    limit: u32,
) -> Result<RgbaImage, MediaError> {
    let (width, height) = if let Some(geometry) = geometry {
        let rect = geometry.content_rect;
        if rect.width == 0
            || rect.height == 0
            || rect
                .x
                .checked_add(rect.width)
                .is_none_or(|x| x > image.width())
            || rect
                .y
                .checked_add(rect.height)
                .is_none_or(|y| y > image.height())
        {
            return Err(MediaError::InvalidMediaRequest);
        }
        if (rect.width, rect.height) != (image.width(), image.height()) {
            image = image.crop_imm(rect.x, rect.y, rect.width, rect.height);
        }
        (geometry.display_size.width, geometry.display_size.height)
    } else {
        (image.width(), image.height())
    };
    if width == 0 || height == 0 {
        return Err(MediaError::InvalidMediaRequest);
    }
    // Display size defines aspect, not the amount of detail in a small embed.
    let edge = image.width().max(image.height()).min(limit);
    let scale = f64::from(edge) / f64::from(width.max(height));
    let scaled = |side| (f64::from(side) * scale).round().max(1.) as u32;
    let (w, h) = (scaled(width), scaled(height));
    if u64::from(w) * u64::from(h) > 64 * 1024 * 1024 {
        return Err(MediaError::InvalidMediaRequest);
    }
    if (w, h) != (image.width(), image.height()) {
        image = match image {
            DynamicImage::ImageRgb8(rgb) => {
                use fast_image_resize::{PixelType, ResizeAlg, ResizeOptions, Resizer, images};
                let input =
                    images::ImageRef::new(rgb.width(), rgb.height(), rgb.as_raw(), PixelType::U8x3)
                        .map_err(|_| MediaError::InvalidMediaRequest)?;
                let mut output = images::Image::new(w, h, PixelType::U8x3);
                Resizer::new()
                    .resize(
                        &input,
                        &mut output,
                        &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(
                            fast_image_resize::FilterType::Bilinear,
                        )),
                    )
                    .map_err(|e| MediaError::CacheArtifact(e.to_string()))?;
                DynamicImage::ImageRgb8(
                    image::RgbImage::from_raw(w, h, output.into_vec())
                        .ok_or(MediaError::InvalidMediaRequest)?,
                )
            }
            other => other.resize_exact(w, h, FilterType::Triangle),
        };
    }
    Ok(image.into_rgba8())
}

/// Convert a display-ready HEIF tile once, respecting row padding.
pub fn tile_pixels(tile: crate::HeifTile) -> Result<RgbaImage, MediaError> {
    match tile.payload {
        crate::HeifTileData::Jpeg(bytes) => full_pixels(&bytes, None),
        crate::HeifTileData::Rgba { stride, bytes } => {
            let stride = stride as usize;
            let row = tile.width as usize * 4;
            if row == 0
                || stride < row
                || stride.checked_mul(tile.height as usize) != Some(bytes.len())
            {
                return Err(MediaError::InvalidMediaRequest);
            }
            let raw = bytes
                .chunks_exact(stride)
                .flat_map(|chunk| chunk[..row].iter().copied())
                .collect();
            RgbaImage::from_raw(tile.width, tile.height, raw).ok_or(MediaError::InvalidMediaRequest)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{PreviewContentRect, PreviewDisplaySize};

    #[test]
    fn superseded_pixels_skip_resize_and_color_conversion() {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode(&[0, 0, 0], 1, 1, image::ExtendedColorType::Rgb8)
            .unwrap();
        let polls = std::cell::Cell::new(0);
        let result = preview_pixels_cancellable(&bytes, None, || {
            polls.set(polls.get() + 1);
            polls.get() == 2
        });
        assert!(matches!(result, Err(MediaError::Cancelled)));
        assert_eq!(polls.get(), 2);
    }

    #[test]
    fn rgb_preview_matches_triangle_reference() {
        let source = DynamicImage::ImageRgb8(image::RgbImage::from_fn(503, 307, |x, y| {
            image::Rgb([(x * 9) as u8, (y * 7) as u8, (x * y) as u8])
        }));
        let result = fit(source.clone(), None, 183).unwrap();
        let reference = source
            .resize_exact(result.width(), result.height(), FilterType::Triangle)
            .into_rgba8();
        let max = result
            .iter()
            .zip(reference.iter())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(max <= 2, "max RGB error {max}");
    }

    #[test]
    fn exif_orientation_is_applied_once() {
        use image::ImageEncoder;
        let source = image::RgbImage::from_fn(16, 8, |x, _| {
            image::Rgb(if x < 8 { [255, 0, 0] } else { [0, 0, 255] })
        });
        let mut jpg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 100)
            .write_image(&source, 16, 8, image::ExtendedColorType::Rgb8)
            .unwrap();
        for code in 1..=8u8 {
            let mut bytes = jpg[..2].to_vec();
            bytes.extend_from_slice(
                b"\xff\xe1\x00\x22Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0",
            );
            bytes.extend_from_slice(&[code, 0, 0, 0, 0, 0, 0, 0]);
            bytes.extend_from_slice(&jpg[2..]);
            let oriented = full_pixels(&bytes, None).unwrap();
            assert_eq!(
                oriented.dimensions(),
                if code <= 4 { (16, 8) } else { (8, 16) }
            );
            let pixel = oriented.get_pixel(0, 0);
            assert_eq!(
                pixel[0] > pixel[2],
                matches!(code, 1 | 4 | 5 | 6),
                "orientation {code}"
            );
        }
    }

    #[test]
    fn crops_padding_and_uses_display_aspect_without_upscaling() {
        let image = DynamicImage::new_rgb8(100, 100);
        let mut geometry = PreviewGeometry {
            display_size: PreviewDisplaySize {
                width: 6000,
                height: 4000,
            },
            content_rect: PreviewContentRect {
                x: 5,
                y: 10,
                width: 90,
                height: 80,
            },
        };
        assert_eq!(
            fit(image.clone(), Some(geometry), 4096)
                .unwrap()
                .dimensions(),
            (90, 60)
        );
        geometry.content_rect.x = u32::MAX;
        assert!(fit(image, Some(geometry), 4096).is_err());
    }

    #[test]
    fn limits_texture_and_rejects_invalid_input() {
        assert_eq!(
            fit(DynamicImage::new_rgb8(8192, 32), None, 4096)
                .unwrap()
                .dimensions(),
            (4096, 16)
        );
        assert!(preview_pixels(b"broken", None).is_err());
    }

    #[test]
    fn srgb_conversion_preserves_channels_and_alpha() {
        use image::{ImageEncoder, codecs::png::PngEncoder};
        let mut bytes = Vec::new();
        let mut encoder = PngEncoder::new(&mut bytes);
        encoder
            .set_icc_profile(Profile::new_srgb().icc().unwrap())
            .unwrap();
        encoder
            .write_image(&[210, 70, 33, 100], 1, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        assert_eq!(
            preview_pixels(&bytes, None).unwrap().as_raw(),
            &[210, 70, 33, 100]
        );
    }
}
