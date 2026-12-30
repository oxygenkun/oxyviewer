//! RAW full frames, independently qualified from the HEIF WIC adapter.
use super::{ComApartment, factory, native_error, wic_error, wic_stage_error, wide_path};
use crate::control::CancellationToken;
use crate::types::{
    DisplayDimensions, EncodedDimensions, ImageOperation, ImageOrigin, RawSystemCodec,
};
use crate::{MediaError, media_source::DecodedImage};
use image::{DynamicImage, RgbImage, metadata::Orientation};
use std::{path::Path, ptr};
use windows::{
    Win32::{
        Foundation::GENERIC_READ,
        Graphics::Imaging::{
            GUID_WICPixelFormat24bppRGB, IWICBitmapCodecInfo, IWICBitmapDecoderInfo,
            IWICBitmapFrameDecode, IWICDevelopRaw, IWICMetadataQueryReader, WICAsShotParameterSet,
            WICComponentEnumerateRefresh, WICDecodeMetadataCacheOnDemand, WICDecoder,
            WICRawRenderModeBestQuality,
        },
        System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear, PropVariantToUInt32},
    },
    core::{GUID, Interface, PCWSTR, w},
};

const MICROSOFT_RAW: GUID = GUID::from_u128(0x41945702_8302_44a6_9445_ac98e8afa086);

fn codec_string(
    read: impl Fn(&mut [u16], *mut u32) -> windows::core::Result<()>,
) -> Result<String, MediaError> {
    // Some installed codecs reject a non-null empty buffer during the usual
    // size query. A bounded writable buffer works across those implementations.
    let mut length = 0;
    let mut value = vec![0; 65_536];
    read(&mut value, &mut length).map_err(wic_error)?;
    if length as usize > value.len() {
        return Err(native_error("codec string exceeds limit"));
    }
    value.truncate(length as usize);
    Ok(String::from_utf16_lossy(&value)
        .trim_end_matches('\0')
        .to_owned())
}

pub(crate) fn codecs() -> Result<Vec<RawSystemCodec>, MediaError> {
    let _apartment = ComApartment::enter();
    let factory = factory()?;
    // COM objects stay on this worker and are released before the apartment.
    let enumerator = unsafe {
        factory
            .CreateComponentEnumerator(WICDecoder.0 as u32, WICComponentEnumerateRefresh.0 as u32)
    }
    .map_err(wic_error)?;
    let mut codecs = Vec::new();
    loop {
        let mut items = [None];
        let mut fetched = 0;
        unsafe { enumerator.Next(&mut items, Some(&mut fetched)) }
            .ok()
            .map_err(wic_error)?;
        if fetched == 0 {
            break;
        }
        let Some(codec) = items[0]
            .as_ref()
            .and_then(|item| item.cast::<IWICBitmapCodecInfo>().ok())
        else {
            continue;
        };
        let extensions =
            codec_string(|buffer, count| unsafe { codec.GetFileExtensions(buffer, count) })?;
        if !extensions.split(',').any(|extension| {
            matches!(
                extension.trim().to_ascii_lowercase().as_str(),
                ".arw"
                    | ".cr2"
                    | ".cr3"
                    | ".nef"
                    | ".nrw"
                    | ".dng"
                    | ".raf"
                    | ".rw2"
                    | ".orf"
                    | ".pef"
                    | ".srw"
            )
        }) {
            continue;
        }
        // Registration can outlive an installation or be visible from a context
        // that cannot activate the package. Probe activation without decoding a file.
        let Ok(decoder_info) = codec.cast::<IWICBitmapDecoderInfo>() else {
            continue;
        };
        if unsafe { decoder_info.CreateInstance() }.is_err() {
            continue;
        }
        codecs.push(RawSystemCodec {
            name: codec_string(|buffer, count| unsafe { codec.GetFriendlyName(buffer, count) })?,
            decoder_id: format!("{:?}", unsafe { codec.GetCLSID() }.map_err(wic_error)?),
            version: codec_string(|buffer, count| unsafe { codec.GetVersion(buffer, count) })?,
            extensions,
        });
    }
    Ok(codecs)
}

fn metadata(reader: Option<&IWICMetadataQueryReader>, query: PCWSTR) -> Option<u32> {
    let reader = reader?;
    let mut value = PROPVARIANT::default();
    let result = unsafe { reader.GetMetadataByName(query, &mut value) }
        .and_then(|()| unsafe { PropVariantToUInt32(&value) })
        .ok();
    let _ = unsafe { PropVariantClear(&mut value) };
    result
}

fn require_microsoft_srgb(color_space: Option<u32>) -> Result<(), MediaError> {
    if color_space != Some(1) {
        return Err(MediaError::Color(
            "system RAW frame has no verified sRGB output; using built-in development".into(),
        ));
    }
    Ok(())
}

struct RawFrame {
    frame: IWICBitmapFrameDecode,
    width: u32,
    height: u32,
    orientation: Orientation,
}

impl RawFrame {
    fn display(&self) -> DisplayDimensions {
        EncodedDimensions((self.width, self.height).into()).to_display(self.orientation.to_exif())
    }
}

fn open(path: &Path) -> Result<RawFrame, MediaError> {
    let factory = factory()?;
    let path = wide_path(path);
    let decoder = unsafe {
        factory.CreateDecoderFromFilename(
            PCWSTR(path.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )
    }
    .map_err(|error| wic_stage_error("open RAW full decoder", error))?;
    let info = unsafe { decoder.GetDecoderInfo() }.map_err(wic_error)?;
    let id = unsafe { info.GetCLSID() }.map_err(wic_error)?;
    let frame = unsafe { decoder.GetFrame(0) }.map_err(wic_error)?;
    if id != MICROSOFT_RAW {
        // Unknown generic frame decoders may return embedded JPEGs. Require the
        // RAW development interface instead of inferring native detail from size.
        let raw = frame
            .cast::<IWICDevelopRaw>()
            .map_err(|error| wic_stage_error("qualify RAW development interface", error))?;
        unsafe { raw.LoadParameterSet(WICAsShotParameterSet) }.map_err(wic_error)?;
        unsafe { raw.SetRenderMode(WICRawRenderModeBestQuality) }.map_err(wic_error)?;
        let srgb = unsafe { factory.CreateColorContext() }.map_err(wic_error)?;
        unsafe { srgb.InitializeFromExifColorSpace(1) }.map_err(wic_error)?;
        unsafe { raw.SetDestinationColorContext(&srgb) }.map_err(wic_error)?;
    }
    // Query the actual codec frame once. A camera tag from a separate
    // parser cannot certify the color space produced by this decoder.
    let reader = unsafe { frame.GetMetadataQueryReader() }.ok();
    if id == MICROSOFT_RAW {
        require_microsoft_srgb(metadata(reader.as_ref(), w!("/ifd/exif/{ushort=40961}")))?;
    }
    let mut width = 0;
    let mut height = 0;
    unsafe { frame.GetSize(&mut width, &mut height) }.map_err(wic_error)?;
    let orientation = metadata(reader.as_ref(), w!("/ifd/{ushort=274}"))
        .and_then(|value| u8::try_from(value).ok())
        .and_then(Orientation::from_exif)
        .ok_or_else(|| native_error("RAW display orientation is unavailable"))?;
    if width == 0 || height == 0 {
        return Err(native_error("RAW frame is empty"));
    }
    Ok(RawFrame {
        frame,
        width,
        height,
        orientation,
    })
}

pub(crate) fn dimensions(path: &Path) -> Result<crate::ImageDimensions, MediaError> {
    let _apartment = ComApartment::enter();
    Ok(open(path)?.display().0)
}

fn rgb_layout(format: GUID, width: u32, height: u32) -> Result<(u32, usize), MediaError> {
    if format != GUID_WICPixelFormat24bppRGB {
        return Err(native_error(
            "system RAW full requires a qualified RGB24 frame",
        ));
    }
    let stride = width
        .checked_mul(3)
        .ok_or_else(|| native_error("RAW stride overflow"))?;
    let bytes = (stride as usize)
        .checked_mul(height as usize)
        .filter(|size| *size <= 1024 * 1024 * 1024)
        .ok_or_else(|| native_error("RAW frame exceeds pixel memory budget"))?;
    Ok((stride, bytes))
}

pub(crate) fn decode(
    path: &Path,
    cancellation: &CancellationToken,
    keep_for_waiter: &dyn Fn() -> bool,
) -> Result<DecodedImage, MediaError> {
    if cancellation.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    let _apartment = ComApartment::enter();
    let opened = open(path)?;
    if cancellation.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    let display = opened.display();
    let RawFrame {
        frame,
        width,
        height,
        orientation,
    } = opened;
    let format = unsafe { frame.GetPixelFormat() }.map_err(wic_error)?;
    let (stride, bytes) = rgb_layout(format, width, height)?;
    // Only an otherwise viable frame needs the sensor check. Revalidate the
    // mapping and reuse this selection's successful LibRaw dimensions probe.
    if let Ok(input) = crate::media_input::MediaInput::open(path)
        && let Ok(reference) = input.raw_dimensions()
        && !native_extent_matches(display.0, reference)
    {
        return Err(native_error(
            "system RAW frame does not cover native sensor detail",
        ));
    }
    if cancellation.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    let mut pixels = Vec::new();
    pixels
        .try_reserve_exact(bytes)
        .map_err(|error| native_error(error.to_string()))?;
    pixels.resize(bytes, 0);
    if cancellation.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    // WIC has no reliable cancellation API. A matching waiter may use
    // completed pixels, but may never start CopyPixels for a cancelled job.
    #[cfg(test)]
    cancellation
        .wic_copy_started
        .store(true, std::sync::atomic::Ordering::Release);
    unsafe { frame.CopyPixels(ptr::null(), stride, &mut pixels) }.map_err(wic_error)?;
    if cancellation.is_cancelled() && !keep_for_waiter() {
        return Err(MediaError::Cancelled);
    }
    let mut image = DynamicImage::ImageRgb8(
        RgbImage::from_raw(width, height, pixels)
            .ok_or_else(|| native_error("invalid RAW pixel extent"))?,
    );
    image.apply_orientation(orientation);
    if cancellation.is_cancelled() && !keep_for_waiter() {
        return Err(MediaError::Cancelled);
    }
    let actual = DisplayDimensions((image.width(), image.height()).into());
    let mut facts = crate::media_source::source_facts(
        ImageOrigin::RawSensor,
        "raw-sensor".into(),
        EncodedDimensions(actual.0),
        1,
        actual,
    );
    facts.source.encoded_dimensions = None;
    facts.processing.push(ImageOperation::Develop {
        backend: "Windows WIC RAW".into(),
    });
    facts.processing.push(ImageOperation::ColorConvert {
        target: "sRGB".into(),
    });
    if orientation.to_exif() != 1 {
        facts.processing.push(ImageOperation::Orient {
            exif: orientation.to_exif(),
        });
    }
    Ok(DecodedImage { image, facts })
}

fn native_extent_matches(
    actual: crate::ImageDimensions,
    reference: crate::ImageDimensions,
) -> bool {
    let actual = (
        actual.width.max(actual.height),
        actual.width.min(actual.height),
    );
    let reference = (
        reference.width.max(reference.height),
        reference.width.min(reference.height),
    );
    // Allow small active-area differences, never a bounded preview or upscaled frame.
    [(actual.0, reference.0), (actual.1, reference.1)]
        .into_iter()
        .all(|(a, b)| {
            u64::from(a) * 100 >= u64::from(b) * 98 && u64::from(a) * 98 <= u64::from(b) * 100
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn microsoft_frame_requires_explicit_srgb() {
        assert!(require_microsoft_srgb(Some(1)).is_ok());
        for color in [None, Some(0), Some(2), Some(0xffff)] {
            assert!(matches!(
                require_microsoft_srgb(color),
                Err(MediaError::Color(_))
            ));
        }
    }

    #[test]
    fn rejects_unsupported_formats_and_oversized_frames_before_sensor_probe() {
        let rgb = GUID_WICPixelFormat24bppRGB;
        assert_eq!(rgb_layout(rgb, 4008, 6008).unwrap(), (12024, 12024 * 6008));
        assert!(rgb_layout(GUID::from_u128(0), 4008, 6008).is_err());
        assert!(rgb_layout(rgb, u32::MAX, 1).is_err());
        assert!(rgb_layout(rgb, 20000, 20000).is_err());
    }

    #[test]
    fn rejects_preview_or_upscaled_extents_but_accepts_rotation_and_active_area() {
        let reference = (4688, 7028).into();
        assert!(native_extent_matches((7028, 4688).into(), reference));
        assert!(native_extent_matches((7008, 4672).into(), reference));
        assert!(!native_extent_matches((4096, 2731).into(), reference));
        assert!(!native_extent_matches((14056, 9376).into(), reference));
    }
    #[test]
    fn cancellation_precedes_file_and_codec_access() {
        let token = CancellationToken::default();
        token.cancel();
        assert!(matches!(
            decode(Path::new("missing.arw"), &token, &|| true),
            Err(MediaError::Cancelled)
        ));
    }

    #[test]
    #[ignore = "requires cameras/2043.ARW and Windows WIC RAW"]
    fn cancelled_wic_copy_without_a_waiter_discards_the_frame() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/2043.ARW")
            .canonicalize()
            .unwrap();
        let token = CancellationToken::default();
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| decode(&path, &token, &|| false));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !token
                .wic_copy_started
                .load(std::sync::atomic::Ordering::Acquire)
            {
                assert!(!worker.is_finished() && std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            token.cancel();
            assert!(matches!(worker.join().unwrap(), Err(MediaError::Cancelled)));
        });
    }
}
