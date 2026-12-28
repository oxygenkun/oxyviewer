//! Presentation of uncropped JPEGs, including camera previews from RAW.
use super::{MAX_DECODE_BYTES, PREVIEW_EDGE, fit_extent, fit_image, resize_rgb};
use crate::{MediaError, backends::libjpeg, types::EncodedDimensions};
use fast_image_resize::ResizeOptions;
use image::{DynamicImage, ImageDecoder, RgbImage, RgbaImage, math::Rect, metadata::Orientation};
use std::{sync::Mutex, thread};

// One optional helper across both native decoding and preview resizing.
static HELPER: Mutex<()> = Mutex::new(());

pub(super) fn preview(
    bytes: &[u8],
    decoder: impl ImageDecoder,
    orientation: Orientation,
    cancelled: &impl Fn() -> bool,
) -> Result<RgbaImage, MediaError> {
    let (width, height) = decoder.dimensions();
    let source = EncodedDimensions((width, height).into());
    let image = if decoder.total_bytes() > MAX_DECODE_BYTES {
        // The portable decoder owns a copy of the input and would allocate
        // the complete raster. Never fall back to it for oversized originals.
        drop(decoder);
        let plan = reduced_preview(source, bytes.len())?;
        libjpeg::decode_cancellable(bytes, plan, cancelled)?
    } else {
        // Preserve 1:1 IDCT for the triangle filter when native samples fit.
        let plan = libjpeg::plan_decode(source, width.max(height));
        match libjpeg::decode_cancellable(bytes, plan, cancelled) {
            Ok(image) => {
                drop(decoder);
                image
            }
            Err(MediaError::Cancelled) => return Err(MediaError::Cancelled),
            Err(_) if cancelled() => return Err(MediaError::Cancelled),
            // The native wrapper treats even libjpeg warnings as errors. Retain
            // compatibility with images accepted by the portable decoder.
            Err(_) => DynamicImage::from_decoder(decoder)?,
        }
    };
    present(image, orientation, cancelled)
}

pub(super) fn reduced_base(
    source: EncodedDimensions,
    bytes: &[u8],
    orientation: Orientation,
    rows: &libjpeg::RestartRows,
    cancelled: &(impl Fn() -> bool + Sync),
) -> Result<RgbaImage, MediaError> {
    let plan = reduced_preview(source, bytes.len())?;
    let image = if thread::available_parallelism().is_ok_and(|n| n.get() >= 4)
        && let Ok(_slot) = HELPER.try_lock()
    {
        libjpeg::reduced_halves(bytes, plan, rows, cancelled)?
    } else {
        libjpeg::decode_cancellable(bytes, plan, cancelled)?
    };
    present(image, orientation, cancelled)
}

fn present(
    image: DynamicImage,
    orientation: Orientation,
    cancelled: &impl Fn() -> bool,
) -> Result<RgbaImage, MediaError> {
    if cancelled() {
        return Err(MediaError::Cancelled);
    }

    // With no content rectangle the long-edge fit is invariant under EXIF.
    // Resize first so portrait previews never rotate the full camera raster.
    let mut image = fit_preview(image)?;
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    if let Some(rgb) = image.as_rgb8()
        && matches!(orientation.to_exif(), 5..=8)
    {
        return transpose_rgba(rgb, orientation, cancelled);
    }
    image.apply_orientation(orientation);
    if let Some(rgb) = image.as_rgb8() {
        return Ok(opaque_rgba(rgb));
    }
    Ok(image.into_rgba8())
}

/// One half-size IDCT still has at least 4096 samples on the long edge
/// whenever an RGB8 source exceeds the decode limit. Reserve the encoded
/// input and two reduced RGB buffers for decode and resampling.
fn reduced_preview(
    source: EncodedDimensions,
    length: usize,
) -> Result<libjpeg::DecodePlan, MediaError> {
    let edge = source.0.width.max(source.0.height);
    let plan = libjpeg::plan_decode(source, edge / 2).single_scan_only();
    let scaled = plan.output.0;
    let bytes = u64::from(scaled.width) * u64::from(scaled.height) * 6;
    if bytes.saturating_add(length as u64) > MAX_DECODE_BYTES {
        return Err(MediaError::InvalidMediaRequest);
    }
    Ok(plan)
}

fn opaque_rgba(rgb: &RgbImage) -> RgbaImage {
    let mut output = RgbaImage::new(rgb.width(), rgb.height());
    // Four adjacent pixels give the compiler a fixed 16-byte store. Keep
    // the final partial group for odd dimensions and smaller camera embeds.
    let expand = |input: &[u8], out: &mut [u8]| {
        let pixels = input.as_chunks::<3>().0;
        for (&[r, g, b], rgba) in pixels.iter().zip(out.as_chunks_mut::<4>().0) {
            *rgba = [r, g, b, 255];
        }
    };
    let (groups, tail) = rgb.as_raw().as_chunks::<12>();
    let (dest, remaining) = output.as_mut().as_chunks_mut::<16>();
    for (input, out) in groups.iter().zip(dest) {
        expand(input, out);
    }
    expand(tail, remaining);
    output
}

fn fit_preview(image: DynamicImage) -> Result<DynamicImage, MediaError> {
    // One extra CPU at most across foreground and speculative work. Never
    // queue behind another image or start a helper for a small preview.
    if let Some(rgb) = image.as_rgb8()
        && rgb.width().max(rgb.height()) > PREVIEW_EDGE
        && rgb.width().min(rgb.height()) >= 1024
        && thread::available_parallelism().is_ok_and(|n| n.get() >= 4)
        && let Ok(_slot) = HELPER.try_lock()
    {
        return resize_halves(rgb).map(DynamicImage::ImageRgb8);
    }
    fit_image(image, None, PREVIEW_EDGE)
}

fn resize_halves(source: &RgbImage) -> Result<RgbImage, MediaError> {
    let (w, h) = fit_extent(source.width(), source.height(), PREVIEW_EDGE);
    // Split only the 4096-pixel axis. Its sample spacing is exactly
    // representable even for odd source dimensions. Both halves filter
    // against the entire source, including taps across the join.
    let (dx, dy) = if w == PREVIEW_EDGE { (2, 1) } else { (1, 2) };
    let sw = f64::from(source.width()) / f64::from(dx);
    let sh = f64::from(source.height()) / f64::from(dy);
    let half = |x, y| {
        resize_rgb(
            source,
            w / dx,
            h / dy,
            ResizeOptions::new().crop(x, y, sw, sh),
        )
    };
    thread::scope(|scope| {
        let Ok(first) = thread::Builder::new()
            .name("preview-resize".into())
            .spawn_scoped(scope, || half(0., 0.))
        else {
            return resize_rgb(source, w, h, ResizeOptions::new());
        };
        let second = half(
            f64::from(source.width()) - sw,
            f64::from(source.height()) - sh,
        );
        let first = first
            .join()
            .map_err(|_| MediaError::CacheArtifact("JPEG resize worker failed".into()))??;
        let second = second?;
        // Interleave rows for a horizontal split, concatenate for a vertical split.
        let chunk = if dx == 2 {
            first.width() as usize * 3
        } else {
            first.len()
        };
        let mut raw = Vec::with_capacity(first.len() + second.len());
        for (a, b) in first.chunks_exact(chunk).zip(second.chunks_exact(chunk)) {
            raw.extend_from_slice(a);
            raw.extend_from_slice(b);
        }
        RgbImage::from_raw(w, h, raw).ok_or(MediaError::InvalidMediaRequest)
    })
}

/// Transpose small strips of source rows into contiguous RGBA spans. This
/// avoids a strided write across the entire texture and a second RGB buffer.
pub(super) fn transpose_rgba(
    source: &RgbImage,
    orientation: Orientation,
    cancelled: &impl Fn() -> bool,
) -> Result<RgbaImage, MediaError> {
    let frame = Rect {
        x: 0,
        y: 0,
        width: source.height(),
        height: source.width(),
    };
    transpose(source, orientation, frame, cancelled, |[r, g, b]| {
        [r, g, b, 255]
    })
}

/// The requested rectangle is in display coordinates, after EXIF orientation.
pub(super) fn transpose(
    source: &RgbImage,
    orientation: Orientation,
    rect: Rect,
    cancelled: &impl Fn() -> bool,
    convert: impl Fn([u8; 3]) -> [u8; 4],
) -> Result<RgbaImage, MediaError> {
    const ROWS: usize = 32;
    if rect.width == 0
        || rect.height == 0
        || rect
            .x
            .checked_add(rect.width)
            .is_none_or(|x| x > source.height())
        || rect
            .y
            .checked_add(rect.height)
            .is_none_or(|y| y > source.width())
    {
        return Err(MediaError::InvalidMediaRequest);
    }
    let reverse_x = matches!(
        orientation,
        Orientation::Rotate270 | Orientation::Rotate270FlipH
    );
    let reverse_y = matches!(
        orientation,
        Orientation::Rotate90 | Orientation::Rotate270FlipH
    );
    // Source rows become output columns. Restrict the strip traversal
    // to those rows, keeping the full source stride for each column.
    let first_row = if reverse_y {
        source.height() - rect.x - rect.width
    } else {
        rect.x
    } as usize;
    let mut output = RgbaImage::new(rect.width, rect.height);
    let (w, h) = (source.width() as usize, rect.width as usize);
    let pixels = &source.as_raw().as_chunks::<3>().0[first_row * w..(first_row + h) * w];
    let destination = output.as_mut().as_chunks_mut::<4>().0;
    for (index, strip) in pixels.chunks(ROWS * w).enumerate() {
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        let y = index * ROWS;
        let rows = strip.len() / w;
        for (x, line) in destination.chunks_exact_mut(h).enumerate() {
            let x = rect.y as usize + x;
            let x = if reverse_x { w - 1 - x } else { x };
            let span = if reverse_y {
                &mut line[h - y - rows..h - y]
            } else {
                &mut line[y..y + rows]
            };
            for (i, pixel) in span.iter_mut().enumerate() {
                let row = if reverse_y { rows - 1 - i } else { i };
                *pixel = convert(strip[row * w + x]);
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
    fn opaque_channels_include_every_partial_group() {
        for width in 1..=9 {
            let source = pattern(width, 5);
            assert_eq!(
                opaque_rgba(&source),
                DynamicImage::ImageRgb8(source).into_rgba8()
            );
        }
    }

    #[test]
    fn resize_halves_match_full_filter_at_odd_edges_and_across_the_join() {
        for (width, height) in [
            (4097, 35),
            (31, 4139),
            (6240, 79),
            (105, 7008),
            (8192, 69),
            (9505, 81),
        ] {
            let source = pattern(width, height);
            let actual = resize_halves(&source).unwrap();
            let expected = fit_image(DynamicImage::ImageRgb8(source), None, PREVIEW_EDGE).unwrap();
            let expected = expected.as_rgb8().unwrap();
            assert_eq!(actual.dimensions(), expected.dimensions());
            assert!(actual == *expected, "source {width}x{height}");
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
    fn reduced_jpeg_preview_keeps_detail_and_bounds_the_working_set() {
        let source = EncodedDimensions((11648, 8736).into());
        let plan = reduced_preview(source, 68_000_000).unwrap();
        assert_eq!(plan.output.0, (5824, 4368).into());
        assert!(reduced_preview(source, 128 * 1024 * 1024).is_err());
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
