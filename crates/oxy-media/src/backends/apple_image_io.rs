use crate::MediaError;
use image::{DynamicImage, ImageBuffer, Rgba, RgbaImage};
use parking_lot::Mutex;
use std::{
    ffi::c_void,
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::unix::ffi::OsStrExt,
    path::Path,
    ptr,
};

// ImageIO can report a successful JPEG finalize while concurrent operations on
// the same large HEIF source leave the destination truncated. Serialize full
// transcodes, but keep thumbnail decode independent so a background cache
// write cannot block the selected image.
static HEIF_TRANSCODE_LOCK: Mutex<()> = Mutex::new(());

unsafe extern "C" {
    fn oxy_heif_metal_sharpen(
        pixels: *mut u8,
        length: usize,
        width: u32,
        height: u32,
        source: *const std::ffi::c_char,
    ) -> bool;
    fn oxy_apple_cached_jpeg(
        bytes: *const u8,
        length: usize,
        width: u32,
        height: u32,
        context: *const c_void,
        cancelled: extern "C" fn(*const c_void) -> bool,
        output: *mut c_void,
        allocate: unsafe extern "C" fn(*mut c_void, usize) -> *mut u8,
    ) -> i32;
    fn oxy_apple_image_io_can_decode(bytes: *const u8, bytes_len: usize) -> i32;
    fn oxy_apple_image_io_decode_rgba8(
        bytes: *const u8,
        bytes_len: usize,
        extension: *const u8,
        extension_len: usize,
        max_size: u32,
        embedded_only: bool,
        hdr_min_pixels: u32,
        context: *const c_void,
        cancelled: extern "C" fn(*const c_void) -> bool,
        output: *mut c_void,
        allocate: unsafe extern "C" fn(*mut c_void, usize) -> *mut u8,
        width: *mut u32,
        height: *mut u32,
    ) -> i32;
    fn oxy_apple_image_io_render_jpeg(
        source_bytes: *const u8,
        source_bytes_len: usize,
        extension: *const u8,
        extension_len: usize,
        destination_path: *const u8,
        destination_path_len: usize,
        max_size: u32,
        quality: u8,
        context: *const c_void,
        hsp_cancelled: Option<extern "C" fn(*const c_void) -> bool>,
    ) -> i32;
    fn oxy_apple_image_io_write_jpeg(
        path: *const u8,
        path_len: usize,
        pixels: *const u8,
        pixels_len: usize,
        width: u32,
        height: u32,
        quality: u8,
    ) -> i32;
    #[cfg(test)]
    fn oxy_apple_image_io_sharpen_rgba8(
        pixels: *mut u8,
        pixels_len: usize,
        width: u32,
        height: u32,
    ) -> i32;
}

pub(crate) fn cached_jpeg(
    bytes: &[u8],
    width: u32,
    height: u32,
    cancelled: impl Fn() -> bool,
) -> Result<Option<RgbaImage>, MediaError> {
    let mut pixels = Vec::new();
    if !draw_cached_jpeg(bytes, width, height, &cancelled, &mut pixels)? {
        return Ok(None);
    }
    Ok(RgbaImage::from_raw(width, height, pixels))
}

fn draw_cached_jpeg<F: Fn() -> bool>(
    bytes: &[u8],
    width: u32,
    height: u32,
    cancelled: &F,
    pixels: &mut Vec<u8>,
) -> Result<bool, MediaError> {
    if width == 0
        || height == 0
        || width.max(height) > 16_384
        || u64::from(width) * u64::from(height) > 64 * 1024 * 1024
    {
        return Ok(false);
    }
    // SAFETY: the synchronous wrapper polls and borrows the checked raster
    // on this thread only. It retains no pointers after releasing the draw.
    let status = unsafe {
        oxy_apple_cached_jpeg(
            bytes.as_ptr(),
            bytes.len(),
            width,
            height,
            ptr::from_ref(cancelled).cast(),
            poll_cancelled::<F>,
            ptr::from_mut(pixels).cast(),
            allocate_output,
        )
    };
    // A failed native decode permits the portable fallback. A withdrawn
    // selection must never start another decoder for the same bytes.
    if status == 7 || cancelled() {
        return Err(MediaError::Cancelled);
    }
    Ok(status == 0 && pixels.len() == width as usize * height as usize * 4)
}

pub fn capability() -> Result<(), MediaError> {
    Ok(())
}

/// Metal uses a copy of the RGBA frame and one luma byte per pixel,
/// bounded to 256 MiB and 64 MiB respectively.
/// Failure keeps the CPU input intact for the existing per-tile computation.
pub(crate) fn sharpen_display(image: &mut RgbaImage) -> bool {
    let (width, height) = image.dimensions();
    let bytes = image.as_mut();
    if bytes.is_empty() || bytes.len() > 256 * 1024 * 1024 {
        return false;
    }
    let source = concat!(include_str!("apple_image_io/sharpen.metal"), "\0");
    // SAFETY: RgbaImage is tightly packed. The wrapper reads the nul-terminated
    // source synchronously and finishes all writes before returning.
    unsafe {
        oxy_heif_metal_sharpen(
            bytes.as_mut_ptr(),
            bytes.len(),
            width,
            height,
            source.as_ptr().cast(),
        )
    }
}

pub fn can_decode(path: &Path) -> Result<(), MediaError> {
    let input = crate::media_input::MediaInput::open(path)?;
    let bytes = input.bytes();
    if unsafe { oxy_apple_image_io_can_decode(bytes.as_ptr(), bytes.len()) } != 0 {
        Ok(())
    } else {
        Err(native_error("ImageIO could not open the selected image"))
    }
}

pub fn decode_rgba8(path: &Path, max_size: u32) -> Result<DynamicImage, MediaError> {
    decode_rgba8_cancellable(path, max_size, &|| false)
}

pub(crate) fn decode_rgba8_cancellable(
    path: &Path,
    max_size: u32,
    cancelled: &impl Fn() -> bool,
) -> Result<DynamicImage, MediaError> {
    read_rgba8(path, max_size, DecodeMode::Image, cancelled)
}

/// Decode the isolated camera item as a primary so ImageIO cannot select
/// another, smaller thumbnail from the original container.
pub(crate) fn camera_thumbnail(bytes: &[u8]) -> Result<DynamicImage, MediaError> {
    read_rgba8_bytes(
        bytes,
        &[],
        crate::delivery::THUMBNAIL_EDGE,
        DecodeMode::Image,
        &|| false,
    )
}

pub(crate) fn embedded_thumbnail(path: &Path, max_size: u32) -> Result<RgbaImage, MediaError> {
    read_rgba8(path, max_size, DecodeMode::Embedded, &|| false).map(DynamicImage::into_rgba8)
}

enum DecodeMode {
    Image,
    Embedded,
    HeifItem,
    #[cfg(test)]
    SerialReference,
}

fn read_rgba8(
    path: &Path,
    max_size: u32,
    mode: DecodeMode,
    cancelled: &impl Fn() -> bool,
) -> Result<DynamicImage, MediaError> {
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    let input = crate::media_input::MediaInput::open(path)?;
    let extension = super::apple_core_image::raw_extension(path);
    read_rgba8_bytes(input.bytes(), extension, max_size, mode, cancelled)
}

/// Decode a validated, in-memory HEIF picture at its declared extent.
/// A thumbnail substitution or implicit geometry change is never acceptable.
pub(crate) fn decode_heif_bytes(
    bytes: &[u8],
    size: (u32, u32),
) -> Result<DynamicImage, MediaError> {
    if size.0.min(size.1) == 0 || size.0.max(size.1) > 4096 {
        return Err(MediaError::UnqualifiedFrameRepresentation);
    }
    let image = read_rgba8_bytes(
        bytes,
        &[],
        size.0.max(size.1),
        DecodeMode::HeifItem,
        &|| false,
    )?;
    if (image.width(), image.height()) != size {
        return Err(MediaError::UnqualifiedFrameRepresentation);
    }
    Ok(image)
}

// The decoder knows the transformed dimensions only after opening the
// source. Give it the final, zeroed Rust buffer at that point. Allocation
// failure must still return a native error without unwinding across C.
unsafe extern "C" fn allocate_output(output: *mut c_void, len: usize) -> *mut u8 {
    // SAFETY: each caller lends its local Vec exclusively to this
    // synchronous callback. A second call cannot invalidate a live pointer.
    let pixels = unsafe { &mut *output.cast::<Vec<u8>>() };
    if len == 0 || !pixels.is_empty() {
        return ptr::null_mut();
    }
    let Ok(layout) = std::alloc::Layout::array::<u8>(len) else {
        return ptr::null_mut();
    };
    // Let the allocator supply zero pages. Manually filling the whole
    // destination before the draw touches up to 256 MiB twice.
    // SAFETY: the checked non-empty layout is exactly that of len bytes.
    let base = unsafe { std::alloc::alloc_zeroed(layout) };
    if base.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: this is a fresh, initialized allocation from Rust's global
    // allocator. The Vec takes sole ownership with the identical layout.
    *pixels = unsafe { Vec::from_raw_parts(base, len, len) };
    pixels.as_mut_ptr()
}

extern "C" fn poll_cancelled<F: Fn() -> bool>(context: *const c_void) -> bool {
    // SAFETY: The synchronous wrapper only polls this borrowed F on its
    // calling thread. Never let a panic unwind across the native boundary.
    let poll = unsafe { &*context.cast::<F>() };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(poll)).unwrap_or(true)
}

fn read_rgba8_bytes<F: Fn() -> bool>(
    bytes: &[u8],
    extension: &[u8],
    max_size: u32,
    mode: DecodeMode,
    cancelled: &F,
) -> Result<DynamicImage, MediaError> {
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    let mut pixels = Vec::<u8>::new();
    let mut width = 0;
    let mut height = 0;
    // SAFETY: The wrapper borrows pixels on the calling thread and writes
    // at most the requested length. It joins all draws before returning
    // and retains neither callback, pointer nor context on any path.
    let status = unsafe {
        oxy_apple_image_io_decode_rgba8(
            bytes.as_ptr(),
            bytes.len(),
            extension.as_ptr(),
            extension.len(),
            max_size.max(1),
            matches!(mode, DecodeMode::Embedded),
            match mode {
                DecodeMode::Image => 2 * 1024 * 1024,
                // A single RAW request may process dozens of medium HDR
                // tiles sequentially. Allow the bounded draw for each tile.
                DecodeMode::HeifItem => 1024 * 1024,
                DecodeMode::Embedded => 0,
                #[cfg(test)]
                DecodeMode::SerialReference => 0,
            },
            ptr::from_ref(cancelled).cast(),
            poll_cancelled::<F>,
            ptr::from_mut(&mut pixels).cast(),
            allocate_output,
            &mut width,
            &mut height,
        )
    };
    if status == 7 {
        return Err(MediaError::Cancelled);
    }
    if status != 0 {
        return Err(native_error(format!(
            "decode failed at native stage {status}"
        )));
    }
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    let expected_len = usize::try_from(width)
        .ok()
        .and_then(|width| width.checked_mul(4))
        .and_then(|stride| {
            usize::try_from(height)
                .ok()
                .and_then(|height| stride.checked_mul(height))
        })
        .ok_or_else(|| native_error("decoded image buffer size overflow"))?;
    if pixels.is_empty() || pixels.len() != expected_len {
        return Err(native_error("decoded RGBA length mismatch"));
    }
    let image = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_vec(width, height, pixels)
        .ok_or_else(|| native_error("decoded image buffer dimensions do not match"))?;
    Ok(DynamicImage::ImageRgba8(image))
}

pub fn render_jpeg(
    source: &Path,
    input: &crate::media_input::MediaInput,
    destination: &Path,
    max_size: Option<u32>,
    quality: u8,
) -> Result<(), MediaError> {
    let extension = super::apple_core_image::raw_extension(source);
    let source = input.bytes();
    let destination = destination.as_os_str().as_bytes();
    let status = unsafe {
        oxy_apple_image_io_render_jpeg(
            source.as_ptr(),
            source.len(),
            extension.as_ptr(),
            extension.len(),
            destination.as_ptr(),
            destination.len(),
            max_size.unwrap_or(0),
            quality,
            ptr::null(),
            None,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(native_error(format!(
            "render JPEG failed at native stage {status}"
        )))
    }
}

pub fn write_jpeg(
    image: &DynamicImage,
    path: &Path,
    quality: u8,
    cancelled: &impl Fn() -> bool,
) -> Result<(), MediaError> {
    // A delayed display write can lose its selection while an HSP or HEIF
    // transcode owns ImageIO. Leave the Full worker available on cancellation.
    let _writer = JpegWriter::acquire(cancelled)?;
    let converted;
    let rgba = if let Some(rgba) = image.as_rgba8() {
        rgba
    } else {
        converted = image.to_rgba8();
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        &converted
    };
    let path_bytes = path.as_os_str().as_bytes();
    // SAFETY: the path and pixel buffers outlive the synchronous encoder.
    let status = unsafe {
        oxy_apple_image_io_write_jpeg(
            path_bytes.as_ptr(),
            path_bytes.len(),
            rgba.as_raw().as_ptr(),
            rgba.as_raw().len(),
            rgba.width(),
            rgba.height(),
            quality,
        )
    };
    if status != 0 {
        return Err(native_error(format!(
            "JPEG encode failed at native stage {status}"
        )));
    }
    if has_complete_jpeg_markers(path)? {
        Ok(())
    } else {
        Err(native_error("native finalize produced a truncated JPEG"))
    }
}

pub fn transcode_jpeg(
    source: &Path,
    destination: &Path,
    quality: u8,
    cancelled: &impl Fn() -> bool,
) -> Result<(), MediaError> {
    let input = crate::media_input::MediaInput::open(source)?;
    transcode_jpeg_bytes(input.bytes(), destination, quality, cancelled)
}

fn transcode_jpeg_bytes(
    source_bytes: &[u8],
    destination: &Path,
    quality: u8,
    cancelled: &impl Fn() -> bool,
) -> Result<(), MediaError> {
    // The previous writer may outlast the selection. Recheck on handoff
    // before committing to a synchronous ImageIO call.
    JpegWriter::acquire(cancelled)?.transcode(source_bytes, destination, quality, false, cancelled)
}

pub(crate) struct JpegWriter {
    _guard: parking_lot::MutexGuard<'static, ()>,
}

impl JpegWriter {
    pub(crate) fn acquire(cancelled: &impl Fn() -> bool) -> Result<Self, MediaError> {
        let guard = crate::decode_control::acquire_file_lock(&HEIF_TRANSCODE_LOCK, cancelled)?;
        Ok(Self { _guard: guard })
    }

    pub(crate) fn try_acquire() -> Option<Self> {
        HEIF_TRANSCODE_LOCK
            .try_lock()
            .map(|guard| Self { _guard: guard })
    }

    pub(crate) fn transcode_hsp(
        &self,
        wrapped: &[u8],
        destination: &Path,
        cancelled: &impl Fn() -> bool,
    ) -> Result<(), MediaError> {
        let bands = std::thread::available_parallelism().is_ok_and(|n| n.get() >= 4);
        self.transcode(wrapped, destination, 95, bands, cancelled)
    }

    fn transcode<F: Fn() -> bool>(
        &self,
        source_bytes: &[u8],
        destination: &Path,
        quality: u8,
        hdr_bands: bool,
        cancelled: &F,
    ) -> Result<(), MediaError> {
        let destination_bytes = destination.as_os_str().as_bytes();
        // Native size, without a RAW type hint. ImageIO applies orientation
        // before the sRGB draw so the cached tile coordinates stay upright.
        // SAFETY: both slices, the writer and the callback outlive this
        // synchronous call. Only the calling thread polls between batches.
        let status = unsafe {
            oxy_apple_image_io_render_jpeg(
                source_bytes.as_ptr(),
                source_bytes.len(),
                ptr::null(),
                0,
                destination_bytes.as_ptr(),
                destination_bytes.len(),
                0,
                quality,
                ptr::from_ref(cancelled).cast(),
                hdr_bands.then_some(poll_cancelled::<F>),
            )
        };
        if status == 8 {
            return Err(MediaError::Cancelled);
        }
        if status != 0 {
            return Err(native_error(format!("native stage {status}")));
        }
        if has_complete_jpeg_markers(destination)? {
            Ok(())
        } else {
            Err(native_error("native finalize produced a truncated JPEG"))
        }
    }
}

fn has_complete_jpeg_markers(path: &Path) -> Result<bool, std::io::Error> {
    let mut file = File::open(path)?;
    if file.metadata()?.len() < 4 {
        return Ok(false);
    }
    let mut start = [0_u8; 2];
    file.read_exact(&mut start)?;
    file.seek(SeekFrom::End(-2))?;
    let mut end = [0_u8; 2];
    file.read_exact(&mut end)?;
    Ok(start == [0xff, 0xd8] && end == [0xff, 0xd9])
}

#[cfg(test)]
pub fn sharpen_rgba8(image: &mut RgbaImage) -> Result<(), MediaError> {
    let width = image.width();
    let height = image.height();
    let pixels = image.as_mut();
    let status = unsafe {
        oxy_apple_image_io_sharpen_rgba8(pixels.as_mut_ptr(), pixels.len(), width, height)
    };
    if status == 0 {
        Ok(())
    } else {
        Err(native_error(format!(
            "display sharpening failed at native stage {status}"
        )))
    }
}

fn native_error(message: impl Into<String>) -> MediaError {
    MediaError::NativeDecode {
        backend: "Apple ImageIO",
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires ImageIO HLG support and the Panasonic S5 fixture"]
    fn cancelled_hsp_draw_stops_before_fallback_or_jpeg_creation() {
        use crate::{formats::hsp, media_input::MediaInput};

        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras/_PAN0301.HSP");
        let input = MediaInput::open(&path).unwrap();
        let frame = hsp::probe(input.bytes()).unwrap();
        let wrapped = hsp::heif::wrap(&frame).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("cancelled.jpg");
        let caller = std::thread::current().id();
        let writer = JpegWriter::acquire(&|| false).unwrap();
        // Stop after decode, after the first joined group and during a
        // later group. A cancelled draw must not retry the whole image.
        for stop in [1, 2, 5] {
            let polls = std::cell::Cell::new(0);
            let result = writer.transcode(&wrapped, &output, 95, true, &|| {
                assert_eq!(std::thread::current().id(), caller);
                polls.set(polls.get() + 1);
                polls.get() == stop
            });
            assert!(matches!(result, Err(MediaError::Cancelled)));
            assert_eq!(polls.get(), stop);
            assert!(!output.exists());
        }
    }

    #[test]
    #[ignore = "requires ImageIO access and the Panasonic S5 and S1R fixtures"]
    fn hsp_full_bands_match_the_serial_jpeg_including_rotation() {
        use crate::{formats::hsp, media_input::MediaInput};

        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        let dir = tempfile::tempdir().unwrap();
        let reference = dir.path().join("serial.jpg");
        let output = dir.path().join("bands.jpg");
        for (name, rotate) in [
            ("_PAN0301.HSP", false),
            ("_PAN0766.HSP", true),
            ("P1034889.HSP", false),
        ] {
            let input = MediaInput::open(&root.join(name)).unwrap();
            let mut frame = hsp::probe(input.bytes()).unwrap();
            if rotate {
                frame.orientation = 6;
            }
            let size = frame.encoded.to_display(frame.orientation).0;
            let wrapped = hsp::heif::wrap(&frame).unwrap();
            let writer = JpegWriter::acquire(&|| false).unwrap();
            writer
                .transcode(&wrapped, &reference, 95, false, &|| false)
                .unwrap();
            writer.transcode_hsp(&wrapped, &output, &|| false).unwrap();
            drop(writer);
            assert_eq!(
                image::image_dimensions(&output).unwrap(),
                (size.width, size.height)
            );
            let before = std::fs::read(&reference).unwrap();
            let after = std::fs::read(&output).unwrap();
            assert!(before == after, "HSP JPEG differs for {name}");
            // Without ImageIO access both calls can appear to succeed with
            // an empty bitmap. Verify real contrast on these three photos.
            let rgb = image::load_from_memory(&after).unwrap().into_rgb8();
            let data = rgb.as_raw();
            assert!(
                data.iter()
                    .min()
                    .unwrap()
                    .abs_diff(*data.iter().max().unwrap())
                    > 64
            );
        }
    }

    #[test]
    #[ignore = "requires Nikon HLG and Canon PQ HIF camera fixtures"]
    fn hdr_preview_bands_match_serial_colorsync_byte_for_byte() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for name in ["DSC_0090.HIF", "AJKL0637.HIF"] {
            let path = root.join(name);
            let serial = read_rgba8(&path, 4096, DecodeMode::SerialReference, &|| false).unwrap();
            let preview = decode_rgba8(&path, 4096).unwrap();
            assert_eq!((preview.width(), preview.height()), (4096, 2730));
            assert_eq!(preview.width(), serial.width());
            assert_eq!(preview.height(), serial.height());
            // A restricted ImageIO decoder can return two equal black frames.
            assert!(
                serial
                    .as_bytes()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[..3] != [0; 3]),
                "no color samples in {name}"
            );
            assert!(preview.as_bytes() == serial.as_bytes(), "{name}");
        }
    }

    #[test]
    fn image_io_draw_uses_one_zeroed_rust_allocation() {
        let mut pixels = Vec::<u8>::new();
        let target = ptr::from_mut(&mut pixels).cast();
        // SAFETY: target is exclusively borrowed from the local vector.
        let allocate = |len| unsafe { allocate_output(target, len) };
        assert!(allocate(0).is_null());
        assert!(allocate(usize::MAX).is_null());
        let raster = allocate(7 * 9 * 4);
        assert!(!raster.is_null());
        // SAFETY: the successful grant covers this last byte of the raster.
        unsafe { raster.add(7 * 9 * 4 - 1).write(255) };
        assert!(allocate(4096).is_null());
        let image = RgbaImage::from_raw(7, 9, pixels).unwrap();
        assert_eq!(image.as_ptr(), raster.cast_const());
        assert_eq!(image[(0, 0)], Rgba([0; 4]));
        assert_eq!(image[(6, 8)], Rgba([0, 0, 0, 255]));
    }

    #[test]
    fn cached_jpeg_cancellation_before_allocation_and_before_the_draw() {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode(&[91; 8 * 4 * 3], 8, 4, image::ExtendedColorType::Rgb8)
            .unwrap();
        let mut output = Vec::new();
        assert!(!draw_cached_jpeg(&bytes, 4, 8, &|| false, &mut output).unwrap());
        assert_eq!(output.capacity(), 0);
        // After source creation, after opening the image, after allocating
        // the destination, then after the synchronous draw.
        for stop in 1..=4 {
            let mut output = Vec::new();
            let checks = std::cell::Cell::new(0);
            let cancelled = || {
                checks.set(checks.get() + 1);
                checks.get() == stop
            };
            let result = draw_cached_jpeg(&bytes, 8, 4, &cancelled, &mut output);
            assert!(matches!(result, Err(MediaError::Cancelled)));
            assert_eq!(checks.get(), stop);
            if stop < 3 {
                assert_eq!(output.capacity(), 0);
            } else {
                assert_eq!(output.len(), 8 * 4 * 4);
                assert_eq!(output.iter().any(|&v| v != 0), stop == 4);
            }
        }
    }

    #[test]
    #[ignore = "requires cameras/2043.ARW and macOS RAW development"]
    fn cached_jpeg_stops_before_drawing_a_developed_raw() {
        use crate::types::{AssetKind, PreviewKind, PreviewPriority, RenderLevel};
        use std::time::{Duration, Instant};

        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/2043.ARW")
            .canonicalize()
            .unwrap();
        let cache = tempfile::tempdir().unwrap();
        let upgrade = crate::preview_for_app_upgrade(
            &path,
            cache.path(),
            RenderLevel::Full,
            PreviewPriority::Loupe,
            AssetKind::Raw,
            &Default::default(),
        )
        .unwrap();
        let full = upgrade.result;
        let registry = crate::shared_resource_registry();
        let id = &full.resource.as_ref().unwrap().resource_id;
        let lease = registry.resolve(id).unwrap();
        registry.release(id);
        let bytes = registry.materialize(&lease).unwrap();
        drop(lease);
        for completion in upgrade.completions {
            assert!(matches!(
                completion.recv_timeout(Duration::from_secs(10)).unwrap(),
                crate::PersistenceCompletion::Persisted { .. }
            ));
        }
        assert_eq!(full.kind, PreviewKind::Developed);
        assert_eq!((full.width, full.height), (7952, 5304));
        let mut pixels = Vec::new();
        let checks = std::cell::Cell::new(0);
        let withdraw = || {
            checks.set(checks.get() + 1);
            checks.get() == 2
        };
        let result = draw_cached_jpeg(&bytes, full.width, full.height, &withdraw, &mut pixels);
        assert!(matches!(result, Err(MediaError::Cancelled)));
        assert_eq!(pixels.capacity(), 0);

        // GPUI checks ownership once before entering ImageIO. A one-shot
        // withdrawal must reach the caller without a portable decoder retry.
        for stop in [Some(3), None] {
            let polls = Mutex::new(Vec::new());
            let started = Instant::now();
            let result = crate::zoom_artifact_source(
                &bytes,
                &full,
                || false,
                || {
                    let mut times = polls.lock();
                    times.push(started.elapsed().as_micros());
                    Some(times.len()) == stop
                },
            );
            let times = polls.into_inner();
            assert_eq!(times.len(), stop.unwrap_or(5));
            let output = match (stop, result) {
                (Some(_), Err(MediaError::Cancelled)) => 0,
                (None, Ok(crate::NativePixels::Rgba(image))) => {
                    assert_eq!(image.dimensions(), (full.width, full.height));
                    image.as_raw().len()
                }
                _ => panic!("unexpected cached JPEG result"),
            };
            eprintln!(
                "2043.ARW JPEG bytes={} output={output} checks_us={times:?}",
                bytes.len()
            );
        }
    }

    #[test]
    fn cancelled_image_io_skips_open_and_rejects_drawn_pixels() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("cancel.png");
        assert!(matches!(
            decode_rgba8_cancellable(&path, 8, &|| true),
            Err(MediaError::Cancelled)
        ));
        RgbaImage::new(8, 8).save(&path).unwrap();
        // After mapping, after opening ImageIO, before the sRGB draw and
        // before handing the completed image to the caller.
        for stop in 2..=5 {
            let checks = std::cell::Cell::new(0);
            let result = decode_rgba8_cancellable(&path, 8, &|| {
                checks.set(checks.get() + 1);
                checks.get() == stop
            });
            assert!(matches!(result, Err(MediaError::Cancelled)), "{stop}");
            assert_eq!(checks.get(), stop);
        }
        assert_eq!(decode_rgba8(&path, 8).unwrap().width(), 8);
    }

    #[test]
    fn transparent_decode_is_repeatable_and_returns_straight_alpha() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("alpha.png");
        let source = RgbaImage::from_fn(16, 12, |x, _| {
            Rgba([128, 64, 32, [0, 64, 128, 255][(x / 4) as usize]])
        });
        source.save(&path).unwrap();
        let first = decode_rgba8(&path, 16).unwrap().to_rgba8();
        assert_eq!(first.dimensions(), source.dimensions());
        for (expected, actual) in source.pixels().zip(first.pixels()) {
            assert_eq!(actual[3], expected[3]);
            if expected[3] != 0 {
                for channel in 0..3 {
                    assert!(actual[channel].abs_diff(expected[channel]) <= 2);
                }
            }
        }
        for _ in 0..4 {
            assert_eq!(decode_rgba8(&path, 16).unwrap().to_rgba8(), first);
        }
    }

    #[test]
    fn decodes_repository_heif_fixture() {
        let Some(fixture) = crate::sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        if let Err(error) = can_decode(&fixture) {
            eprintln!("skipping unsupported ImageIO HEIF fixture: {error}");
            return;
        }
        let image = decode_rgba8(&fixture, 512).unwrap();
        assert!((510..=512).contains(&image.width().max(image.height())));
    }

    #[test]
    fn writes_jpeg_with_image_io() {
        let output = tempfile::Builder::new().suffix(".jpg").tempfile().unwrap();
        let image = DynamicImage::new_rgba8(32, 16);
        write_jpeg(&image, output.path(), 90, &|| false).unwrap();
        let decoded = image::ImageReader::open(output.path())
            .unwrap()
            .decode()
            .unwrap();
        assert_eq!((decoded.width(), decoded.height()), (32, 16));
    }

    #[test]
    fn cancelled_transcode_stops_at_the_shared_writer_handoff() {
        for display_write in [false, true] {
            let output = tempfile::NamedTempFile::new().unwrap();
            let token = crate::control::CancellationToken::default();
            let cancelled = || {
                // The initial check admits the waiter. It loses its owner
                // before the next check, even when the lock was immediately free.
                let cancelled = token.is_cancelled();
                token.cancel();
                cancelled
            };
            let result = if display_write {
                let image = DynamicImage::new_rgba8(32, 16);
                write_jpeg(&image, output.path(), 95, &cancelled)
            } else {
                transcode_jpeg_bytes(&[], output.path(), 95, &cancelled)
            };
            assert!(matches!(result, Err(MediaError::Cancelled)));
            assert_eq!(output.as_file().metadata().unwrap().len(), 0);
        }
    }

    #[test]
    fn transcodes_orientation_sensitive_heif_to_applied_display_pixels() {
        let Some(fixture) = crate::sony_hif_fixture() else {
            eprintln!("skipping: Sony HIF fixture unavailable (set OXY_HIF_FIXTURE)");
            return;
        };
        if can_decode(&fixture).is_err() {
            return;
        }
        let output = tempfile::Builder::new().suffix(".jpg").tempfile().unwrap();
        transcode_jpeg(&fixture, output.path(), 95, &|| false).unwrap();
        let decoded = image::ImageReader::open(output.path())
            .unwrap()
            .decode()
            .unwrap();
        let display_dimensions = crate::backends::libheif::dimensions(&fixture).unwrap();
        assert_eq!(
            (display_dimensions.width, display_dimensions.height),
            (4672, 7008)
        );
        let presented = decode_rgba8(&fixture, u32::MAX).unwrap();
        assert_eq!(
            (decoded.width(), decoded.height()),
            (presented.width(), presented.height())
        );
        let mut edges = [decoded.width(), decoded.height()];
        edges.sort_unstable();
        assert_eq!(edges, [4672, 7008]);
    }

    #[test]
    fn sharpens_rgba_with_accelerate() {
        let mut image = RgbaImage::from_pixel(3, 3, Rgba([64, 64, 64, 255]));
        image.put_pixel(1, 1, Rgba([128, 128, 128, 255]));
        sharpen_rgba8(&mut image).unwrap();
        assert!(image.get_pixel(1, 1)[0] > 128);
        assert_eq!(image.get_pixel(1, 1)[3], 255);
    }
}
