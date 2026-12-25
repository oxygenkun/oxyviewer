//! Bounded Panasonic HLG Photo directory parsing.

use crate::tiff::{self, DataType, Ifd};

/// Camera-declared full dimensions, EXIF orientation and borrowed picture payloads.
pub struct Layout<'a> {
    pub width: u32,
    pub height: u32,
    pub orientation: u8,
    pub jpeg: &'a [u8],
    pub hevc: &'a [u8],
}

fn directory(bytes: &[u8], offset: u64) -> Option<Ifd<'_>> {
    if !(8..=bytes.len() as u64).contains(&offset) {
        return None;
    }
    let ifd = tiff::parse_ifd(bytes, offset, false, false).ok()?;
    // Reject duplicate and ambiguous tags.
    ifd.entries
        .windows(2)
        .all(|pair| pair[0].tag < pair[1].tag)
        .then_some(ifd)
}

fn short(ifd: &Ifd<'_>, tag: u16) -> Option<u16> {
    ifd.entry(tag)
        .filter(|entry| entry.data_type == DataType::Short)?
        .as_u16(false)
}

fn long(ifd: &Ifd<'_>, tag: u16) -> Option<usize> {
    let entry = ifd
        .entry(tag)
        .filter(|entry| entry.data_type == DataType::Long)?;
    usize::try_from(entry.as_u32(false)?).ok()
}

/// Locate the camera images in a Panasonic little-endian HLG Photo TIFF.
/// The caller must verify the respective JPEG and HEVC headers before use.
pub fn probe(bytes: &[u8]) -> Option<Layout<'_>> {
    if !bytes.starts_with(b"II*\0") {
        return None;
    }
    // All three IFDs precede the camera images. Never scan the entropy
    // stream for an apparent JPEG or HEVC signature.
    let prefix = &bytes[..bytes.len().min(64 * 1024)];
    let primary = directory(prefix, tiff::parse_header(prefix).ok()?.ifd0_offset)?;
    if short(&primary, 0x103)? != 51176 || primary.entry(0x10f)?.as_ascii()? != "Panasonic" {
        return None;
    }
    let orientation = u8::try_from(short(&primary, 0x112)?).ok()?;
    let icon = directory(prefix, primary.next_ifd_offset)?;
    let preview = directory(prefix, icon.next_ifd_offset)?;
    if !(1..=8).contains(&orientation)
        || short(&preview, 0x112)? != u16::from(orientation)
        || short(&preview, 0x103)? != 6
        || primary.offset >= icon.offset
        || icon.offset >= preview.offset
    {
        return None;
    }

    let start = long(&preview, 0x201)?;
    let length = long(&preview, 0x202)?;
    let info = long(&primary, 0x9001)?;
    let stream = long(&primary, 0x111)?;
    if start != long(&preview, 0x111)?
        || start <= preview.offset as usize
        || length > 8 * 1024 * 1024
        || start.checked_add(length)? > info
        || long(&primary, 0x9002)? != 65536
        || info.checked_add(65536)? != stream
        || stream.checked_add(long(&primary, 0x9005)?)? != bytes.len()
    {
        return None;
    }

    let jpeg = bytes.get(start..start + length)?;
    // This private block uses big-endian words despite the little-endian TIFF.
    let words = bytes.get(info..stream)?.as_chunks::<4>().0;
    let [version, width, height, ..] = words else {
        return None;
    };
    if u32::from_be_bytes(*version) != 1 {
        return None;
    }
    Some(Layout {
        width: u32::from_be_bytes(*width),
        height: u32::from_be_bytes(*height),
        orientation,
        jpeg,
        hevc: bytes.get(stream..)?,
    })
}

#[cfg(test)]
mod tests {
    use super::probe;

    fn layout(orientation: u16, preview: u16, length: u32) -> Vec<u8> {
        let mut bytes = b"II*\0\x08\0\0\0".to_vec();
        let mut ifd = |entries: &[(u16, u16, u32, u32)], next: u32| {
            bytes.extend((entries.len() as u16).to_le_bytes());
            for &(tag, kind, count, value) in entries {
                bytes.extend(tag.to_le_bytes());
                bytes.extend(kind.to_le_bytes());
                bytes.extend(count.to_le_bytes());
                bytes.extend(value.to_le_bytes());
            }
            bytes.extend(next.to_le_bytes());
        };
        ifd(
            &[
                (0x103, 3, 1, 51176),
                (0x10f, 2, 10, 170),
                (0x111, 4, 1, 65720),
                (0x112, 3, 1, orientation.into()),
                (0x9001, 4, 1, 184),
                (0x9002, 4, 1, 65536),
                (0x9005, 4, 1, 4),
            ],
            98,
        );
        ifd(&[], 104);
        ifd(
            &[
                (0x103, 3, 1, 6),
                (0x111, 4, 1, 180),
                (0x112, 3, 1, preview.into()),
                (0x201, 4, 1, 180),
                (0x202, 4, 1, length),
            ],
            0,
        );
        bytes.extend(b"Panasonic\0jpeg");
        for word in [1u32, 5984, 4000] {
            bytes.extend(word.to_be_bytes());
        }
        bytes.resize(65720, 0);
        bytes.extend(b"hevc");
        bytes
    }

    #[test]
    fn preview_and_picture_require_matching_orientation_and_disjoint_ranges() {
        let bytes = layout(6, 6, 4);
        let frame = probe(&bytes).unwrap();
        assert_eq!(
            (frame.width, frame.height, frame.orientation),
            (5984, 4000, 6)
        );
        assert_eq!(frame.jpeg, b"jpeg");
        assert_eq!(frame.hevc, b"hevc");
        assert!(probe(&layout(1, 6, 4)).is_none());
        assert!(probe(&layout(9, 9, 4)).is_none());
        assert!(probe(&layout(6, 6, 5)).is_none());
        assert!(probe(&bytes[..bytes.len() - 1]).is_none());
    }
}
