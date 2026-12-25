use crate::types::EncodedDimensions;

pub(crate) struct Frame<'a> {
    pub(crate) encoded: EncodedDimensions,
    pub(crate) orientation: u8,
    pub(crate) rgb: &'a [u8],
    pub(crate) icc: Option<&'a [u8]>,
    pub(crate) preview: Option<&'a [u8]>,
}

pub(crate) fn probe(bytes: &[u8]) -> Option<Frame<'_>> {
    let strip = oxy_metadata_parser::rgb_strip::probe(bytes)?;
    Some(Frame {
        encoded: EncodedDimensions((strip.width, strip.height).into()),
        orientation: strip.orientation,
        rgb: strip.rgb,
        icc: strip.icc,
        preview: strip.preview,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires Nikon D850 and Z 6 camera TIFF fixtures"]
    fn primary_nikon_strip_excludes_the_thumbnail_and_preserves_the_profile() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for (name, size, offset, profile, preview, firmware) in [
            (
                "nikon_d850.tif",
                (8256, 5504),
                5_735_936,
                Some(492),
                238_592..1_118_457,
                384,
            ),
            (
                "nikon_z_6.tif",
                (6048, 4024),
                1_254_400,
                None,
                175_616..572_651,
                348,
            ),
        ] {
            let mut bytes = std::fs::read(root.join(name)).unwrap();
            let frame = probe(&bytes).unwrap();
            assert_eq!(frame.encoded.0, size.into());
            assert_eq!(frame.orientation, 1);
            assert!(std::ptr::eq(frame.rgb, &bytes[offset..]));
            assert_eq!(frame.icc.map(<[u8]>::len), profile);
            assert!(std::ptr::eq(
                frame.preview.unwrap(),
                &bytes[preview.clone()]
            ));
            assert!(probe(&bytes[..bytes.len() - 1]).is_none());
            for pos in [preview.start, preview.end - 1, firmware] {
                bytes[pos] ^= 1;
                let fallback = probe(&bytes).unwrap();
                assert!(fallback.preview.is_none());
                assert!(std::ptr::eq(fallback.rgb, &bytes[offset..]));
                bytes[pos] ^= 1;
            }
        }
    }
}
