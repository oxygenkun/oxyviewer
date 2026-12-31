//! Safe libjpeg coefficient stitching; callers own files and cache publication.
use crate::{MediaError, media_source::PixelDimensions};
use std::{
    ffi::{CStr, c_char, c_void},
    io::Write,
};

pub(crate) struct JpegTile<'a> {
    pub bytes: &'a [u8],
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

pub(crate) enum StitchOutcome {
    Stitched(StitchStats),
    Unsupported(String),
}

#[repr(C)]
struct InputTile {
    data: *const u8,
    length: usize,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}
#[repr(C)]
#[derive(Default, Debug)]
pub(crate) struct StitchStats {
    read_ms: f64,
    copy_ms: f64,
    write_ms: f64,
    coefficient_bytes: u64,
}
unsafe extern "C" {
    fn oxy_libjpeg_encode_cache(
        pixels: *const u8,
        length: usize,
        width: u32,
        height: u32,
        channels: u8,
        quality: u8,
        icc: *const u8,
        icc_length: u32,
        context: *mut c_void,
        cancelled: extern "C" fn(*mut c_void) -> i32,
        write: extern "C" fn(*mut c_void, *const u8, usize) -> i32,
        read_band: Option<extern "C" fn(*mut c_void, u32, *mut u8, usize) -> i32>,
        message: *mut c_char,
        message_size: usize,
    ) -> i32;
    fn oxy_libjpeg_stitch_coefficients(
        tiles: *const InputTile,
        count: usize,
        width: u32,
        height: u32,
        memory_budget: u64,
        context: *mut c_void,
        cancelled: extern "C" fn(*mut c_void) -> i32,
        write: extern "C" fn(*mut c_void, *const u8, usize) -> i32,
        stats: *mut StitchStats,
        message: *mut c_char,
        message_size: usize,
    ) -> i32;
}

type ReadBand<'a> = dyn FnMut(u32, &mut [u8]) -> std::io::Result<bool> + 'a;

struct Context<'a> {
    read_band: Option<&'a mut ReadBand<'a>>,
    output: &'a mut dyn Write,
    cancelled: &'a dyn Fn() -> bool,
    error: Option<std::io::Error>,
}
extern "C" fn read_band(context: *mut c_void, y: u32, dst: *mut u8, len: usize) -> i32 {
    // SAFETY: the encoder lends one initialized band and the exclusive context
    // for this call only. All unwinds stop before returning to libjpeg.
    let ctx = unsafe { &mut *context.cast::<Context<'_>>() };
    let bytes = unsafe { std::slice::from_raw_parts_mut(dst, len) };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ctx.read_band.as_mut().expect("missing JPEG band reader")(y, bytes)
    }))
    .unwrap_or_else(|_| Err(std::io::Error::other("JPEG band reader panicked")));
    match result {
        Ok(bottom_up) => i32::from(bottom_up),
        Err(error) => {
            ctx.error = Some(error);
            -1
        }
    }
}

extern "C" fn cancelled(context: *mut c_void) -> i32 {
    // SAFETY: the synchronous call retains this uniquely borrowed context.
    let context = unsafe { &*(context.cast::<Context<'_>>()) };
    i32::from(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(context.cancelled)).unwrap_or(true),
    )
}
extern "C" fn write(context: *mut c_void, bytes: *const u8, length: usize) -> i32 {
    // SAFETY: C supplies a live output buffer and exclusive context synchronously.
    let context = unsafe { &mut *(context.cast::<Context<'_>>()) };
    let bytes = unsafe { std::slice::from_raw_parts(bytes, length) };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        context.output.write_all(bytes)
    }))
    .unwrap_or_else(|_| Err(std::io::Error::other("JPEG output callback panicked")));
    match result {
        Ok(()) => 0,
        Err(error) => {
            context.error = Some(error);
            1
        }
    }
}

pub(crate) fn encode_cache_rgb(
    image: &image::RgbImage,
    output: &mut dyn Write,
    cancel: &dyn Fn() -> bool,
) -> Result<(), MediaError> {
    encode_cache_rgb_with_profile(image, 95, output, cancel, &[])
}

#[cfg(windows)]
pub(crate) fn encode_cache_rgba(
    image: &image::RgbaImage,
    output: &mut dyn Write,
    cancel: &dyn Fn() -> bool,
) -> Result<(), MediaError> {
    encode_cache_rgba_with_profile(image, output, cancel, &[])
}

#[cfg(any(windows, all(test, target_os = "macos")))]
pub(crate) fn encode_cache_rgba_with_profile(
    image: &image::RgbaImage,
    output: &mut dyn Write,
    cancel: &dyn Fn() -> bool,
    profile: &[u8],
) -> Result<(), MediaError> {
    encode_cache(image, 95, output, cancel, profile)
}

pub(crate) fn encode_cache_rgb_with_profile(
    image: &image::RgbImage,
    quality: u8,
    output: &mut dyn Write,
    cancel: &dyn Fn() -> bool,
    profile: &[u8],
) -> Result<(), MediaError> {
    encode_cache(image, quality, output, cancel, profile)
}

pub(crate) fn encode_heif_preview(
    image: &image::RgbaImage,
    output: &mut dyn Write,
    cancel: &dyn Fn() -> bool,
    profile: &[u8],
) -> Result<(), MediaError> {
    encode_cache(image, 90, output, cancel, profile)
}

fn encode_cache<P: image::Pixel<Subpixel = u8>>(
    image: &image::ImageBuffer<P, Vec<u8>>,
    quality: u8,
    output: &mut dyn Write,
    cancel: &dyn Fn() -> bool,
    profile: &[u8],
) -> Result<(), MediaError> {
    encode(
        Source::Pixels(image.as_raw(), P::CHANNEL_COUNT),
        image.dimensions(),
        quality,
        output,
        cancel,
        profile,
    )
}

enum Source<'a> {
    Pixels(&'a [u8], u8),
    #[cfg(any(windows, all(test, target_os = "macos")))]
    Bands(&'a mut ReadBand<'a>),
}

#[cfg(any(windows, all(test, target_os = "macos")))]
pub(crate) fn encode_bgra_bands(
    size: (u32, u32),
    reader: &mut impl FnMut(u32, &mut [u8]) -> std::io::Result<bool>,
    output: &mut dyn Write,
    cancel: &dyn Fn() -> bool,
    profile: &[u8],
) -> Result<(), MediaError> {
    encode(Source::Bands(reader), size, 95, output, cancel, profile)
}

fn encode<'a>(
    source: Source<'a>,
    (width, height): (u32, u32),
    quality: u8,
    output: &'a mut dyn Write,
    cancel: &'a dyn Fn() -> bool,
    profile: &[u8],
) -> Result<(), MediaError> {
    let (pixels, channels, reader) = match source {
        Source::Pixels(bytes, channels) => (bytes, channels, None),
        #[cfg(any(windows, all(test, target_os = "macos")))]
        Source::Bands(reader) => (&[][..], 4, Some(reader)),
    };
    let length = u32::try_from(profile.len())
        .map_err(|_| MediaError::Color("JPEG ICC profile too large".into()))?;
    let mut context = Context {
        read_band: reader,
        output,
        cancelled: cancel,
        error: None,
    };
    let mut message = [0 as c_char; 256];
    // SAFETY: libjpeg reads the borrowed RGB(A) rows and ICC synchronously. The C adapter
    // checks the length and contains longjmps. All callbacks contain unwinds.
    let status = unsafe {
        oxy_libjpeg_encode_cache(
            pixels.as_ptr(),
            pixels.len(),
            width,
            height,
            channels,
            quality,
            profile.as_ptr(),
            length,
            (&mut context as *mut Context<'_>).cast(),
            cancelled,
            write,
            context.read_band.is_some().then_some(read_band),
            message.as_mut_ptr(),
            message.len(),
        )
    };
    match status {
        0 => Ok(()),
        2 => Err(MediaError::Cancelled),
        _ => Err(context.error.map_or_else(
            || {
                // SAFETY: the adapter writes at most the buffer length including NUL.
                let reason = unsafe { CStr::from_ptr(message.as_ptr()) }.to_string_lossy();
                MediaError::CacheArtifact(format!("JPEG encoding failed ({status}): {reason}"))
            },
            MediaError::from,
        )),
    }
}

pub(crate) fn stitch_coefficients(
    dimensions: PixelDimensions,
    tiles: &[JpegTile<'_>],
    memory_budget: u64,
    output: &mut dyn Write,
    cancel: &dyn Fn() -> bool,
) -> Result<StitchOutcome, MediaError> {
    if cancel() {
        return Err(MediaError::Cancelled);
    }
    let inputs: Vec<_> = tiles
        .iter()
        .map(|tile| InputTile {
            data: tile.bytes.as_ptr(),
            length: tile.bytes.len(),
            x: tile.x,
            y: tile.y,
            width: tile.width,
            height: tile.height,
        })
        .collect();
    let mut context = Context {
        read_band: None,
        output,
        cancelled: cancel,
        error: None,
    };
    let mut stats = StitchStats::default();
    let mut message = [0 as c_char; 256];
    // SAFETY: borrowed tiles and callbacks outlive the synchronous C call.
    // Callbacks contain unwinds, and libjpeg longjmps remain inside C.
    let status = unsafe {
        oxy_libjpeg_stitch_coefficients(
            inputs.as_ptr(),
            inputs.len(),
            dimensions.width,
            dimensions.height,
            memory_budget,
            (&mut context as *mut Context<'_>).cast(),
            cancelled,
            write,
            &mut stats,
            message.as_mut_ptr(),
            message.len(),
        )
    };
    // SAFETY: zero-initialized buffer is NUL-terminated by the C adapter.
    let reason = unsafe { CStr::from_ptr(message.as_ptr()) }.to_string_lossy();
    match status {
        0 => Ok(StitchOutcome::Stitched(stats)),
        1 => Ok(StitchOutcome::Unsupported(reason.into_owned())),
        2 => Err(MediaError::Cancelled),
        _ => Err(context.error.map_or_else(
            || MediaError::CacheArtifact(format!("JPEG stitch failed: {reason}")),
            MediaError::from,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct FailingWriter;
    impl Write for FailingWriter {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("fixture write failure"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn rgba_preview_keeps_full_chroma_and_propagates_errors() {
        let profile = lcms2::Profile::new_srgb().icc().unwrap();
        // One-pixel chroma changes reveal subsampling. An odd stride also
        // catches treating a four-channel input row as three channels.
        let image = image::RgbaImage::from_fn(73, 39, |x, y| {
            if (x + y) % 2 == 0 {
                image::Rgba([205, 84, 36, 255])
            } else {
                image::Rgba([16, 124, 231, 255])
            }
        });
        let mut bytes = Vec::new();
        encode_heif_preview(&image, &mut bytes, &|| false, &profile).unwrap();
        let decoded = image::load_from_memory(&bytes).unwrap().into_rgba8();
        assert_eq!(decoded.dimensions(), image.dimensions());
        let error: u64 = image
            .iter()
            .zip(decoded.iter())
            .map(|(a, b)| u64::from(a.abs_diff(*b)))
            .sum();
        assert!(error < 5 * u64::from(image.width()) * u64::from(image.height()) * 3);
        assert!(matches!(
            encode_heif_preview(&image, &mut FailingWriter, &|| false, &profile),
            Err(MediaError::Io(_))
        ));
    }

    #[test]
    fn pixel_fallback_preserves_color_and_propagates_cancellation_and_io() {
        let image = image::RgbImage::from_pixel(123, 75, image::Rgb([29, 85, 194]));
        let mut bytes = Vec::new();
        encode_cache_rgb(&image, &mut bytes, &|| false).unwrap();
        let actual = image::load_from_memory(&bytes).unwrap().into_rgb8();
        assert_eq!(actual.dimensions(), image.dimensions());
        assert!(
            image
                .iter()
                .zip(actual.iter())
                .all(|(a, b)| a.abs_diff(*b) <= 2)
        );
        assert!(matches!(
            encode_cache_rgb(&image, &mut FailingWriter, &|| false),
            Err(MediaError::Io(_))
        ));
        let polls = Cell::new(0);
        assert!(matches!(
            encode_cache_rgb(&image, &mut Vec::new(), &|| {
                polls.set(polls.get() + 1);
                polls.get() > 2
            }),
            Err(MediaError::Cancelled)
        ));
        assert!(encode_cache_rgb(&image::RgbImage::new(0, 1), &mut Vec::new(), &|| false).is_err());
    }

    #[test]
    fn cancellation_budget_corruption_and_io_preserve_the_safe_boundary() {
        let pixels = image::RgbImage::from_fn(256, 256, |x, y| {
            image::Rgb([
                (x * 13 % 256) as u8,
                (y * 17 % 256) as u8,
                ((x + y) * 7 % 256) as u8,
            ])
        });
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 90)
            .encode_image(&image::DynamicImage::ImageRgb8(pixels))
            .unwrap();
        let dimensions = PixelDimensions {
            width: 256,
            height: 256,
        };
        let tile = |bytes| JpegTile {
            bytes,
            x: 0,
            y: 0,
            width: 256,
            height: 256,
        };
        let polls = Cell::new(0);
        let mut output = Vec::new();
        assert!(matches!(
            stitch_coefficients(
                dimensions,
                &[tile(&bytes)],
                256 * 1024 * 1024,
                &mut output,
                &|| {
                    polls.set(polls.get() + 1);
                    false
                }
            )
            .unwrap(),
            StitchOutcome::Stitched(_)
        ));
        let complete_polls = polls.get();
        for point in [1, 10, complete_polls / 2, complete_polls - 1] {
            polls.set(0);
            assert!(matches!(
                stitch_coefficients(
                    dimensions,
                    &[tile(&bytes)],
                    256 * 1024 * 1024,
                    &mut Vec::new(),
                    &|| {
                        polls.set(polls.get() + 1);
                        polls.get() >= point
                    }
                ),
                Err(MediaError::Cancelled)
            ));
        }
        assert!(matches!(
            stitch_coefficients(
                dimensions,
                &[tile(&bytes)],
                256 * 1024 * 1024,
                &mut FailingWriter,
                &|| false
            ),
            Err(MediaError::Io(_))
        ));
        assert!(matches!(
            stitch_coefficients(dimensions, &[tile(&bytes)], 1, &mut Vec::new(), &|| false)
                .unwrap(),
            StitchOutcome::Unsupported(_)
        ));
        assert!(matches!(
            stitch_coefficients(
                dimensions,
                &[tile(&bytes[..bytes.len() / 2])],
                256 * 1024 * 1024,
                &mut Vec::new(),
                &|| false
            ),
            Err(MediaError::CacheArtifact(_))
        ));
    }
}
