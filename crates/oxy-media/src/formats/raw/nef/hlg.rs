//! The NEF HLG preview uses Annex B HEVC. Preserve its codec configuration,
//! range and picture data. The RAW pipeline applies EXIF orientation once.

use crate::{
    MediaError,
    formats::heif::{
        hlg::{self, Range, nal},
        single,
    },
};
use oxy_metadata_parser::nikon_hlg::{self, Frame};

pub(crate) fn decode(
    data: &[u8],
    cancelled: impl Fn() -> bool,
) -> Result<image::DynamicImage, MediaError> {
    let frame = nikon_hlg::probe(data).ok_or(MediaError::UnqualifiedFrameRepresentation)?;
    let bytes = wrap(&frame).ok_or(MediaError::UnqualifiedFrameRepresentation)?;
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    #[cfg(target_os = "macos")]
    return crate::backends::apple_image_io::decode_heif_bytes(&bytes, (frame.width, frame.height));
    #[cfg(windows)]
    crate::backends::ffmpeg_heif::hdr::decode_nikon_hlg(&bytes, &cancelled)
}

fn wrap(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let mut rest = frame.hevc;
    let vps = nal(&mut rest, 32)?;
    let sps = nal(&mut rest, 33)?;
    let pps = nal(&mut rest, 34)?;
    let config = single::configuration(vps, sps, pps)?;
    let size = (frame.width, frame.height);
    if hlg::dimensions(sps, Range::Full)?.0 != size.into() {
        return None;
    }

    // A single, layer-zero IDR_W_RADL, first slice, PPS 0. An additional
    // start code would indicate a second NAL or a malformed picture.
    let idr = rest.strip_prefix(hlg::START)?;
    if idr.len() < 4
        || !idr.starts_with(&[38, 1])
        || idr[2] & 0xa0 != 0xa0
        || idr.windows(3).any(|w| w == [0, 0, 1])
    {
        return None;
    }
    let mut out = single::Item {
        coded: size,
        rotation: 0,
        config: &config,
        color: b"nclx\0\x09\0\x12\0\x09\x80",
        pixels: &[0, 0, 0, 0, 3, 10, 10, 10],
    }
    .header(rest.len())?;
    out.extend(u32::try_from(idr.len()).ok()?.to_be_bytes());
    out.extend_from_slice(idr);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream() -> Vec<u8> {
        let mut bytes = Vec::new();
        // Z8 parameter sets only, followed by an artificial IDR header.
        for unit in [
            &[
                64, 1, 12, 1, 255, 255, 2, 32, 0, 0, 3, 0, 176, 16, 0, 0, 3, 0, 0, 120, 112, 36,
            ][..],
            &[
                66, 1, 1, 2, 32, 0, 0, 3, 0, 176, 16, 0, 0, 3, 0, 0, 120, 160, 3, 48, 128, 17, 7,
                60, 173, 222, 236, 132, 131, 216, 155, 132, 137, 4, 128, 64,
            ],
            &[68, 1, 192, 16, 145, 129, 216, 200],
            &[38, 1, 172, 16],
        ] {
            bytes.extend(hlg::START);
            bytes.extend(unit);
        }
        bytes
    }

    fn frame(hevc: &[u8]) -> Frame<'_> {
        Frame {
            width: 1620,
            height: 1080,
            hevc,
        }
    }

    #[test]
    #[ignore = "requires the paired Nikon Z8 NEF/HIF fixtures and packaged FFmpeg"]
    fn nikon_hlg_ffmpeg_decodes_the_active_picture() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/DSC_0090.NEF");
        let data = std::fs::read(&path).unwrap();
        let frame = nikon_hlg::probe(&data).unwrap();
        let bytes = wrap(&frame).unwrap();
        use crate::backends::ffmpeg_heif::hdr::decode_nikon_hlg;
        assert!(matches!(
            decode_nikon_hlg(&bytes, &|| true),
            Err(MediaError::Cancelled)
        ));
        let image = decode_nikon_hlg(&bytes, &|| false).unwrap();
        assert_eq!((image.width(), image.height()), (frame.width, frame.height));
        let reference = crate::backends::ffmpeg_heif::paired_preview(
            &path.with_extension("HIF"),
            "0:1",
            (1620, 1080),
        );
        let pixels = image.into_rgb8();
        assert!(
            pixels == reference,
            "NEF preview differs from the matched HIF"
        );
    }

    #[test]
    fn preserves_full_range_hlg_and_the_active_conformance_window() {
        let bytes = stream();
        let out = wrap(&frame(&bytes)).unwrap();
        assert!(out.windows(11).any(|w| w == b"nclx\0\x09\0\x12\0\x09\x80"));
        assert!(out.ends_with(&[0, 0, 0, 4, 38, 1, 172, 16]));
        let mut coded = frame(&bytes);
        coded.width = 1632;
        assert!(wrap(&coded).is_none());
        for len in 0..bytes.len() {
            assert!(wrap(&frame(&bytes[..len])).is_none());
        }
        for offset in [4, 30, 60, 62, 63, 70, 82, 84] {
            let mut bad = bytes.clone();
            bad[offset] ^= 0x80;
            assert!(wrap(&frame(&bad)).is_none(), "offset {offset}");
        }
        let mut extra = bytes;
        extra.extend([0, 0, 1, 38, 1, 172, 16]);
        assert!(wrap(&frame(&extra)).is_none());
    }
}
