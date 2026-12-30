//! Panasonic HLG Photo. Directory offsets locate the two representations.
//! The embedded JPEG is an SDR rendering, never evidence of native detail.

use super::heif::hlg::{self, Range, nal};
use crate::types::EncodedDimensions;
use std::io::Cursor;

#[cfg(any(target_os = "macos", windows, test))]
pub(crate) mod heif;

pub(crate) struct Frame<'a> {
    pub(crate) encoded: EncodedDimensions,
    pub(crate) orientation: u8,
    pub(crate) jpeg: &'a [u8],
    pub(crate) header: super::jpeg::Header,
    #[cfg(any(target_os = "macos", windows, test))]
    pub(crate) hevc: &'a [u8],
}

pub(crate) fn probe(bytes: &[u8]) -> Option<Frame<'_>> {
    let oxy_metadata_parser::hsp::Layout {
        width,
        height,
        orientation,
        jpeg,
        hevc,
    } = oxy_metadata_parser::hsp::probe(bytes)?;
    let length = jpeg.len();
    let header = super::jpeg::probe(&mut Cursor::new(jpeg), length as u64, || false).ok()?;
    if !jpeg.ends_with(&[0xff, 0xd9])
        || !header.complete
        || header.has_edit_metadata
        || header.encoded_dimensions?.0 != (1620, 1080).into()
        || header
            .exif
            .orientation
            .is_some_and(|value| value != u16::from(orientation))
    {
        return None;
    }

    let encoded = EncodedDimensions((width, height).into());
    if !(1620..=8192).contains(&encoded.0.width)
        || !(1080..=8192).contains(&encoded.0.height)
        || encoded != hlg_dimensions(hevc)?
    {
        return None;
    }
    Some(Frame {
        encoded,
        orientation,
        jpeg,
        header,
        #[cfg(any(target_os = "macos", windows, test))]
        hevc,
    })
}

fn hlg_dimensions(stream: &[u8]) -> Option<EncodedDimensions> {
    let mut prefix = &stream[..stream.len().min(4096)];
    nal(&mut prefix, 35)?; // Access unit delimiter
    nal(&mut prefix, 32)?; // VPS
    let sps = nal(&mut prefix, 33)?;
    nal(&mut prefix, 34)?; // PPS
    while prefix.starts_with(&[0, 0, 0, 1, 78, 1]) {
        nal(&mut prefix, 39)?; // Prefix SEI
    }
    // First IDR slice, layer zero.
    if !prefix.starts_with(&[0, 0, 0, 1, 40, 1]) || prefix.get(6)? & 0x80 == 0 {
        return None;
    }
    sps_dimensions(sps)
}

fn sps_dimensions(sps: &[u8]) -> Option<EncodedDimensions> {
    hlg::dimensions(sps, Range::Limited)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_truncated_headers_and_ordinary_tiffs() {
        for bytes in [
            b"II*\0\x08\0\0\0\xff\xff".as_slice(),
            b"MM\0*",
            b"II*\0\xff\xff\xff\xff",
        ] {
            assert!(probe(bytes).is_none());
        }
    }

    #[test]
    fn hevc_sps_requires_the_hlg_signal_and_complete_sizes() {
        // S5 sequence parameter header through its VUI colour description.
        let mut sps = [
            66, 1, 1, 34, 32, 0, 0, 3, 0, 144, 16, 0, 0, 3, 0, 0, 180, 160, 0, 187, 8, 0, 250, 19,
            101, 123, 180, 163, 50, 170, 192, 90, 132, 137, 4, 219,
        ];
        assert_eq!(sps_dimensions(&sps).unwrap().0, (5984, 4000).into());
        for length in 0..sps.len() {
            assert!(sps_dimensions(&sps[..length]).is_none());
        }
        sps[33] ^= 1;
        assert!(sps_dimensions(&sps).is_none());
    }

    #[test]
    #[ignore = "requires Panasonic S1R and S5 HSP camera fixtures"]
    fn camera_offsets_agree_with_both_coded_images() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for (file, size) in [
            ("P1034889.HSP", (6464, 4320)),
            ("P1035080.HSP", (6464, 4320)),
            ("_PAN0301.HSP", (5984, 4000)),
            ("_PAN0766.HSP", (5984, 4000)),
            ("_PAN0976.HSP", (5984, 4000)),
        ] {
            let mut bytes = std::fs::read(root.join(file)).unwrap();
            let frame = probe(&bytes).unwrap();
            assert_eq!(frame.encoded.0, size.into());
            assert_eq!(frame.orientation, 1);
            assert!(frame.jpeg.starts_with(&[0xff, 0xd8]));
            let stream = bytes.len() - frame.hevc.len();
            assert!(probe(&bytes[..bytes.len() - 1]).is_none());
            // Corrupt the private width, then the HEVC start code. Neither
            // stream can be accepted as a substitute for the other.
            for offset in [stream - 65536 + 7, stream, 50688] {
                bytes[offset] ^= 1;
                assert!(probe(&bytes).is_none());
                bytes[offset] ^= 1;
            }
        }
    }
}
