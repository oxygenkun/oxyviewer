//! Presentation of an already admitted, encoded preview for native windows.
use crate::{MediaError, types::PreviewGeometry};
use fast_image_resize::{
    ImageViewMut, ResizeAlg, ResizeOptions, Resizer,
    images::{TypedImage, TypedImageRef},
    pixels::U8x3,
};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage, imageops::FilterType};
use lcms2::{Flags, Intent, PixelFormat, Profile, Transform};
use std::io::Cursor;

mod jpeg;
mod packed;
mod region;
pub use packed::PackedPreview;
pub use region::LargeJpeg;

const PREVIEW_EDGE: u32 = 4096;
const MAX_DECODE_BYTES: u64 = 256 * 1024 * 1024;

/// Transient, orientation-applied Loupe base. Never satisfies a 4096 Preview
/// request and never causes a second primary-image decode.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn embedded_heif_base(
    path: &std::path::Path,
    cancelled: impl Fn() -> bool,
) -> Result<Option<(RgbaImage, crate::ImageDimensions)>, MediaError> {
    use crate::backends::libheif;
    use crate::candidates::trace;
    use crate::decode_control::{DecodePriority, acquire_decode};
    use crate::types::RenderLevel;
    if cancelled() {
        return Ok(None);
    }
    let _permit = acquire_decode(RenderLevel::Preview, DecodePriority::Foreground, &cancelled)?;
    let items = libheif::embedded::items(path, None)?;
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    #[cfg(target_os = "windows")]
    for item in items {
        match crate::backends::ffmpeg_heif::decode_embedded(path, item, &cancelled) {
            Ok(image) if !cancelled() => return Ok(Some((image, item.primary))),
            Ok(_) | Err(MediaError::Cancelled) => return Err(MediaError::Cancelled),
            Err(_) => trace(format_args!(
                "heif item={} fallback=embedded-decode-or-extent",
                item.id
            )),
        }
    }
    #[cfg(target_os = "macos")]
    {
        // ImageIO exposes no item selector. Require a single matching item
        // and verify the oriented raster before publishing its pixels.
        let [item] = items.as_slice() else {
            trace(format_args!("heif fallback=no-unique-imageio-item"));
            return Ok(None);
        };
        let image = crate::backends::apple_image_io::embedded_thumbnail(
            path,
            crate::candidates::LOUPE_EDGE,
        )?;
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        if image.dimensions() == (item.upright.width, item.upright.height) {
            trace(format_args!(
                "heif rule=associated backend=imageio item={} upright={}x{}",
                item.id, item.upright.width, item.upright.height
            ));
            return Ok(Some((image, item.primary)));
        }
        trace(format_args!(
            "heif item={} fallback=imageio-extent",
            item.id
        ));
    }
    Ok(None)
}

#[cfg(all(test, target_os = "windows"))]
#[test]
fn sony_base_decodes_only_the_upright_medium_item() {
    let Some(path) = crate::sony_hif_fixture() else {
        return;
    };
    if crate::backends::ffmpeg_heif::capability().is_err() {
        return;
    }
    let (pixels, size) = embedded_heif_base(&path, || false).unwrap().unwrap();
    assert_eq!(pixels.dimensions(), (1080, 1616));
    assert_eq!(size, (4672, 7008).into());
    assert!(embedded_heif_base(&path, || true).unwrap().is_none());
}

#[cfg(all(test, target_os = "windows"))]
#[test]
fn generic_heif_uses_the_associated_item_without_assuming_camera_padding() {
    use crate::backends::{ffmpeg_heif, libheif};
    let Some(source) = crate::sony_hif_fixture() else {
        return;
    };
    if ffmpeg_heif::capability().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("generic.heif");
    let mut bytes = std::fs::read(source).unwrap();
    assert_eq!(&bytes[36..40], b"SHIF");
    bytes[36..40].copy_from_slice(b"zzzz");
    std::fs::write(&path, &bytes).unwrap();
    let items = libheif::embedded::items(&path, None).unwrap();
    assert_eq!(items.len(), 1);
    assert!(items[0].padding.is_none());
    assert!(matches!(
        ffmpeg_heif::decode_embedded(&path, items[0], &|| true),
        Err(MediaError::Cancelled)
    ));
    // Without evidence for a camera-specific crop the decoder must not
    // squeeze or truncate a larger-than-declared frame.
    assert!(embedded_heif_base(&path, || false).unwrap().is_none());

    // Simulate an ordinary HEIF whose medium ispe covers the whole coded
    // frame. Match the primary grid and ispe to its aspect, retaining irot.
    assert_eq!(&bytes[929..937], b"\0\0\x1b\x60\0\0\x12\x40");
    assert_eq!(&bytes[1293..1301], b"\0\0\x06\x50\0\0\x04\x38");
    assert_eq!(&bytes[1774..1778], b"\x1b\x60\x12\x40");
    bytes[933..937].copy_from_slice(&4584_u32.to_be_bytes());
    bytes[1293..1297].copy_from_slice(&1664_u32.to_be_bytes());
    bytes[1297..1301].copy_from_slice(&1088_u32.to_be_bytes());
    bytes[1776..1778].copy_from_slice(&4584_u16.to_be_bytes());
    let aligned = dir.path().join("aligned.heif");
    std::fs::write(&aligned, bytes).unwrap();
    let (pixels, size) = embedded_heif_base(&aligned, || false).unwrap().unwrap();
    assert_eq!(pixels.dimensions(), (1088, 1664));
    assert_eq!(size, (4584, 7008).into());
}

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
    pixels(
        bytes,
        geometry,
        PREVIEW_EDGE,
        DecodeCheck::Single(&cancelled),
    )?
    .into_rgba(cancelled)
}

/// Milestones of an uncropped RGB JPEG preview. A transpose can write
/// directly into RGBA, so orientation and channel expansion share a step.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JpegFitStage {
    DecodeStarted,
    Decoded,
    Resized,
    Oriented,
    ColorReady,
}

/// Decode the current photo's preview. Only this foreground Fit may
/// borrow a second color worker. Report stages for regular RGB JPEGs.
pub fn selected_preview_pixels(
    bytes: &[u8],
    geometry: Option<PreviewGeometry>,
    waiting_for_fit: impl Fn() -> bool,
    cancelled: impl Fn() -> bool + Sync,
    observe: impl Fn(JpegFitStage),
) -> Result<RgbaImage, MediaError> {
    pixels(
        bytes,
        geometry,
        PREVIEW_EDGE,
        DecodeCheck::Fit {
            waiting_for_fit: &waiting_for_fit,
            cancelled: &cancelled,
            observe: &observe,
        },
    )?
    .into_rgba(cancelled)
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
    pixels(bytes, geometry, 16_384, DecodeCheck::Single(&cancelled))?.into_rgba(cancelled)
}

/// Decode a leased Full result. Only an explicitly converted, reencoded
/// sRGB JPEG can bypass the portable orientation and ICC pipeline.
pub fn full_artifact_pixels(
    bytes: &[u8],
    result: &crate::types::PreviewResult,
    cancelled: impl Fn() -> bool,
) -> Result<RgbaImage, MediaError> {
    full_artifact_source(bytes, result, &cancelled)?.into_rgba(cancelled)
}

/// Keep opaque native samples packed until each tile is needed.
pub fn full_artifact_source(
    bytes: &[u8],
    result: &crate::types::PreviewResult,
    cancelled: impl Fn() -> bool,
) -> Result<NativePixels, MediaError> {
    artifact_source(bytes, result, DecodeCheck::Single(&cancelled))
}

/// Recheck zoom ownership at color conversion, after native decode.
/// Both halves check the selection and shutdown independently.
pub fn zoom_artifact_source(
    bytes: &[u8],
    result: &crate::types::PreviewResult,
    zooming: impl Fn() -> bool,
    cancelled: impl Fn() -> bool + Sync,
) -> Result<NativePixels, MediaError> {
    artifact_source(
        bytes,
        result,
        DecodeCheck::Zoom {
            requested: &zooming,
            cancelled: &cancelled,
        },
    )
}

#[derive(Clone, Copy)]
enum DecodeCheck<'a> {
    Single(&'a dyn Fn() -> bool),
    Fit {
        waiting_for_fit: &'a dyn Fn() -> bool,
        cancelled: &'a (dyn Fn() -> bool + Sync),
        observe: &'a dyn Fn(JpegFitStage),
    },
    Zoom {
        requested: &'a dyn Fn() -> bool,
        cancelled: &'a (dyn Fn() -> bool + Sync),
    },
}

impl<'a> DecodeCheck<'a> {
    fn cancellation(self) -> &'a dyn Fn() -> bool {
        match self {
            Self::Single(check) => check,
            Self::Fit { cancelled, .. } => cancelled,
            Self::Zoom { cancelled, .. } => cancelled,
        }
    }

    fn jpeg_stage(self, stage: JpegFitStage) {
        if let Self::Fit { observe, .. } = self {
            observe(stage);
        }
    }
}

fn artifact_source(
    bytes: &[u8],
    result: &crate::types::PreviewResult,
    read: DecodeCheck<'_>,
) -> Result<NativePixels, MediaError> {
    let cancelled = read.cancellation();
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    #[cfg(target_os = "macos")]
    if let Some(facts) = &result.image_facts
        && native_jpeg(facts)
        && bytes.starts_with(&[0xff, 0xd8])
        && bytes.ends_with(&[0xff, 0xd9])
        && let Some(image) = crate::backends::apple_image_io::cached_jpeg(
            bytes,
            facts.encoded_dimensions.0.width,
            facts.encoded_dimensions.0.height,
            cancelled,
        )?
    {
        return fit(DynamicImage::ImageRgba8(image), result.geometry, 16_384)
            .map(NativePixels::Rgba);
    }
    pixels(bytes, result.geometry, 16_384, read)
}

#[cfg(target_os = "macos")]
fn native_jpeg(facts: &crate::types::ArtifactFacts) -> bool {
    use crate::types::{ByteIntegrity, ImageOperation};
    facts.byte_integrity == ByteIntegrity::Reencoded
        && facts.exif_orientation == 1
        && facts
            .processing
            .iter()
            .any(|op| matches!(op, ImageOperation::ColorConvert { target } if target == "sRGB"))
        && matches!(facts.processing.last(), Some(ImageOperation::Encode { format }) if format == "jpeg")
}

fn pixel_decoder(bytes: &[u8]) -> Result<impl ImageDecoder, MediaError> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    reader.limits(limits);
    Ok(reader.into_decoder()?)
}

fn pixels(
    bytes: &[u8],
    geometry: Option<PreviewGeometry>,
    edge: u32,
    read: DecodeCheck<'_>,
) -> Result<NativePixels, MediaError> {
    let cancelled = read.cancellation();
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    // The portable JPEG decoder copies its entire input. A fitted RGB
    // preview only needs it for metadata unless native decoding fails.
    let uncropped_jpeg = geometry.is_none() && bytes.starts_with(&[0xff, 0xd8, 0xff]);
    let header = if uncropped_jpeg
        && edge == PREVIEW_EDGE
        && bytes.len() > crate::formats::jpeg::HEADER_BUFFER
    {
        match crate::formats::jpeg::probe(&mut Cursor::new(bytes), bytes.len() as u64, cancelled) {
            Ok(header) => Some(header),
            Err(MediaError::Cancelled) => return Err(MediaError::Cancelled),
            Err(_) => None,
        }
    } else {
        None
    };
    let input = header
        .as_ref()
        .and_then(|h| h.metadata_prefix(bytes))
        .unwrap_or(bytes);
    let mut decoder = pixel_decoder(input)?;
    let jpeg_preview =
        edge == PREVIEW_EDGE && uncropped_jpeg && decoder.color_type() == image::ColorType::Rgb8;
    if !jpeg_preview && decoder.total_bytes() > MAX_DECODE_BYTES {
        return Err(MediaError::InvalidMediaRequest);
    }
    let orientation = decoder.orientation()?;
    let profile = match header {
        Some(header) => crate::formats::jpeg::color::profile(&header, decoder.icc_profile()?)?,
        None => crate::formats::jpeg::color::resolve(bytes, decoder.icc_profile()?)?,
    };
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    let mut pixels = if jpeg_preview {
        let image = jpeg::preview(bytes, decoder, orientation, read)?;
        read.jpeg_stage(JpegFitStage::Oriented);
        image
    } else {
        if input.len() != bytes.len() {
            decoder = pixel_decoder(bytes)?;
        }
        let mut image = DynamicImage::from_decoder(decoder)?;
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        let longest_edge = image.width().max(image.height());
        // A single-strip TIFF Full can arrive as an upright RGB PNG.
        // Expand its opaque samples directly into each BGRA tile. Tagged
        // PNGs still use the ordinary RGBA color conversion below.
        let packed_png = geometry.is_none()
            && longest_edge > PREVIEW_EDGE
            && profile.is_none()
            && bytes.starts_with(b"\x89PNG\r\n\x1a\n");
        if (uncropped_jpeg || packed_png)
            && orientation == image::metadata::Orientation::NoTransforms
            && longest_edge <= edge
            && profile
                .as_deref()
                .is_none_or(|bytes| longest_edge > PREVIEW_EDGE && is_generated_adobe_rgb(bytes))
            && let DynamicImage::ImageRgb8(mut rgb) = image
        {
            check_pixel_count(rgb.width(), rgb.height())?;
            if let Some(bytes) = profile {
                jpeg::convert_dcf(rgb.as_mut(), &bytes, read)?;
            }
            return Ok(NativePixels::Rgb(rgb));
        }
        // Full retains the portable decoder's native samples. With no crop
        // or resize, transpose directly into the final opaque RGBA buffer.
        if uncropped_jpeg
            && matches!(orientation.to_exif(), 5..=8)
            && longest_edge <= edge
            && let DynamicImage::ImageRgb8(rgb) = image
        {
            check_pixel_count(rgb.width(), rgb.height())?;
            // Only defer a transpose larger than the maximum fitted frame.
            // Changing the small-frame handoff left less time for the next
            // filmstrip thumbnail on consecutive zooms.
            if profile.is_none() && rgb.width() * rgb.height() > PREVIEW_EDGE * PREVIEW_EDGE {
                return Ok(NativePixels::Transposed(rgb, orientation));
            }
            jpeg::transpose_rgba(&rgb, orientation, &cancelled)?
        } else {
            // Content rectangles are in upright coordinates.
            image.apply_orientation(orientation);
            if cancelled() {
                return Err(MediaError::Cancelled);
            }
            fit(image, geometry, edge)?
        }
    };
    // A zoom waiting for JPEG Fit can use the same idle helper as a
    // TIFF upgrade. Keep the RGBA allocation and profile transform.
    let mut color = profile.as_deref();
    if let Some(icc) = color
        && ((jpeg_preview
            && matches!(read, DecodeCheck::Fit { .. })
            && is_generated_adobe_rgb(icc))
            || (matches!(read, DecodeCheck::Zoom { .. })
                && geometry.is_none()
                && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
                && !is_generated_srgb(icc)))
    {
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        if let Some(result) = jpeg::parallel_color(pixels.as_mut(), icc, PixelFormat::RGBA_8, read)
        {
            result?;
            color = None;
        }
    }
    let finished = finish_pixels(pixels, color, &cancelled)?;
    if jpeg_preview {
        read.jpeg_stage(JpegFitStage::ColorReady);
    }
    Ok(NativePixels::Rgba(finished))
}

fn finish_pixels(
    mut pixels: RgbaImage,
    profile: Option<&[u8]>,
    cancelled: &impl Fn() -> bool,
) -> Result<RgbaImage, MediaError> {
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    if let Some(bytes) = profile {
        apply_profile(&mut pixels, bytes)?;
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
    }
    Ok(pixels)
}

fn is_generated_adobe_rgb(bytes: &[u8]) -> bool {
    crate::formats::jpeg::color::adobe_rgb().ok() == Some(bytes)
}

// Identify the complete Nikon Adobe RGB 4.0.0.3000 profile, regardless
// of the container or camera. The vendor signature alone is insufficient.
fn is_nikon_adobe_rgb(bytes: &[u8]) -> bool {
    use sha2::{Digest, Sha256};
    bytes.len() == 492
        && &bytes[4..8] == b"NKON"
        && hex::encode(Sha256::digest(bytes))
            == "bafcac914b3117df458dcb1e9d86cd36454b78172707509b3ebe5cee8c9f4556"
}

fn apply_profile(pixels: &mut RgbaImage, bytes: &[u8]) -> Result<(), MediaError> {
    if is_generated_srgb(bytes) {
        return Ok(());
    }
    // Compiling the tables can cost more than converting a thumbnail.
    // Keep the two fixed profiles separate. Never cache arbitrary camera
    // profiles or share Little CMS state across workers.
    thread_local! {
        static DCF: std::cell::OnceCell<Transform<u8, u8>> = const { std::cell::OnceCell::new() };
        static NIKON: std::cell::OnceCell<Transform<u8, u8>> = const { std::cell::OnceCell::new() };
    }
    let cache = if is_generated_adobe_rgb(bytes) {
        &DCF
    } else if is_nikon_adobe_rgb(bytes) {
        &NIKON
    } else {
        srgb_transform(bytes, PixelFormat::RGBA_8)?.transform_in_place(pixels.as_mut());
        return Ok(());
    };
    cache.with(|slot| {
        if let Some(transform) = slot.get() {
            transform.transform_in_place(pixels.as_mut());
        } else {
            let transform = srgb_transform(bytes, PixelFormat::RGBA_8)?;
            transform.transform_in_place(pixels.as_mut());
            let _ = slot.set(transform);
        }
        Ok(())
    })
}

pub(crate) fn srgb_transform(
    bytes: &[u8],
    layout: PixelFormat,
) -> Result<Transform<u8, u8>, MediaError> {
    let profile = Profile::new_icc(bytes).map_err(|e| MediaError::Color(e.to_string()))?;
    if profile.color_space() != lcms2::ColorSpaceSignature::RgbData {
        return Err(MediaError::Color("expected an RGB preview profile".into()));
    }
    Transform::new_flags(
        &profile,
        layout,
        &Profile::new_srgb(),
        layout,
        Intent::RelativeColorimetric,
        Flags::COPY_ALPHA,
    )
    .map_err(|e| MediaError::Color(e.to_string()))
}

/// The cache encoder embeds Little CMS's own sRGB profile. Its RGBA8
/// conversion back to sRGB is an identity, but still visits every pixel.
/// Compare every byte except the ICC header creation time (bytes 24–35).
/// Names, EXIF colour tags and matching primaries alone are insufficient.
fn is_generated_srgb(bytes: &[u8]) -> bool {
    static PROFILE: std::sync::OnceLock<Option<Vec<u8>>> = std::sync::OnceLock::new();
    let Some(reference) = PROFILE.get_or_init(|| Profile::new_srgb().icc().ok()) else {
        return false;
    };
    bytes.len() >= 128
        && bytes.len() == reference.len()
        && bytes[..24] == reference[..24]
        && bytes[36..] == reference[36..]
}

fn fit(
    image: DynamicImage,
    geometry: Option<PreviewGeometry>,
    limit: u32,
) -> Result<RgbaImage, MediaError> {
    Ok(fit_image(image, geometry, limit)?.into_rgba8())
}

fn fit_image(
    mut image: DynamicImage,
    geometry: Option<PreviewGeometry>,
    limit: u32,
) -> Result<DynamicImage, MediaError> {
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
    let (w, h) = fit_extent(width, height, edge);
    check_pixel_count(w, h)?;
    if (w, h) != (image.width(), image.height()) {
        image = match image {
            DynamicImage::ImageRgb8(rgb) => {
                DynamicImage::ImageRgb8(resize_rgb(&rgb, w, h, ResizeOptions::new())?)
            }
            other => other.resize_exact(w, h, FilterType::Triangle),
        };
    }
    Ok(image)
}

fn check_pixel_count(w: u32, h: u32) -> Result<(), MediaError> {
    if u64::from(w) * u64::from(h) > 64 * 1024 * 1024 {
        return Err(MediaError::InvalidMediaRequest);
    }
    Ok(())
}

pub(crate) fn fit_extent(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let scale = f64::from(edge) / f64::from(width.max(height));
    let scaled = |side| (f64::from(side) * scale).round().max(1.) as u32;
    (scaled(width), scaled(height))
}

fn resize_rgb(
    rgb: &image::RgbImage,
    width: u32,
    height: u32,
    options: ResizeOptions,
) -> Result<image::RgbImage, MediaError> {
    resize_rgb_bytes(
        rgb.as_raw(),
        rgb.dimensions().into(),
        (width, height),
        options,
    )
}

pub(crate) fn resize_rgb_bytes(
    bytes: &[u8],
    size: crate::types::PixelDimensions,
    (width, height): (u32, u32),
    options: ResizeOptions,
) -> Result<image::RgbImage, MediaError> {
    let input = TypedImageRef::from_buffer(size.width, size.height, bytes)
        .map_err(|_| MediaError::InvalidMediaRequest)?;
    let mut output = image::RgbImage::new(width, height);
    let mut view = TypedImage::from_buffer(width, height, &mut output)
        .map_err(|_| MediaError::InvalidMediaRequest)?;
    resize_rgb_into(&mut Resizer::new(), &input, &mut view, options)?;
    Ok(output)
}

fn resize_rgb_into(
    resizer: &mut Resizer,
    input: &TypedImageRef<'_, U8x3>,
    output: &mut impl ImageViewMut<Pixel = U8x3>,
    options: ResizeOptions,
) -> Result<(), MediaError> {
    let algorithm = ResizeAlg::Convolution(fast_image_resize::FilterType::Bilinear);
    resizer
        .resize_typed(input, output, &options.resize_alg(algorithm))
        .map_err(|e| MediaError::CacheArtifact(e.to_string()))
}

/// Native window upload order. Keep channel conversion in the optimized
/// media crate even when the desktop shell is built in debug mode.
pub fn into_bgra_frame(mut pixels: RgbaImage) -> image::Frame {
    for pixel in pixels.as_mut().as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    image::Frame::new(pixels)
}

/// Color-resolved native pixels for sequential tile uploads.
pub enum NativePixels {
    Rgb(image::RgbImage),
    Transposed(image::RgbImage, image::metadata::Orientation),
    Rgba(RgbaImage),
}

impl NativePixels {
    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Rgb(rgb) => rgb.dimensions(),
            Self::Transposed(rgb, _) => (rgb.height(), rgb.width()),
            Self::Rgba(rgba) => rgba.dimensions(),
        }
    }

    /// Materialize the upright frame when the caller needs all pixels at once.
    pub fn into_rgba(self, cancelled: impl Fn() -> bool) -> Result<RgbaImage, MediaError> {
        match self {
            Self::Rgb(rgb) => {
                if cancelled() {
                    return Err(MediaError::Cancelled);
                }
                finish_pixels(DynamicImage::ImageRgb8(rgb).into_rgba8(), None, &cancelled)
            }
            Self::Transposed(rgb, orientation) => {
                let rgba = jpeg::transpose_rgba(&rgb, orientation, &cancelled)?;
                finish_pixels(rgba, None, &cancelled)
            }
            Self::Rgba(rgba) => Ok(rgba),
        }
    }

    pub fn bgra_frame(
        &self,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> Result<image::Frame, MediaError> {
        match self {
            Self::Rgb(rgb) => {
                copy_tile::<_, 3>(rgb, x, y, width, height, |[r, g, b]| [b, g, r, 255])
            }
            Self::Transposed(rgb, orientation) => {
                let rect = image::math::Rect {
                    x,
                    y,
                    width,
                    height,
                };
                jpeg::transpose(rgb, *orientation, rect, &|| false, |[r, g, b]| {
                    [b, g, r, 255]
                })
                .map(image::Frame::new)
            }
            Self::Rgba(rgba) => copy_bgra_frame(rgba, x, y, width, height),
        }
    }
}

/// Copy only the visible rows into native window channel order. Keep the
/// admitted source untouched for subsequent tiles and preserve alpha exactly.
pub fn copy_bgra_frame(
    pixels: &RgbaImage,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<image::Frame, MediaError> {
    copy_tile::<_, 4>(pixels, x, y, width, height, |[r, g, b, a]| [b, g, r, a])
}

fn copy_tile<P: image::Pixel<Subpixel = u8>, const N: usize>(
    pixels: &image::ImageBuffer<P, Vec<u8>>,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    convert: impl Fn([u8; N]) -> [u8; 4],
) -> Result<image::Frame, MediaError> {
    debug_assert_eq!(N, usize::from(P::CHANNEL_COUNT));
    if width == 0
        || height == 0
        || x.checked_add(width)
            .is_none_or(|right| right > pixels.width())
        || y.checked_add(height)
            .is_none_or(|bottom| bottom > pixels.height())
    {
        return Err(MediaError::InvalidMediaRequest);
    }
    let stride = pixels.width() as usize;
    let start = y as usize * stride + x as usize;
    let mut output = Vec::with_capacity(width as usize * height as usize);
    let source = pixels.as_raw().as_chunks::<N>().0;
    for row in source[start..].chunks(stride).take(height as usize) {
        output.extend(row[..width as usize].iter().copied().map(&convert));
    }
    let tile = RgbaImage::from_raw(width, height, output.into_flattened())
        .ok_or(MediaError::InvalidMediaRequest)?;
    Ok(image::Frame::new(tile))
}

fn copy_rows(
    bytes: &[u8],
    stride: usize,
    width: u32,
    height: u32,
) -> Result<RgbaImage, MediaError> {
    let row = width as usize * 4;
    let length = row * height as usize;
    let raw = if stride == row {
        bytes[..length].to_vec()
    } else {
        let mut raw = Vec::with_capacity(length);
        for line in bytes.chunks(stride).take(height as usize) {
            raw.extend_from_slice(&line[..row]);
        }
        raw
    };
    RgbaImage::from_raw(width, height, raw).ok_or(MediaError::InvalidMediaRequest)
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
            copy_rows(&bytes, stride, tile.width, tile.height)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{PreviewContentRect, PreviewDisplaySize};

    #[test]
    fn medium_base_requires_matching_display_geometry() {
        let policy = crate::candidates::CandidatePolicy::loupe((4672, 7008).into());
        assert!(policy.accepts((1080, 1616).into()));
        for wrong in [(1616, 1080), (107, 160), (1080, 1440), (0, 0), (2000, 3000)] {
            assert!(!policy.accepts(wrong.into()));
        }
        // A 16:9 capture has a larger associated preview than the 3:2 sample.
        let wide = crate::candidates::CandidatePolicy::loupe((5344, 9504).into());
        assert!(wide.accepts((1080, 1920).into()));
        assert!(!wide.accepts((1080, 1616).into()));
    }

    #[test]
    fn full_tile_source_expands_upright_untagged_rgb_at_upload() {
        use image::ImageEncoder;
        let source = image::RgbImage::from_fn(1027, 5, |x, y| {
            image::Rgb([x as u8, (y * 41) as u8, (x * y) as u8])
        });
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
        encoder.encode_image(&source).unwrap();
        let expected = image::load_from_memory(&bytes).unwrap().into_rgba8();
        let native = pixels(&bytes, None, 16_384, DecodeCheck::Single(&|| false)).unwrap();
        assert!(matches!(native, NativePixels::Rgb(_)));
        assert_eq!(native.dimensions(), expected.dimensions());
        for (x, y, w, h) in [
            (0, 0, 1024, 5),
            (1024, 0, 3, 5),
            (1026, 4, 1, 1),
            (17, 1, 7, 3),
        ] {
            let tile = native.bgra_frame(x, y, w, h).unwrap();
            let reference = copy_bgra_frame(&expected, x, y, w, h).unwrap();
            assert_eq!(tile.buffer(), reference.buffer());
        }
        assert!(native.bgra_frame(0, 0, 0, 5).is_err());
        assert!(native.bgra_frame(u32::MAX, 0, 1, 1).is_err());
        assert!(native.bgra_frame(1024, 0, 4, 1).is_err());
        assert!(matches!(
            native.into_rgba(|| true),
            Err(MediaError::Cancelled)
        ));

        bytes.clear();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
        encoder
            .set_icc_profile(Profile::new_srgb().icc().unwrap())
            .unwrap();
        encoder.encode_image(&source).unwrap();
        assert!(matches!(
            pixels(&bytes, None, 16_384, DecodeCheck::Single(&|| false)),
            Ok(NativePixels::Rgba(_))
        ));
    }

    #[test]
    fn full_tile_source_converts_large_dcf_in_place_across_bands() {
        use image::ImageEncoder;
        // Odd width cuts through both the conversion band and the final tile.
        let w = PREVIEW_EDGE + 1;
        let source = image::RgbImage::from_fn(w, 65, |x, y| {
            image::Rgb([x as u8, (y * 11) as u8, (x ^ y) as u8])
        });
        let dcf = crate::formats::jpeg::color::adobe_rgb().unwrap();
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut bytes);
        encoder.set_icc_profile(dcf.to_vec()).unwrap();
        encoder.encode_image(&source).unwrap();

        let mut expected = image::load_from_memory(&bytes).unwrap().into_rgba8();
        apply_profile(&mut expected, dcf).unwrap();
        let native = pixels(&bytes, None, 16_384, DecodeCheck::Single(&|| false)).unwrap();
        assert!(matches!(native, NativePixels::Rgb(_)));
        let edge = native.bgra_frame(w - 1, 0, 1, 65).unwrap();
        assert_eq!(
            edge.buffer(),
            copy_bgra_frame(&expected, w - 1, 0, 1, 65)
                .unwrap()
                .buffer()
        );
        assert!(native.into_rgba(|| false).unwrap() == expected);
    }

    #[test]
    fn full_tile_source_transposes_partial_strips_and_checks_display_bounds() {
        let rgb = image::RgbImage::from_fn(47, 69, |x, y| {
            image::Rgb([(x * 73) as u8, (y * 17) as u8, (x * y) as u8])
        });
        for code in 5..=8 {
            let orientation = image::metadata::Orientation::from_exif(code).unwrap();
            let mut reference = DynamicImage::ImageRgb8(rgb.clone());
            reference.apply_orientation(orientation);
            let expected = reference.into_rgba8();
            let native = NativePixels::Transposed(rgb.clone(), orientation);
            assert_eq!(native.dimensions(), (69, 47));
            for (x, y, w, h) in [
                (0, 0, 69, 47),
                (3, 8, 51, 17),
                (37, 28, 32, 19),
                (68, 46, 1, 1),
            ] {
                let tile = native.bgra_frame(x, y, w, h).unwrap();
                let reference = copy_bgra_frame(&expected, x, y, w, h).unwrap();
                assert_eq!(tile.buffer(), reference.buffer(), "EXIF {code}");
            }
            assert!(native.bgra_frame(68, 46, 2, 1).is_err());
            assert!(native.bgra_frame(68, 46, 1, 2).is_err());
            assert!(native.bgra_frame(0, 0, 0, 1).is_err());
            assert!(native.bgra_frame(u32::MAX, 0, 1, 1).is_err());
            assert!(matches!(
                native.into_rgba(|| true),
                Err(MediaError::Cancelled)
            ));
        }
    }

    #[test]
    fn full_tile_source_keeps_only_large_uncropped_untagged_rgb_png_packed() {
        use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
        let w = PREVIEW_EDGE + 1;
        let rgb = image::RgbImage::from_fn(w, 5, |x, y| {
            image::Rgb([x as u8, (y * 41) as u8, (x ^ y) as u8])
        });
        let encode = |width, profile: Option<Vec<u8>>| {
            let mut bytes = Vec::new();
            let mut encoder = PngEncoder::new(&mut bytes);
            if let Some(profile) = profile {
                encoder.set_icc_profile(profile).unwrap();
            }
            let crop = image::imageops::crop_imm(&rgb, 0, 0, width, 5).to_image();
            encoder
                .write_image(&crop, width, 5, ExtendedColorType::Rgb8)
                .unwrap();
            bytes
        };
        let bytes = encode(w, None);
        assert_rgb_tiles(&bytes);
        let read = DecodeCheck::Single(&|| false);
        let crop = PreviewGeometry {
            display_size: PreviewDisplaySize {
                width: 3,
                height: 5,
            },
            content_rect: PreviewContentRect {
                x: 7,
                y: 0,
                width: 3,
                height: 5,
            },
        };
        let small = encode(PREVIEW_EDGE, None);
        let tagged = encode(w, Some(Profile::new_srgb().icc().unwrap()));
        for (input, geometry, edge) in [
            (&bytes, Some(crop), 16_384),
            (&bytes, None, PREVIEW_EDGE),
            (&small, None, 16_384),
            (&tagged, None, 16_384),
        ] {
            assert!(matches!(
                pixels(input, geometry, edge, read),
                Ok(NativePixels::Rgba(_))
            ));
        }
        let alpha = RgbaImage::from_pixel(w, 5, image::Rgba([31, 12, 3, 17]));
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes)
            .write_image(&alpha, w, 5, ExtendedColorType::Rgba8)
            .unwrap();
        assert!(matches!(
            pixels(&bytes, None, 16_384, read),
            Ok(NativePixels::Rgba(image)) if image == alpha
        ));
    }

    #[test]
    #[ignore = "requires the Nikon Z6 camera TIFF"]
    fn full_tile_source_matches_every_nikon_z6_png_pixel() {
        let bytes = camera_png("nikon_z_6.tif");
        assert!(
            pixel_decoder(&bytes)
                .unwrap()
                .icc_profile()
                .unwrap()
                .is_none()
        );
        assert_rgb_tiles(&bytes);
    }

    #[test]
    #[ignore = "requires the Nikon D850 camera TIFF"]
    fn full_tile_source_matches_every_nikon_d850_png_pixel() {
        let bytes = camera_png("nikon_d850.tif");
        let profile = pixel_decoder(&bytes)
            .unwrap()
            .icc_profile()
            .unwrap()
            .unwrap();
        assert_eq!(profile.len(), 492);
        let requested = std::cell::Cell::new(false);
        let zoom = DecodeCheck::Zoom {
            requested: &|| {
                requested.set(true);
                true
            },
            cancelled: &|| false,
        };
        let actual = pixels(&bytes, None, 16_384, zoom).unwrap();
        assert!(requested.get());
        assert!(matches!(actual, NativePixels::Rgba(_)));
        let expected = pixels(&bytes, None, 16_384, DecodeCheck::Single(&|| false)).unwrap();
        let expected = expected.into_rgba(|| false).unwrap();
        assert_tiles(actual, expected);
    }

    fn camera_png(name: &str) -> Vec<u8> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras")
            .join(name);
        let scratch = tempfile::tempdir().unwrap();
        let full = crate::pipeline::system::preview(
            &path,
            scratch.path(),
            crate::types::RenderLevel::Full,
            crate::decode_control::DecodePriority::Foreground,
            false,
            &crate::control::CancellationToken::default(),
        )
        .unwrap();
        assert!(full.geometry.is_none());
        let bytes = std::fs::read(full.path).unwrap();
        assert_eq!(
            image::guess_format(&bytes).unwrap(),
            image::ImageFormat::Png
        );
        bytes
    }

    #[test]
    #[ignore = "requires the local 60 MP camera fixture"]
    fn full_tile_source_matches_every_sigma_pixel() {
        let bytes = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/cameras/sigma_fp_l.JPG"),
        )
        .unwrap();
        assert_rgb_tiles(&bytes);
    }

    fn assert_rgb_tiles(bytes: &[u8]) {
        let native = pixels(bytes, None, 16_384, DecodeCheck::Single(&|| false)).unwrap();
        assert!(matches!(native, NativePixels::Rgb(_)));
        assert_tiles(native, image::load_from_memory(bytes).unwrap().into_rgba8());
    }

    fn assert_tiles(native: NativePixels, expected: RgbaImage) {
        let expected = into_bgra_frame(expected);
        let (w, h) = expected.buffer().dimensions();
        assert_eq!(native.dimensions(), (w, h));
        for y in (0..h).step_by(1024) {
            for x in (0..w).step_by(1024) {
                let (width, height) = ((w - x).min(1024), (h - y).min(1024));
                let tile = native.bgra_frame(x, y, width, height).unwrap();
                let reference =
                    image::imageops::crop_imm(expected.buffer(), x, y, width, height).to_image();
                assert!(tile.buffer() == &reference, "tile at ({x},{y})");
            }
        }
    }

    #[test]
    fn upload_rows_preserve_edges_and_drop_padding() {
        let source = RgbaImage::from_fn(5, 3, |x, y| image::Rgba([x as u8, 9, y as u8, 77]));
        for (x, y, w, h) in [(3, 1, 2, 2), (0, 0, 5, 3), (4, 2, 1, 1), (1, 0, 3, 3)] {
            let expected = image::imageops::crop_imm(&source, x, y, w, h).to_image();
            let tile = copy_bgra_frame(&source, x, y, w, h).unwrap();
            assert_eq!(tile.buffer(), into_bgra_frame(expected).buffer());
        }
        assert!(copy_bgra_frame(&source, 1, 1, 0, 1).is_err());
        assert!(copy_bgra_frame(&source, u32::MAX, 1, 2, 2).is_err());
        assert!(copy_bgra_frame(&source, 0, 2, 1, 2).is_err());
        let tile = tile_pixels(crate::HeifTile {
            width: 1,
            height: 2,
            payload: crate::HeifTileData::Rgba {
                stride: 6,
                bytes: [1, 2, 3, 4, 90, 91, 5, 6, 7, 8, 92, 93].into(),
            },
        })
        .unwrap();
        assert_eq!(
            into_bgra_frame(tile).buffer().as_raw(),
            &[3, 2, 1, 4, 7, 6, 5, 8]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn cached_jpeg_requires_applied_srgb_and_matching_dimensions() {
        use crate::backends::apple_image_io::cached_jpeg;
        use crate::types::{ByteIntegrity, ImageOperation, ImageOrigin};
        let mut facts =
            crate::media_source::test_facts(ImageOrigin::PrimaryImage, (8, 4).into(), true);
        facts.byte_integrity = ByteIntegrity::Reencoded;
        facts.processing.push(ImageOperation::Encode {
            format: "jpeg".into(),
        });
        assert!(!native_jpeg(&facts));
        facts.processing.insert(
            0,
            ImageOperation::ColorConvert {
                target: "sRGB".into(),
            },
        );
        assert!(native_jpeg(&facts));
        facts.exif_orientation = 6;
        assert!(!native_jpeg(&facts));

        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode(
                &[192, 64, 16].repeat(32),
                8,
                4,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        let output = cached_jpeg(&bytes, 8, 4, || false).unwrap().unwrap();
        assert!(
            output
                .pixels()
                .all(|p| p[0] > p[1] && p[1] > p[2] && p[3] == 255)
        );
        assert!(cached_jpeg(&bytes, 4, 8, || false).unwrap().is_none());
        assert!(
            cached_jpeg(&bytes, 16384, 16384, || false)
                .unwrap()
                .is_none()
        );
    }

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
    fn jpeg_fit_reports_completed_stages_until_cancellation() {
        use JpegFitStage::*;
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode(
                &[32, 110, 192].repeat(32),
                8,
                4,
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        let stages = std::cell::RefCell::new(Vec::new());
        let stop = std::sync::atomic::AtomicBool::new(false);
        let observe = |stage| {
            stages.borrow_mut().push(stage);
            stop.store(stage == Decoded, std::sync::atomic::Ordering::Relaxed);
        };
        let frame = selected_preview_pixels(&bytes, None, || true, || false, observe).unwrap();
        assert_eq!(frame, preview_pixels(&bytes, None).unwrap());
        assert_eq!(
            stages.take(),
            [DecodeStarted, Decoded, Resized, Oriented, ColorReady]
        );
        let result = selected_preview_pixels(
            &bytes,
            None,
            || true,
            || stop.load(std::sync::atomic::Ordering::Relaxed),
            observe,
        );
        assert!(matches!(result, Err(MediaError::Cancelled)));
        assert_eq!(stages.take(), [DecodeStarted, Decoded]);
    }

    #[test]
    fn jpeg_fit_keeps_complete_pixels_for_grayscale_and_native_fallback() {
        use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};
        for (color, channels) in [(ExtendedColorType::L8, 1), (ExtendedColorType::Rgb8, 3)] {
            let mut bytes = Vec::new();
            let input = (0..512 * 512 * channels)
                .map(|i| ((i * 127 + i / 71) % 256) as u8)
                .collect::<Vec<_>>();
            JpegEncoder::new_with_quality(&mut bytes, 97)
                .encode(&input, 512, 512, color)
                .unwrap();
            assert!(bytes.len() > crate::formats::jpeg::HEADER_BUFFER);
            if channels == 3 {
                // libjpeg rejects the missing EOI. The portable decoder
                // accepts the complete final scan, but needs its entropy.
                bytes.truncate(bytes.len() - 2);
                let plan = crate::backends::libjpeg::plan_decode(
                    crate::types::EncodedDimensions((512, 512).into()),
                    512,
                );
                assert!(
                    crate::backends::libjpeg::decode_cancellable(&bytes, plan, &|| false).is_err()
                );
            }
            let expected = image::load_from_memory(&bytes).unwrap().into_rgba8();
            assert!(preview_pixels(&bytes, None).unwrap() == expected);
        }
    }

    #[test]
    #[ignore = "requires the pinned camera JPEGs"]
    fn jpeg_fit_metadata_prefix_preserves_camera_pixels() {
        let cameras =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for name in ["nikon_z50.JPG", "fujifilm_gfx_50s_ii.JPG"] {
            let bytes = std::fs::read(cameras.join(name)).unwrap();
            let mut decoder = pixel_decoder(&bytes).unwrap();
            let orientation = decoder.orientation().unwrap();
            let profile =
                crate::formats::jpeg::color::resolve(&bytes, decoder.icc_profile().unwrap())
                    .unwrap();
            let frame = jpeg::preview(&bytes, decoder, orientation, DecodeCheck::Single(&|| false))
                .unwrap();
            let reference = finish_pixels(frame, profile.as_deref(), &|| false).unwrap();
            let actual = preview_pixels(&bytes, None).unwrap();
            assert!(actual == reference, "{name}");
        }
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
            let mut reference = image::load_from_memory(&jpg).unwrap();
            reference.apply_orientation(image::metadata::Orientation::from_exif(code).unwrap());
            assert_eq!(oriented, reference.into_rgba8(), "EXIF {code}");
            assert_eq!(
                oriented.dimensions(),
                if code <= 4 { (16, 8) } else { (8, 16) }
            );
            let preview = preview_pixels(&bytes, None).unwrap();
            let mut padded = bytes.clone();
            padded.resize(crate::formats::jpeg::HEADER_BUFFER + 1, 0);
            assert_eq!(preview_pixels(&padded, None).unwrap(), preview);
            assert_eq!(preview.dimensions(), oriented.dimensions());
            for image in [&oriented, &preview] {
                let pixel = image.get_pixel(0, 0);
                assert_eq!(
                    pixel[0] > pixel[2],
                    matches!(code, 1 | 4 | 5 | 6),
                    "orientation {code}"
                );
            }
            let geometry = PreviewGeometry {
                display_size: PreviewDisplaySize {
                    width: 4,
                    height: 3,
                },
                content_rect: PreviewContentRect {
                    x: 2,
                    y: 1,
                    width: 4,
                    height: 3,
                },
            };
            let crop = image::imageops::crop_imm(&oriented, 2, 1, 4, 3).to_image();
            assert_eq!(preview_pixels(&bytes, Some(geometry)).unwrap(), crop);
            assert_eq!(full_pixels(&bytes, Some(geometry)).unwrap(), crop);
        }
    }

    #[test]
    #[ignore = "requires local camera fixtures and large native buffers"]
    fn rotated_camera_jpegs_match_portable_full() {
        let cameras =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for name in [
            "canon_eos_rp.JPG",
            "fujifilm_gfx_50s_ii.JPG",
            "fujifilm_x100vi.JPG",
        ] {
            let bytes = std::fs::read(cameras.join(name)).unwrap();
            let mut decoder = image::codecs::jpeg::JpegDecoder::new(Cursor::new(&bytes)).unwrap();
            let orientation = decoder.orientation().unwrap();
            assert_eq!(orientation.to_exif(), 8, "{name}");
            let profile =
                crate::formats::jpeg::color::resolve(&bytes, decoder.icc_profile().unwrap())
                    .unwrap();
            let mut reference = DynamicImage::from_decoder(decoder).unwrap();
            reference.apply_orientation(orientation);
            let reference = finish_pixels(
                fit(reference, None, 16_384).unwrap(),
                profile.as_deref(),
                &|| false,
            )
            .unwrap();
            assert!(full_pixels(&bytes, None).unwrap() == reference, "{name}");
            let native = pixels(&bytes, None, 16_384, DecodeCheck::Single(&|| false)).unwrap();
            assert_eq!(
                matches!(native, NativePixels::Transposed(..)),
                name != "canon_eos_rp.JPG",
                "{name}"
            );
            let (w, h) = reference.dimensions();
            assert_eq!(native.dimensions(), (w, h));
            for y in (0..h).step_by(1024) {
                for x in (0..w).step_by(1024) {
                    let (tw, th) = ((w - x).min(1024), (h - y).min(1024));
                    let tile = native.bgra_frame(x, y, tw, th).unwrap();
                    let expected = copy_bgra_frame(&reference, x, y, tw, th).unwrap();
                    assert!(tile.buffer() == expected.buffer(), "{name} at ({x}, {y})");
                }
            }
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
        assert!(check_pixel_count(8192, 8192).is_ok());
        assert!(check_pixel_count(8193, 8192).is_err());
        assert_eq!(
            fit(DynamicImage::new_rgb8(8192, 32), None, 4096)
                .unwrap()
                .dimensions(),
            (4096, 16)
        );
        assert!(preview_pixels(b"broken", None).is_err());
    }

    #[test]
    #[ignore = "requires the Nikon D850 TIFF profile"]
    fn nikon_adobe_rgb_reuse_requires_the_complete_profile_and_preserves_alpha() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/nikon_d850.tif");
        let input = crate::media_input::MediaInput::open(&path).unwrap();
        let nikon = crate::formats::tiff::probe(input.bytes())
            .unwrap()
            .icc
            .unwrap();
        let dcf = crate::formats::jpeg::color::adobe_rgb().unwrap();
        assert!(is_nikon_adobe_rgb(nikon));
        assert!(!is_generated_adobe_rgb(nikon));
        assert!(!is_nikon_adobe_rgb(dcf));
        // Same vendor, name and length but a different red transfer curve.
        let mut edited = nikon.to_vec();
        assert_eq!(&edited[380..384], b"curv");
        edited[392..394].copy_from_slice(&256u16.to_be_bytes());
        assert!(!is_nikon_adobe_rgb(&edited));
        let source = RgbaImage::from_fn(256, 256, |x, y| {
            image::Rgba([x as u8, y as u8, (x ^ y) as u8, y as u8])
        });
        for profile in [nikon, dcf, &edited, nikon, dcf] {
            let mut expected = source.clone();
            srgb_transform(profile, PixelFormat::RGBA_8)
                .unwrap()
                .transform_in_place(expected.as_mut());
            let mut actual = source.clone();
            apply_profile(&mut actual, profile).unwrap();
            assert!(actual == expected);
            assert!(apply_profile(&mut actual, &nikon[..32]).is_err());
        }
    }

    #[test]
    fn dcf_worker_reuse_keeps_transparency_and_rejects_bad_profiles() {
        let dcf = crate::formats::jpeg::color::adobe_rgb().unwrap();
        let srgb = Profile::new_srgb().icc().unwrap();
        for red in [0, 128, 255, 0] {
            let source = RgbaImage::from_fn(256, 256, |x, y| {
                image::Rgba([red, x as u8, y as u8, (x ^ y) as u8])
            });
            let mut expected = source.clone();
            srgb_transform(dcf, PixelFormat::RGBA_8)
                .unwrap()
                .transform_in_place(expected.as_mut());
            let mut actual = source;
            apply_profile(&mut actual, dcf).unwrap();
            assert!(actual == expected);
            assert!(apply_profile(&mut actual, &dcf[..32]).is_err());
            apply_profile(&mut actual, &srgb).unwrap();
            assert!(actual == expected);
        }
    }

    #[test]
    fn generated_srgb_ignores_only_the_creation_time() {
        let mut bytes = Profile::new_srgb().icc().unwrap();
        assert!(is_generated_srgb(&bytes));
        bytes[35] = (bytes[35] + 1) % 60;
        assert!(is_generated_srgb(&bytes));
        assert!(!is_generated_srgb(&bytes[..35]));
        for index in [0, 23, 36, 128, bytes.len() - 1] {
            bytes[index] ^= 1;
            assert!(!is_generated_srgb(&bytes));
            bytes[index] ^= 1;
        }
    }

    #[test]
    fn generated_profile_matches_little_cms_for_every_rgb8_value() {
        let generated = Profile::new_srgb().icc().unwrap();
        let transform = Transform::<u8, u8>::new_flags(
            &Profile::new_icc(&generated).unwrap(),
            PixelFormat::RGBA_8,
            &Profile::new_srgb(),
            PixelFormat::RGBA_8,
            Intent::RelativeColorimetric,
            Flags::COPY_ALPHA,
        )
        .unwrap();
        // Check one 256 × 256 slice at a time and include non-opaque alpha.
        let mut slice = RgbaImage::from_fn(256, 256, |x, y| {
            image::Rgba([0, x as u8, y as u8, (x ^ y) as u8])
        });
        for red in 0..=255 {
            for pixel in slice.pixels_mut() {
                pixel[0] = red;
            }
            let mut converted = slice.clone();
            transform.transform_in_place(converted.as_mut());
            assert!(converted == slice, "sRGB identity failed at red={red}");
        }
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
