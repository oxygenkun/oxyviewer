//! DCF option files can identify Adobe RGB in EXIF without carrying an ICC.
//! Keep the encoded samples intact. The ordinary profile transform runs once,
//! after the requested region has been decoded and resized.
use super::{Header, probe};
use crate::MediaError;
use lcms2::{CIExyY, CIExyYTRIPLE, Profile, ToneCurve};
use std::io::Cursor;

// Adobe RGB (1998), D65. Generate the matrix/TRC profile locally so that
// decoding doesn't depend on a platform-specific ICC file.
fn make_adobe_rgb() -> Result<Vec<u8>, MediaError> {
    let xy = |x, y| CIExyY { x, y, Y: 1.0 };
    let primaries = CIExyYTRIPLE {
        Red: xy(0.6400, 0.3300),
        Green: xy(0.2100, 0.7100),
        Blue: xy(0.1500, 0.0600),
    };
    let curve = ToneCurve::new(563.0 / 256.0);
    let mut bytes = Profile::new_rgb(&xy(0.3127, 0.3290), &primaries, &[&curve; 3])
        .and_then(|profile| profile.icc())
        .map_err(|error| MediaError::Color(error.to_string()))?;
    // The cache identifies extracted JPEGs by content. Use a fixed ICC
    // creation date (2000-01-01 UTC) for this generated profile so the
    // same camera bytes retain their identity across processes.
    bytes[24..36].copy_from_slice(&[7, 208, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0]);
    Ok(bytes)
}

pub(crate) fn adobe_rgb() -> Result<&'static [u8], MediaError> {
    static PROFILE: std::sync::OnceLock<Result<Vec<u8>, String>> = std::sync::OnceLock::new();
    PROFILE
        .get_or_init(|| make_adobe_rgb().map_err(|error| error.to_string()))
        .as_deref()
        .map_err(|message| MediaError::Color(message.clone()))
}

pub(crate) fn profile(
    header: &Header,
    embedded: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MediaError> {
    if embedded.is_some() {
        return Ok(embedded);
    }
    if header.has_icc {
        return Err(MediaError::Color("incomplete JPEG ICC profile".into()));
    }
    if header.exif.adobe_rgb {
        return Ok(Some(adobe_rgb()?.to_vec()));
    }
    Ok(None)
}

pub(crate) fn resolve(
    bytes: &[u8],
    embedded: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, MediaError> {
    if embedded.is_some() || !bytes.starts_with(&[0xff, 0xd8]) {
        return Ok(embedded);
    }
    let header = probe(&mut Cursor::new(bytes), bytes.len() as u64, || false)?;
    profile(&header, None)
}

/// The RAW parent is unavailable once the extracted JPEG enters the cache.
/// Carry its color declaration in APP2, preserving any JPEG-local declaration.
pub(crate) fn inherit_adobe_rgb(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let header =
        probe(&mut Cursor::new(bytes), bytes.len() as u64, || false).map_err(|e| e.to_string())?;
    if !header.complete
        || header.has_icc
        || header.exif.srgb
        || header.exif.adobe_rgb
        || header.has_edit_metadata
    {
        return Ok(bytes.to_vec());
    }
    let profile = adobe_rgb().map_err(|e| e.to_string())?;
    with_icc(bytes, profile)
}

/// Attach a single APP2 segment to an already qualified, untagged JPEG.
pub(crate) fn with_icc(bytes: &[u8], profile: &[u8]) -> Result<Vec<u8>, String> {
    let payload = bytes
        .strip_prefix(&[0xff, 0xd8])
        .ok_or("missing JPEG SOI")?;
    let length = u16::try_from(profile.len() + 16).map_err(|_| "JPEG ICC profile too large")?;
    let mut out = Vec::with_capacity(bytes.len() + usize::from(length) + 2);
    out.extend_from_slice(&[0xff, 0xd8, 0xff, 0xe2]);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(b"ICC_PROFILE\0\x01\x01");
    out.extend_from_slice(profile);
    out.extend_from_slice(payload);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{
        ImageDecoder, ImageEncoder,
        codecs::jpeg::{JpegDecoder, JpegEncoder},
    };

    fn jpeg(icc: Option<Vec<u8>>) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 100);
        if let Some(icc) = icc {
            encoder.set_icc_profile(icc).unwrap();
        }
        encoder
            .encode(&[128, 192, 64], 1, 1, image::ExtendedColorType::Rgb8)
            .unwrap();
        bytes
    }

    #[test]
    fn raw_parent_color_survives_extraction_without_reencoding() {
        let original = jpeg(None);
        let tagged = inherit_adobe_rgb(&original).unwrap();
        assert!(tagged.ends_with(&original[2..]));
        let icc = JpegDecoder::new(Cursor::new(&tagged))
            .unwrap()
            .icc_profile()
            .unwrap()
            .unwrap();
        assert_eq!(&icc[24..30], &[7, 208, 0, 1, 0, 1]);
        assert_eq!(&icc[84..100], &[0; 16]); // no stale ICC profile ID
        let profile = Profile::new_icc(&icc).unwrap();
        let mut pixel = [[128, 192, 64]];
        let transform = lcms2::Transform::<[u8; 3], [u8; 3]>::new(
            &profile,
            lcms2::PixelFormat::RGB_8,
            &Profile::new_srgb(),
            lcms2::PixelFormat::RGB_8,
            lcms2::Intent::RelativeColorimetric,
        )
        .unwrap();
        transform.transform_in_place(&mut pixel);
        // Reference from the system AdobeRGB1998 and sRGB profiles.
        for (actual, expected) in pixel[0].into_iter().zip([86, 193, 46]) {
            assert!(actual.abs_diff(expected) <= 2, "{pixel:?}");
        }
        assert_eq!(inherit_adobe_rgb(&tagged).unwrap(), tagged);
        let srgb = jpeg(Some(Profile::new_srgb().icc().unwrap()));
        assert_eq!(inherit_adobe_rgb(&srgb).unwrap(), srgb);
    }

    #[test]
    fn incomplete_icc_is_not_replaced_by_a_dcf_profile() {
        let mut header = Header::default();
        header.exif.adobe_rgb = true;
        assert!(profile(&header, None).unwrap().is_some());
        header.has_icc = true;
        assert!(profile(&header, None).is_err());
        assert_eq!(profile(&header, Some(vec![42])).unwrap(), Some(vec![42]));
    }
}
