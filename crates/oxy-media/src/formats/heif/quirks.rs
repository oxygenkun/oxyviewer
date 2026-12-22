//! Compatibility rules enabled only for recognized file variants.

pub(crate) mod sony;

// Only the major and compatible brands carry identity. A minor version,
// arbitrary payload or truncated ftyp must not activate a compatibility rule.
fn has_brand(bytes: &[u8], brand: &[u8; 4]) -> bool {
    let Some(header) = bytes.get(..16) else {
        return false;
    };
    let length = u32::from_be_bytes(header[..4].try_into().unwrap()) as usize;
    if &header[4..8] != b"ftyp" || !(16..=4096).contains(&length) || !length.is_multiple_of(4) {
        return false;
    }
    bytes.get(16..length).is_some_and(|compatible| {
        &header[8..12] == brand || compatible.as_chunks::<4>().0.contains(brand)
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    CenteredJpeg(u32, u32),
    HevcCodingPadding,
}

struct Rule {
    name: &'static str,
    brand: &'static [u8; 4],
    layout: Layout,
}

// Add a named rule only with a matching sample and a negative case. A match
// permits the corresponding validator; it cannot authorize arbitrary crops.
const RULES: &[Rule] = &[
    // DSC00449.HIF: 160x120 JPEG, centered 160x106 content. Confirm the
    // inferred padding in pixels for every file, including dark portraits.
    Rule {
        name: "sony-shif-jpeg-centered-160x120",
        brand: b"SHIF",
        layout: Layout::CenteredJpeg(160, 120),
    },
    // DSC00449.HIF: the associated 1616x1080 item is coded as 1664x1088.
    // Use its declared ispe before irot, never the sample's dimensions.
    Rule {
        name: "sony-shif-hevc-ispe",
        brand: b"SHIF",
        layout: Layout::HevcCodingPadding,
    },
];

fn matching_rule(bytes: &[u8], layout: Layout) -> Option<&'static str> {
    RULES
        .iter()
        .find(|rule| rule.layout == layout && has_brand(bytes, rule.brand))
        .map(|rule| rule.name)
}

pub(crate) fn coding_padding(bytes: &[u8]) -> Option<&'static str> {
    matching_rule(bytes, Layout::HevcCodingPadding)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_only_valid_file_type_brands_and_known_layouts() {
        for file in [
            b"\0\0\0\x14ftypheic\0\0\0\0SHIF".as_slice(),
            b"\0\0\0\x10ftypSHIF\0\0\0\0".as_slice(),
        ] {
            assert_eq!(coding_padding(file), Some("sony-shif-hevc-ispe"));
            assert_eq!(
                matching_rule(file, Layout::CenteredJpeg(160, 120)),
                Some("sony-shif-jpeg-centered-160x120")
            );
            assert!(matching_rule(file, Layout::CenteredJpeg(120, 160)).is_none());
            assert!(matching_rule(file, Layout::CenteredJpeg(320, 240)).is_none());
        }
        for file in [
            b"\0\0\0\x10ftypheicSHIF".as_slice(),
            b"\0\0\0\x10ftypheic\0\0\0\0SHIF".as_slice(),
            b"\0\0\0\x14ftypSHIF\0\0\0\0".as_slice(),
            b"\0\0\0\x14mdatheic\0\0\0\0SHIF".as_slice(),
        ] {
            assert!(coding_padding(file).is_none());
            assert!(matching_rule(file, Layout::CenteredJpeg(160, 120)).is_none());
        }
    }
}
