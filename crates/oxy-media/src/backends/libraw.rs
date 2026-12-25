use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbImage, RgbaImage, imageops::FilterType,
};
mod embedded;
use std::{
    ffi::{CStr, c_char, c_int, c_uint, c_void},
    io::Cursor,
    path::Path,
    slice,
};

const LIBRAW_OPTIONS_NO_DATAERR_CALLBACK: c_uint = 1 << 1;
const LIBRAW_SUCCESS: c_int = 0;
const LIBRAW_NO_THUMBNAIL: c_int = -5;
const LIBRAW_IMAGE_JPEG: c_int = 1;
const LIBRAW_IMAGE_BITMAP: c_int = 2;

pub enum Preview {
    EmbeddedJpeg(Vec<u8>),
    EmbeddedImage(crate::media_source::DecodedImage),
}

#[repr(C)]
struct LibRawData {
    _private: [u8; 0],
}

#[repr(C)]
struct LibRawProcessedImage {
    image_type: c_int,
    height: u16,
    width: u16,
    colors: u16,
    bits: u16,
    data_size: u32,
    data: [u8; 1],
}

unsafe extern "C" {
    fn libraw_init(flags: c_uint) -> *mut LibRawData;
    fn oxy_libraw_init_full(flags: c_uint) -> *mut LibRawData;
    fn libraw_close(raw: *mut LibRawData);
    fn libraw_open_buffer(raw: *mut LibRawData, bytes: *const c_void, len: usize) -> c_int;
    fn libraw_unpack(raw: *mut LibRawData) -> c_int;
    fn libraw_adjust_sizes_info_only(raw: *mut LibRawData) -> c_int;
    fn libraw_dcraw_process(raw: *mut LibRawData) -> c_int;
    fn libraw_set_progress_handler(
        raw: *mut LibRawData,
        callback: extern "C" fn(*mut c_void, c_int, c_int, c_int) -> c_int,
        context: *mut c_void,
    );
    fn libraw_dcraw_make_mem_image(
        raw: *mut LibRawData,
        error: *mut c_int,
    ) -> *mut LibRawProcessedImage;
    fn libraw_dcraw_make_mem_thumb(
        raw: *mut LibRawData,
        error: *mut c_int,
    ) -> *mut LibRawProcessedImage;
    fn libraw_dcraw_clear_mem(image: *mut LibRawProcessedImage);
    fn libraw_get_iheight(raw: *mut LibRawData) -> c_int;
    fn libraw_get_iwidth(raw: *mut LibRawData) -> c_int;
    fn libraw_strerror(error: c_int) -> *const c_char;
    fn oxy_libraw_configure_full(raw: *mut LibRawData);
    fn oxy_libraw_configure_preview(raw: *mut LibRawData);
    fn oxy_libraw_embedded_adobe_rgb(raw: *const LibRawData, sony: bool) -> bool;
    fn oxy_libraw_unpack_sized_thumb(
        raw: *mut LibRawData,
        target_size: c_uint,
        jpeg_only: bool,
    ) -> c_int;
}

pub(crate) fn buffer_dimensions(bytes: &[u8]) -> Result<crate::ImageDimensions, String> {
    match Processor::open_buffer(bytes) {
        Ok(raw) => raw.dimensions(),
        Err(error) => crate::formats::arw::camera_preview(bytes)
            .map(|(_, size)| size.0)
            .ok_or(error),
    }
}

pub fn embedded(
    path: &Path,
    max_size: u32,
) -> Result<(Preview, crate::types::DisplayDimensions), String> {
    let (image, reference, adobe_rgb) = {
        let input = crate::media_input::MediaInput::open(path).map_err(|e| e.to_string())?;
        let raw = match Processor::open_buffer(input.bytes()) {
            Ok(raw) => raw,
            Err(error) => {
                let (jpeg, size) =
                    crate::formats::arw::camera_preview(input.bytes()).ok_or(error)?;
                let adobe_rgb = parent_adobe_rgb(path, input.bytes(), None);
                return Ok((embedded_jpeg(jpeg, adobe_rgb)?, size));
            }
        };
        let (image, reference) = embedded_preview(path, max_size, &raw, input.bytes())?;
        let adobe_rgb = image.image_type() == LIBRAW_IMAGE_JPEG
            && parent_adobe_rgb(path, input.bytes(), Some(&raw));
        (image, reference, adobe_rgb)
    };
    if image.image_type() == LIBRAW_IMAGE_JPEG {
        Ok((embedded_jpeg(image.data(), adobe_rgb)?, reference))
    } else {
        if max_size == 0 {
            return Err("largest embedded preview is not a JPEG".into());
        }
        use sha2::{Digest, Sha256};
        let candidate_id = format!(
            "libraw-bitmap:{}",
            hex::encode(Sha256::digest(image.data()))
        );
        let image = image.decode()?;
        let source = crate::types::DisplayDimensions((image.width(), image.height()).into());
        let mut facts = crate::media_source::source_facts(
            crate::types::ImageOrigin::EmbeddedPreview,
            candidate_id,
            crate::types::EncodedDimensions(source.0),
            1,
            source,
        );
        facts.source.encoded_dimensions = None;
        let image = fit(image, max_size);
        facts.resize(crate::types::DisplayDimensions(
            (image.width(), image.height()).into(),
        ));
        facts.encoded_dimensions = crate::types::EncodedDimensions(facts.display_dimensions.0);
        Ok((
            Preview::EmbeddedImage(crate::media_source::DecodedImage { image, facts }),
            reference,
        ))
    }
}

fn embedded_jpeg(bytes: &[u8], adobe_rgb: bool) -> Result<Preview, String> {
    let jpeg = if adobe_rgb {
        crate::formats::jpeg::color::inherit_adobe_rgb(bytes)?
    } else {
        bytes.to_vec()
    };
    Ok(Preview::EmbeddedJpeg(jpeg))
}

fn parent_adobe_rgb(path: &Path, bytes: &[u8], raw: Option<&Processor<'_>>) -> bool {
    let Some(ext) = path.extension() else {
        return false;
    };
    let arw = ext.eq_ignore_ascii_case("arw")
        && (bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*"));
    let cr3 = ext.eq_ignore_ascii_case("cr3") && bytes.get(4..12) == Some(b"ftypcrx ".as_slice());
    if !arw && !cr3 {
        return false;
    }
    let Some(raw) = raw else {
        // camera_preview has already verified the Sony TIFF structure.
        return arw
            && oxy_metadata_parser::jpeg_preview::exif_presentation(bytes, 0)
                .is_ok_and(|exif| exif.adobe_rgb);
    };
    // SAFETY: the processor and its borrowed source are live for this read.
    if !unsafe { oxy_libraw_embedded_adobe_rgb(raw.inner, arw) } {
        return false;
    }
    // Canon HDR tracks carry their own color description.
    arw || (oxy_metadata_parser::canon_pq::preview(bytes).is_none()
        && oxy_metadata_parser::canon_pq::full(bytes).is_none())
}

pub fn developed(
    path: &Path,
    max_size: Option<u32>,
    cancellation: &crate::control::CancellationToken,
) -> Result<crate::media_source::DecodedImage, String> {
    let (image, source_dimensions) = developed_preview(path, max_size.is_none(), cancellation)?;
    let developed = crate::types::DisplayDimensions((image.width(), image.height()).into());
    // Full development establishes the actual active-area canvas. Header estimates
    // may differ slightly and must not be reported as a resize that never happened.
    let reference = if max_size.is_none() {
        developed
    } else {
        source_dimensions
    };
    let mut facts = crate::media_source::source_facts(
        crate::types::ImageOrigin::RawSensor,
        "raw-sensor".into(),
        crate::types::EncodedDimensions(reference.0),
        1,
        reference,
    );
    facts.source.encoded_dimensions = None;
    facts
        .processing
        .push(crate::types::ImageOperation::Develop {
            backend: "LibRaw".into(),
        });
    facts
        .processing
        .push(crate::types::ImageOperation::ColorConvert {
            target: "sRGB".into(),
        });
    facts.display_dimensions = developed;
    facts.detail.sampled_dimensions = developed;
    if max_size.is_some() {
        facts.detail.sampling = crate::types::Sampling::Reduced;
    }
    let image = match max_size {
        Some(size) => fit(image, size),
        None => image,
    };
    facts.resize(crate::types::DisplayDimensions(
        (image.width(), image.height()).into(),
    ));
    facts.encoded_dimensions = crate::types::EncodedDimensions(facts.display_dimensions.0);
    Ok(crate::media_source::DecodedImage { image, facts })
}

fn unpack_thumbnail(path: &Path, target: u32, mut unpack: impl FnMut(bool) -> c_int) -> c_int {
    // Preview and Full request the largest JPEG without a bitmap fallback.
    if target == 0 {
        return unpack(true);
    }
    // CR2's 16-bit IFD2 bitmap can look large enough but LibRaw interprets
    // it as a Kodak thumbnail. Prefer the camera JPEG when available.
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cr2"))
    {
        let status = unpack(true);
        // Retry only a missing candidate, never a failed decoder.
        if status != LIBRAW_NO_THUMBNAIL {
            return status;
        }
    }
    unpack(false)
}

fn embedded_preview(
    path: &Path,
    max_size: u32,
    raw: &Processor<'_>,
    bytes: &[u8],
) -> Result<(ProcessedImage, crate::types::DisplayDimensions), String> {
    let reference = crate::types::DisplayDimensions(raw.dimensions()?);
    embedded::resolve_unknown_dimensions(path, raw, bytes);
    check(unpack_thumbnail(path, max_size, |jpeg_only| {
        // SAFETY: raw owns the processor and the input lives through both attempts.
        unsafe { oxy_libraw_unpack_sized_thumb(raw.inner, max_size, jpeg_only) }
    }))?;
    Ok((ProcessedImage::thumbnail(raw)?, reference))
}

extern "C" fn development_cancelled(
    context: *mut c_void,
    _stage: c_int,
    _iteration: c_int,
    _expected: c_int,
) -> c_int {
    // LibRaw invokes this synchronously; the borrowed token outlives Processor.
    let cancellation = unsafe { &*context.cast::<crate::control::CancellationToken>() };
    c_int::from(cancellation.is_cancelled())
}

fn developed_preview(
    path: &Path,
    full: bool,
    cancellation: &crate::control::CancellationToken,
) -> Result<(DynamicImage, crate::types::DisplayDimensions), String> {
    if cancellation.is_cancelled() {
        return Err("RAW development cancelled".into());
    }
    let input = crate::media_input::MediaInput::open(path).map_err(|e| e.to_string())?;
    let mut raw = Processor::open_cancellable(input.bytes(), Some(cancellation), full)?;
    raw.configure_development(full);
    check(unsafe { libraw_unpack(raw.inner) })?;
    check(unsafe { libraw_dcraw_process(raw.inner) })?;
    let image = ProcessedImage::developed(&raw)?;
    let image = image.decode()?;
    // adjust_sizes_info_only advances LibRaw's processing state and cannot run
    // on the instance that will subsequently unpack/develop sensor data.
    let reference = if full {
        crate::types::DisplayDimensions((image.width(), image.height()).into())
    } else {
        crate::types::DisplayDimensions(buffer_dimensions(input.bytes())?)
    };
    Ok((image, reference))
}

fn fit(image: DynamicImage, max_size: u32) -> DynamicImage {
    if image.width() <= max_size && image.height() <= max_size {
        image
    } else {
        image.resize(max_size, max_size, FilterType::Triangle)
    }
}

struct Processor<'c> {
    inner: *mut LibRawData,
    _borrow: std::marker::PhantomData<&'c ()>,
}

impl<'c> Processor<'c> {
    fn configure_development(&mut self, full: bool) {
        // SAFETY: the processor owns this initialized handle exclusively.
        unsafe {
            if full {
                oxy_libraw_configure_full(self.inner);
            } else {
                oxy_libraw_configure_preview(self.inner);
            }
        }
    }

    fn dimensions(&self) -> Result<crate::ImageDimensions, String> {
        check(unsafe { libraw_adjust_sizes_info_only(self.inner) })?;
        let width = unsafe { libraw_get_iwidth(self.inner) };
        let height = unsafe { libraw_get_iheight(self.inner) };
        if width <= 0 || height <= 0 {
            return Err(format!("invalid dimensions {width}x{height}"));
        }
        Ok(crate::ImageDimensions {
            width: width as u32,
            height: height as u32,
        })
    }

    fn new(full: bool) -> Result<Self, String> {
        let init = if full {
            oxy_libraw_init_full
        } else {
            libraw_init
        };
        // SAFETY: both constructors allocate a LibRaw processor owned by
        // this handle. libraw_close uses its virtual destructor.
        let inner = unsafe { init(LIBRAW_OPTIONS_NO_DATAERR_CALLBACK) };
        if inner.is_null() {
            return Err("initialization failed".into());
        }
        Ok(Self {
            inner,
            _borrow: std::marker::PhantomData,
        })
    }

    fn open_buffer(bytes: &'c [u8]) -> Result<Self, String> {
        Self::open_cancellable(bytes, None, false)
    }

    fn open_cancellable(
        bytes: &'c [u8],
        cancellation: Option<&'c crate::control::CancellationToken>,
        full: bool,
    ) -> Result<Self, String> {
        let processor = Self::new(full)?;
        if let Some(cancellation) = cancellation {
            // LibRaw only invokes this callback synchronously during operations.
            // Callers keep the borrowed token alive through Processor::drop.
            unsafe {
                libraw_set_progress_handler(
                    processor.inner,
                    development_cancelled,
                    std::ptr::from_ref(cancellation).cast_mut().cast(),
                );
            }
        }
        // The mapping and cancellation token outlive the native processor.
        check(unsafe { libraw_open_buffer(processor.inner, bytes.as_ptr().cast(), bytes.len()) })?;
        Ok(processor)
    }
}

impl Drop for Processor<'_> {
    fn drop(&mut self) {
        unsafe { libraw_close(self.inner) };
    }
}

struct ProcessedImage {
    inner: *mut LibRawProcessedImage,
}

impl ProcessedImage {
    fn thumbnail(raw: &Processor<'_>) -> Result<Self, String> {
        Self::make(|error| unsafe { libraw_dcraw_make_mem_thumb(raw.inner, error) })
    }

    fn developed(raw: &Processor<'_>) -> Result<Self, String> {
        Self::make(|error| unsafe { libraw_dcraw_make_mem_image(raw.inner, error) })
    }

    fn make(make: impl FnOnce(*mut c_int) -> *mut LibRawProcessedImage) -> Result<Self, String> {
        let mut error = LIBRAW_SUCCESS;
        let inner = make(&mut error);
        check(error)?;
        if inner.is_null() {
            return Err("LibRaw returned an empty image".into());
        }
        Ok(Self { inner })
    }

    fn decode(&self) -> Result<DynamicImage, String> {
        let image = unsafe { &*self.inner };
        let data = self.data();
        match self.image_type() {
            LIBRAW_IMAGE_JPEG => decode_jpeg(data),
            LIBRAW_IMAGE_BITMAP => decode_bitmap(image, data),
            image_type => Err(format!("unsupported LibRaw image type {image_type}")),
        }
    }

    fn image_type(&self) -> c_int {
        unsafe { (*self.inner).image_type }
    }

    fn data(&self) -> &[u8] {
        let image = unsafe { &*self.inner };
        unsafe { slice::from_raw_parts(image.data.as_ptr(), image.data_size as usize) }
    }
}

impl Drop for ProcessedImage {
    fn drop(&mut self) {
        unsafe { libraw_dcraw_clear_mem(self.inner) };
    }
}

fn decode_jpeg(data: &[u8]) -> Result<DynamicImage, String> {
    let reader = ImageReader::with_format(Cursor::new(data), ImageFormat::Jpeg);
    let mut decoder = reader.into_decoder().map_err(|error| error.to_string())?;
    let orientation = decoder.orientation().map_err(|error| error.to_string())?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(|error| error.to_string())?;
    image.apply_orientation(orientation);
    Ok(image)
}

fn decode_bitmap(image: &LibRawProcessedImage, data: &[u8]) -> Result<DynamicImage, String> {
    if image.bits != 8 {
        return Err(format!("unsupported bitmap bit depth {}", image.bits));
    }
    match image.colors {
        3 => RgbImage::from_raw(image.width.into(), image.height.into(), data.to_vec())
            .map(DynamicImage::ImageRgb8)
            .ok_or_else(|| "invalid RGB bitmap length".into()),
        4 => RgbaImage::from_raw(image.width.into(), image.height.into(), data.to_vec())
            .map(DynamicImage::ImageRgba8)
            .ok_or_else(|| "invalid RGBA bitmap length".into()),
        colors => Err(format!("unsupported bitmap channel count {colors}")),
    }
}

fn check(code: c_int) -> Result<(), String> {
    if code == LIBRAW_SUCCESS {
        return Ok(());
    }
    let message = unsafe {
        let pointer = libraw_strerror(code);
        (!pointer.is_null()).then(|| CStr::from_ptr(pointer).to_string_lossy().into_owned())
    }
    .unwrap_or_else(|| "unknown error".into());
    Err(format!("{message} ({code})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arw_fallback_requires_an_explicit_tiff_color_declaration() {
        // One ExifIFD pointer at offset 8, then one SHORT ColorSpace at 26.
        let mut data = b"II*\0\x08\0\0\0\x01\0".to_vec();
        data.extend_from_slice(&[0x69, 0x87, 4, 0, 1, 0, 0, 0, 26, 0, 0, 0, 0, 0, 0, 0]);
        data.extend_from_slice(&[1, 0, 1, 0xa0, 3, 0, 1, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0]);
        let path = Path::new("photo.ArW");
        assert!(parent_adobe_rgb(path, &data, None));
        for file in ["photo.DNG", "photo.CR3", "photo.ARQ", "photo"] {
            assert!(!parent_adobe_rgb(Path::new(file), &data, None));
        }
        for space in [1, u16::MAX] {
            data[36..38].copy_from_slice(&space.to_le_bytes());
            assert!(!parent_adobe_rgb(path, &data, None));
        }
        assert!(!parent_adobe_rgb(path, &data[..36], None));
    }

    #[test]
    #[ignore = "requires local Sony ARW and Canon CR3 camera fixtures"]
    fn embedded_adobe_rgb_respects_parent_camera_color_and_hdr() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for (file, adobe) in [
            ("6231.ARW", true),
            ("4915.ARW", false),
            ("5869.CR3", true),
            ("3382.CR3", false),
            ("AJKC0638.CR3", false),
        ] {
            let path = folder.join(file);
            let input = crate::media_input::MediaInput::open(&path).unwrap();
            let raw = Processor::open_buffer(input.bytes()).unwrap();
            assert_eq!(
                parent_adobe_rgb(&path, input.bytes(), Some(&raw)),
                adobe,
                "{file}"
            );
            if file.ends_with(".ARW") {
                assert_eq!(
                    parent_adobe_rgb(&path, input.bytes(), None),
                    adobe,
                    "{file}"
                );
            }
            if adobe {
                let (Preview::EmbeddedJpeg(bytes), _) = embedded(&path, 0).unwrap() else {
                    panic!("missing JPEG for {file}");
                };
                let mut decoder =
                    image::codecs::jpeg::JpegDecoder::new(Cursor::new(bytes)).unwrap();
                assert!(decoder.icc_profile().unwrap().is_some(), "{file}");
            }
        }
    }

    #[test]
    fn cr2_prefers_camera_jpeg_but_keeps_bitmap_only_thumbnails() {
        for (file, target, jpeg_status, expected) in [
            ("a.CR2", 512, LIBRAW_SUCCESS, &[true][..]),
            ("b.cr2", 512, LIBRAW_NO_THUMBNAIL, &[true, false]),
            ("c.NEF", 512, LIBRAW_SUCCESS, &[false]),
            ("d.CR2", 0, LIBRAW_NO_THUMBNAIL, &[true]),
            ("e.CR2", 512, -100001, &[true]),
        ] {
            let mut attempts = Vec::new();
            let result = unpack_thumbnail(Path::new(file), target, |jpeg_only| {
                attempts.push(jpeg_only);
                if jpeg_only {
                    jpeg_status
                } else {
                    LIBRAW_SUCCESS
                }
            });
            assert_eq!(attempts, expected, "{file}");
            assert_eq!(
                result,
                if expected == [true] {
                    jpeg_status
                } else {
                    LIBRAW_SUCCESS
                }
            );
        }
    }

    unsafe extern "C" {
        fn oxy_libraw_check_development(
            raw: *const LibRawData,
            full: bool,
            power: f64,
            slope: f64,
        ) -> bool;
        fn oxy_libraw_check_vng(
            pixels: *mut [u16; 4],
            width: u16,
            height: u16,
            filters: u32,
            reference: i32,
        ) -> i32;
    }

    #[test]
    fn preview_and_full_development_use_srgb_and_preserve_camera_white_balance() {
        for full in [false, true] {
            let mut raw = Processor::new(full).unwrap();
            raw.configure_development(full);
            // SAFETY: the synchronous check only reads the live processor's parameters.
            let matches =
                unsafe { oxy_libraw_check_development(raw.inner, full, 1.0 / 2.4, 12.92) };
            assert!(matches, "unexpected LibRaw configuration for full={full}");
        }
    }

    #[test]
    fn four_channel_bayer_matches_libraw_across_bands_and_at_borders() {
        let check = |pixels: &mut [[u16; 4]], w: u16, h: u16, filters, reference| {
            assert_eq!(pixels.len(), usize::from(w) * usize::from(h));
            // SAFETY: the aligned slice covers every pixel. Both synchronous
            // processors release their borrow before returning.
            unsafe { oxy_libraw_check_vng(pixels.as_mut_ptr(), w, h, filters, reference) }
        };
        for (w, h) in [(8u16, 8u16), (61, 261), (82, 519)] {
            for layout in [0xe4u32, 0x1b, 0xb4, 0x4b] {
                let mut seed = 0x3967_218c_u32;
                let mut pixels = vec![[0u16; 4]; usize::from(w) * usize::from(h)];
                for row in pixels.chunks_mut(usize::from(w)).skip(8) {
                    for pixel in row {
                        for channel in pixel {
                            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                            *channel = (seed >> 16) as u16;
                        }
                    }
                }
                let filters = layout * 0x01010101;
                let mut reference = pixels.clone();
                assert_eq!(check(&mut reference, w, h, filters, 1), 1);
                assert_eq!(check(&mut pixels, w, h, filters, 0), 1);
                assert_eq!(pixels, reference);
            }
        }
        for filters in [0, 9, 0x94949494, 0xe4e41be4] {
            let mut pixels = [[42; 4]; 64];
            assert_eq!(check(&mut pixels, 8, 8, filters, 0), 0);
            assert_eq!(pixels, [[42; 4]; 64]);
        }
    }

    #[test]
    #[ignore = "requires OXY_RAW_FIXTURE for full sensor development"]
    fn full_sensor_and_jpeg_match_the_reference_pipeline() {
        let path = std::path::PathBuf::from(std::env::var_os("OXY_RAW_FIXTURE").unwrap());
        let input = crate::media_input::MediaInput::open(&path).unwrap();
        let reference = {
            let raw = Processor::open_buffer(input.bytes()).unwrap();
            // SAFETY: this processor owns the borrowed mapping until the
            // synchronous reference development completes.
            unsafe {
                oxy_libraw_configure_full(raw.inner);
                check(libraw_unpack(raw.inner)).unwrap();
                check(libraw_dcraw_process(raw.inner)).unwrap();
            }
            ProcessedImage::developed(&raw).unwrap().decode().unwrap()
        };
        let current = developed(&path, None, &Default::default()).unwrap().image;
        assert_eq!(current.color(), reference.color());
        assert_eq!(current.as_bytes().len(), reference.as_bytes().len());
        assert!(current.as_bytes() == reference.as_bytes());
        let mut previous = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut previous, 95)
            .encode_image(&reference)
            .unwrap();
        drop(reference);
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("developed.jpg");
        crate::cache::write_jpeg_atomically(
            &current,
            &out,
            95,
            crate::presentation::RAW_DEVELOPED_JPEG,
        )
        .unwrap();
        drop(current);
        let before = image::load_from_memory(&previous).unwrap().into_rgb8();
        let after = image::open(&out).unwrap().into_rgb8();
        assert_eq!(before.dimensions(), after.dimensions());
        let mut sums = [0_u64; 3];
        for (a, b) in before.pixels().zip(after.pixels()) {
            for (i, sum) in sums.iter_mut().enumerate() {
                *sum += u64::from(a[i].abs_diff(b[i]));
            }
        }
        let means = sums.map(|sum| sum as f64 / before.pixels().len() as f64);
        println!("Developed sensor pixels identical, JPEG mean absolute RGB delta {means:?}");
        assert!(means.iter().all(|&mean| mean <= 3.));
    }

    #[test]
    fn progress_callback_observes_cancellation_and_prevents_new_development() {
        let token = crate::control::CancellationToken::default();
        let context = std::ptr::from_ref(&token).cast_mut().cast();
        assert_eq!(development_cancelled(context, 0, 0, 1), 0);
        token.cancel();
        assert_eq!(development_cancelled(context, 0, 0, 1), 1);
        assert_eq!(
            developed(Path::new("does-not-exist.arw"), None, &token).unwrap_err(),
            "RAW development cancelled"
        );
    }
}
