//! Presentation of uncropped JPEGs, including camera previews from RAW.
use super::{MAX_DECODE_BYTES, PREVIEW_EDGE, fit_extent, fit_image, resize_rgb_into};
use crate::{MediaError, backends::libjpeg, types::EncodedDimensions};
use fast_image_resize::{
    ImageView, ImageViewMut, ResizeOptions, Resizer,
    images::{TypedImage, TypedImageRef},
    pixels::U8x3,
};
use image::{DynamicImage, ImageDecoder, RgbImage, RgbaImage, math::Rect, metadata::Orientation};
use lcms2::PixelFormat;
use std::{
    num::NonZeroU32,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

// One optional helper across native decoding, preview resizing and zoom color conversion.
static HELPER: Mutex<()> = Mutex::new(());

fn convert_bands(
    pixels: &mut [u8],
    profile: &[u8],
    layout: PixelFormat,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), MediaError> {
    let transform = super::srgb_transform(profile, layout)?;
    for band in pixels.chunks_mut(layout.bytes_per_pixel() * 256 * 1024) {
        transform.transform_in_place(band);
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
    }
    Ok(())
}

pub(super) fn convert_dcf(
    pixels: &mut [u8],
    profile: &[u8],
    read: super::DecodeCheck<'_>,
) -> Result<(), MediaError> {
    let layout = PixelFormat::RGB_8;
    parallel_color(pixels, profile, layout, read)
        .unwrap_or_else(|| convert_bands(pixels, profile, layout, read.cancellation()))
}

pub(super) fn parallel_color(
    pixels: &mut [u8],
    profile: &[u8],
    layout: PixelFormat,
    read: super::DecodeCheck<'_>,
) -> Option<Result<(), MediaError>> {
    // Fit is capped at 4096 per side. Leave smaller previews on the
    // cached serial transform, and keep the separate Full threshold.
    let count = pixels.len() / layout.bytes_per_pixel();
    let cancelled = match read {
        super::DecodeCheck::Fit {
            waiting_for_fit,
            cancelled,
            ..
        } if count >= 8 * 1024 * 1024 && waiting_for_fit() => cancelled,
        super::DecodeCheck::Zoom {
            requested,
            cancelled,
        } if count >= 32 * 1024 * 1024 && requested() => cancelled,
        _ => return None,
    };
    if thread::available_parallelism().is_ok_and(|n| n.get() >= 4)
        && let Ok(_slot) = HELPER.try_lock()
    {
        return convert_halves(pixels, profile, layout, cancelled);
    }
    None
}

// Split on a whole pixel. Each thread owns its LCMS transform and its
// output slice. Only a failed spawn can safely retry the entire buffer.
fn convert_halves(
    pixels: &mut [u8],
    profile: &[u8],
    layout: PixelFormat,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Option<Result<(), MediaError>> {
    let stride = layout.bytes_per_pixel();
    let (left, right) = pixels.split_at_mut(pixels.len() / stride / 2 * stride);
    thread::scope(|scope| {
        let worker = thread::Builder::new()
            .name("zoom-color".into())
            .spawn_scoped(scope, move || {
                convert_bands(right, profile, layout, cancelled)
            })
            .ok()?;
        let result = convert_bands(left, profile, layout, cancelled);
        let other = worker
            .join()
            .unwrap_or_else(|_| Err(MediaError::CacheArtifact("Color worker failed".into())));
        Some(result.and(other))
    })
}

pub(super) fn preview(
    bytes: &[u8],
    decoder: impl ImageDecoder,
    orientation: Orientation,
    read: super::DecodeCheck<'_>,
) -> Result<RgbaImage, MediaError> {
    use super::JpegFitStage;
    let cancelled = &read.cancellation();
    let (width, height) = decoder.dimensions();
    let source = EncodedDimensions((width, height).into());
    let oversized = decoder.total_bytes() > MAX_DECODE_BYTES;
    drop(decoder);
    read.jpeg_stage(JpegFitStage::DecodeStarted);
    let image = if oversized {
        // The portable decoder owns a copy of the input and would allocate
        // the complete raster. Never fall back to it for oversized originals.
        let plan = reduced_preview(source, bytes.len())?;
        libjpeg::decode_cancellable(bytes, plan, cancelled)?
    } else {
        // Preserve 1:1 IDCT for the triangle filter when native samples fit.
        let plan = libjpeg::plan_decode(source, width.max(height));
        match libjpeg::decode_cancellable(bytes, plan, cancelled) {
            Ok(image) => image,
            Err(MediaError::Cancelled) => return Err(MediaError::Cancelled),
            Err(_) if cancelled() => return Err(MediaError::Cancelled),
            // The native wrapper treats even libjpeg warnings as errors. Retain
            // compatibility with images accepted by the portable decoder.
            Err(_) => DynamicImage::from_decoder(super::pixel_decoder(bytes)?)?,
        }
    };
    read.jpeg_stage(JpegFitStage::Decoded);
    present(image, orientation, cancelled, || {
        read.jpeg_stage(JpegFitStage::Resized);
    })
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
    present(image, orientation, cancelled, || {})
}

fn present(
    image: DynamicImage,
    orientation: Orientation,
    cancelled: &impl Fn() -> bool,
    resized: impl FnOnce(),
) -> Result<RgbaImage, MediaError> {
    if cancelled() {
        return Err(MediaError::Cancelled);
    }

    // With no content rectangle the long-edge fit is invariant under EXIF.
    // Resize first so portrait previews never rotate the full camera raster.
    let mut image = fit_preview(image, cancelled)?;
    resized();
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

fn fit_preview(
    image: DynamicImage,
    cancelled: &impl Fn() -> bool,
) -> Result<DynamicImage, MediaError> {
    // One extra CPU at most across foreground and speculative work. Never
    // queue behind another image or start a helper for a small preview.
    if let Some(rgb) = image.as_rgb8()
        && rgb.width().max(rgb.height()) > PREVIEW_EDGE
        && rgb.width().min(rgb.height()) >= 1024
        && thread::available_parallelism().is_ok_and(|n| n.get() >= 4)
        && let Ok(_slot) = HELPER.try_lock()
    {
        return resize_strips(rgb, cancelled).map(DynamicImage::ImageRgb8);
    }
    fit_image(image, None, PREVIEW_EDGE)
}

fn resize_strips(source: &RgbImage, cancelled: &impl Fn() -> bool) -> Result<RgbImage, MediaError> {
    let (w, h) = fit_extent(source.width(), source.height(), PREVIEW_EDGE);
    let input = TypedImageRef::from_buffer(source.width(), source.height(), source)
        .map_err(|_| MediaError::InvalidMediaRequest)?;
    let mut output = RgbImage::new(w, h);
    let mut view =
        TypedImage::from_buffer(w, h, &mut output).map_err(|_| MediaError::InvalidMediaRequest)?;
    // Each worker reuses a filter buffer for one 1024-pixel strip. Both
    // read across the joins, but write disjoint parts of a single output.
    let edge = NonZeroU32::new(PREVIEW_EDGE).unwrap();
    let strips = NonZeroU32::new(4).unwrap();
    let parallel = if w == PREVIEW_EDGE {
        filter_strips(&input, columns::<1024>(&mut view), true, cancelled)?
    } else {
        filter_strips(
            &input,
            view.split_by_height_mut(0, edge, strips),
            false,
            cancelled,
        )?
    };
    if !parallel {
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        resize_rgb_into(&mut Resizer::new(), &input, &mut view, ResizeOptions::new())?;
    }
    Ok(output)
}

// Split each destination row before starting the helper. A worker never
// needs a mutable view of the entire row to reach its own columns.
struct Columns<'a, const W: usize>(Vec<&'a mut [U8x3; W]>);

fn columns<'a, const W: usize>(view: &'a mut TypedImage<'_, U8x3>) -> Option<Vec<Columns<'a, W>>> {
    if view.width() as usize != 4 * W {
        return None;
    }
    let height = view.height() as usize;
    let mut strips: Vec<_> = (0..4)
        .map(|_| Columns(Vec::with_capacity(height)))
        .collect();
    for row in view.iter_rows_mut(0).take(height) {
        for (strip, pixels) in strips.iter_mut().zip(row.as_chunks_mut::<W>().0) {
            strip.0.push(pixels);
        }
    }
    Some(strips)
}

// SAFETY: every row is an array of exactly W pixels. The view height
// equals the number of borrowed rows from a u32-sized destination.
unsafe impl<const W: usize> ImageView for Columns<'_, W> {
    type Pixel = U8x3;

    fn width(&self) -> u32 {
        W as u32
    }
    fn height(&self) -> u32 {
        self.0.len() as u32
    }
    fn iter_rows(&self, start: u32) -> impl Iterator<Item = &[U8x3]> {
        self.0.iter().skip(start as usize).map(|row| row.as_slice())
    }
}

// SAFETY: each array borrows a disjoint chunk of one row. Iterating
// mutably yields each chunk once, always with exactly W pixels.
unsafe impl<const W: usize> ImageViewMut for Columns<'_, W> {
    fn iter_rows_mut(&mut self, start: u32) -> impl Iterator<Item = &mut [U8x3]> {
        self.0
            .iter_mut()
            .skip(start as usize)
            .map(|row| row.as_mut_slice())
    }
}

fn filter_strips<V: ImageViewMut<Pixel = U8x3> + Send>(
    source: &TypedImageRef<'_, U8x3>,
    mut strips: Option<Vec<V>>,
    horizontal: bool,
    cancelled: &impl Fn() -> bool,
) -> Result<bool, MediaError> {
    let Some([first, second, third, fourth]) = strips.as_deref_mut() else {
        return Ok(false);
    };
    // Quarters of the long axis preserve exact sample spacing even for
    // odd source dimensions. Interior strips need taps on both sides.
    // Filtering them first avoids growing scratch storage at the join.
    let (w, h) = (f64::from(source.width()), f64::from(source.height()));
    let filter = |parts: [(f64, &mut V); 2], stop: &dyn Fn() -> bool| {
        let mut resizer = Resizer::new();
        for (i, strip) in parts {
            if stop() {
                return Err(MediaError::Cancelled);
            }
            let options = if horizontal {
                ResizeOptions::new().crop(i * w / 4., 0., w / 4., h)
            } else {
                ResizeOptions::new().crop(0., i * h / 4., w, h / 4.)
            };
            resize_rgb_into(&mut resizer, source, strip, options)?;
        }
        Ok::<_, MediaError>(())
    };
    // The caller's check may be thread-local. Let a helper still in its
    // center strip skip the outer strip once the caller sees cancellation.
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let Ok(worker) = thread::Builder::new()
            .name("preview-resize".into())
            .spawn_scoped(scope, || {
                filter([(1., second), (0., first)], &|| {
                    stop.load(Ordering::Relaxed)
                })
            })
        else {
            return Ok(false);
        };
        let result = filter([(2., third), (3., fourth)], cancelled);
        if result.is_err() {
            stop.store(true, Ordering::Relaxed);
        }
        let helper = worker
            .join()
            .map_err(|_| MediaError::CacheArtifact("JPEG resize worker failed".into()))?;
        result?;
        helper?;
        Ok(true)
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

    #[test]
    #[ignore = "requires the pinned Sony and Canon DCF JPEGs and an idle helper"]
    fn jpeg_fit_selected_dcf_matches_serial_color_and_never_waits_for_the_helper() {
        let cameras =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for name in ["sony_rx0_ii.JPG", "canon_eos_800d.JPG"] {
            let bytes = std::fs::read(cameras.join(name)).unwrap();
            let serial = preview_pixels(&bytes, None).unwrap();
            let caller = thread::current().id();
            let helper = AtomicBool::new(false);
            let cancelled = || {
                if thread::current().id() != caller
                    && thread::current().name() == Some("zoom-color")
                {
                    helper.store(true, Ordering::Relaxed);
                }
                false
            };
            let actual =
                crate::selected_preview_pixels(&bytes, None, || true, cancelled, |_| {}).unwrap();
            assert!(serial == actual, "{name}");
            drop(actual);
            assert_eq!(
                helper.swap(false, Ordering::Relaxed),
                thread::available_parallelism().is_ok_and(|n| n.get() >= 4),
                "{name}"
            );
            for idle in [false, true] {
                // Full already running, or another decode holds the helper.
                let _busy = idle.then(|| HELPER.lock().unwrap());
                let fallback =
                    crate::selected_preview_pixels(&bytes, None, || idle, cancelled, |_| {})
                        .unwrap();
                assert!(serial == fallback, "{name}");
                assert!(!helper.load(Ordering::Relaxed));
            }
        }
    }

    #[test]
    fn full_tile_source_converts_large_dcf_halves_exactly_and_stops_both() {
        for layout in [PixelFormat::RGB_8, PixelFormat::RGBA_8] {
            check_color_halves(layout);
        }
    }

    fn check_color_halves(layout: PixelFormat) {
        use std::sync::atomic::AtomicUsize;
        let profile = crate::formats::jpeg::color::adobe_rgb().unwrap();
        // Split inside a row. Both halves include a short final band.
        let mut actual: Vec<_> = (0..(layout.bytes_per_pixel() * 4097 * 129))
            .map(|i| (i ^ (i >> 9)) as u8)
            .collect();
        let mut expected = actual.clone();
        convert_bands(&mut expected, profile, layout, &|| false).unwrap();
        convert_halves(&mut actual, profile, layout, &|| false)
            .unwrap()
            .unwrap();
        assert!(actual == expected);

        let checks = AtomicUsize::new(0);
        let cancelled = || {
            checks.fetch_add(1, Ordering::Relaxed);
            true
        };
        let result = convert_halves(&mut actual, profile, layout, &cancelled).unwrap();
        assert!(matches!(result, Err(MediaError::Cancelled)));
        assert_eq!(checks.load(Ordering::Relaxed), 2);

        // A cancellation noticed only by the helper still rejects the image.
        let caller = thread::current().id();
        let result = convert_halves(&mut actual, profile, layout, &|| {
            thread::current().id() != caller
        });
        assert!(matches!(result, Some(Err(MediaError::Cancelled))));
    }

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
    fn jpeg_fit_strips_match_full_filter_at_odd_edges_and_across_the_joins() {
        for (width, height) in [
            (4097, 35),
            (31, 4139),
            (6240, 79),
            (105, 7008),
            (8192, 69),
            (9505, 81),
        ] {
            let source = pattern(width, height);
            let actual = resize_strips(&source, &|| false).unwrap();
            let expected = fit_image(DynamicImage::ImageRgb8(source), None, PREVIEW_EDGE).unwrap();
            let expected = expected.as_rgb8().unwrap();
            assert_eq!(actual.dimensions(), expected.dimensions());
            assert!(actual == *expected, "source {width}x{height}");
        }
    }

    #[test]
    fn jpeg_fit_strips_write_only_their_shared_rgb_destination() {
        let source = pattern(65, 49);
        let input = TypedImageRef::from_buffer(65, 49, &source).unwrap();
        let expected = super::super::resize_rgb(&source, 32, 24, ResizeOptions::new()).unwrap();
        let mut bytes = vec![0x91; expected.len() + 6];
        let strips = NonZeroU32::new(4).unwrap();
        for horizontal in [true, false] {
            bytes.fill(0x91);
            let mut view = TypedImage::from_buffer(32, 24, &mut bytes[3..]).unwrap();
            let written = if horizontal {
                filter_strips(&input, columns::<8>(&mut view), true, &|| false)
            } else {
                filter_strips(
                    &input,
                    view.split_by_height_mut(0, NonZeroU32::new(24).unwrap(), strips),
                    false,
                    &|| false,
                )
            };
            assert!(written.unwrap());
            assert_eq!(&bytes[..3], &[0x91; 3]);
            assert_eq!(&bytes[3..3 + expected.len()], expected.as_raw());
            assert_eq!(&bytes[3 + expected.len()..], &[0x91; 3]);
        }
    }

    #[test]
    fn jpeg_fit_strips_skip_the_outer_quarter_after_a_switch() {
        let rgb = RgbImage::from_pixel(65, 49, image::Rgb([32, 64, 128]));
        let input = TypedImageRef::from_buffer(65, 49, &rgb).unwrap();
        let mut output = RgbImage::new(32, 24);
        let mut view = TypedImage::from_buffer(32, 24, &mut output).unwrap();
        // Switch after the caller has finished its center strip. The
        // cancellation callback belongs to this thread, not the helper.
        let started = Cell::new(false);
        let result = filter_strips(&input, columns::<8>(&mut view), true, &|| {
            started.replace(true)
        });
        assert_eq!(output.get_pixel(16, 0).0, [32, 64, 128]);
        assert_eq!(output.get_pixel(24, 0).0, [0; 3]);
        assert!(matches!(result, Err(MediaError::Cancelled)));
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
