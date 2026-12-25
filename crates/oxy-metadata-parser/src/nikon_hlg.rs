//! Locate the large 10-bit preview strip in an HLG Nikon Z NEF.
//! This TIFF layer never searches the raw samples for start codes.

use crate::tiff::{self, DataType, Ifd};

/// An unrotated camera preview. The decoder must validate the HEVC
/// conformance window and color description before using this payload.
pub struct Frame<'a> {
    pub width: u32,
    pub height: u32,
    pub hevc: &'a [u8],
}

fn directory(bytes: &[u8], offset: u64) -> Option<Ifd<'_>> {
    if !(8..bytes.len() as u64).contains(&offset) {
        return None;
    }
    let ifd = tiff::parse_ifd(bytes, offset, false, false).ok()?;
    ifd.entries
        .windows(2)
        .all(|pair| pair[0].tag < pair[1].tag)
        .then_some(ifd)
}

fn short(ifd: &Ifd<'_>, tag: u16) -> Option<u16> {
    ifd.entry(tag)
        .filter(|e| e.data_type == DataType::Short)?
        .as_u16(false)
}

fn long(ifd: &Ifd<'_>, tag: u16) -> Option<u32> {
    ifd.entry(tag)
        .filter(|e| e.data_type == DataType::Long)?
        .as_u32(false)
}

/// Accept one reduced-resolution 3-channel image and an independent
/// single-strip CFA image. Smaller NEF icons cannot substitute for this frame.
pub fn probe(bytes: &[u8]) -> Option<Frame<'_>> {
    if !bytes.starts_with(b"II*\0") {
        return None;
    }
    let prefix = &bytes[..bytes.len().min(1024 * 1024)];
    let root = directory(prefix, tiff::parse_header(prefix).ok()?.ifd0_offset)?;
    let sub = root.entry(0x14a)?;
    if root.entry(0x10f)?.as_ascii()? != "NIKON CORPORATION"
        || !root.entry(0x110)?.as_ascii()?.starts_with("NIKON Z ")
        || !(1..=8).contains(&short(&root, 0x112)?)
        || sub.data_type != DataType::Long
        || !(2..=16).contains(&sub.count)
    {
        return None;
    }

    let mut preview = None;
    let mut raw_offset = None;
    let mut end = root.offset + 6 + 12 * root.entries.len() as u64;
    for field in sub.data.as_chunks::<4>().0 {
        let offset = u64::from(u32::from_le_bytes(*field));
        if offset < end {
            return None;
        }
        let ifd = directory(prefix, offset)?;
        end = offset + 6 + 12 * ifd.entries.len() as u64;
        if short(&ifd, 0x103)? != 34713 {
            continue;
        }
        let width = long(&ifd, 0x100)?;
        let height = long(&ifd, 0x101)?;
        let reduced = long(&ifd, 0xfe)?;
        if reduced == 1 && (width, height) != (1620, 1080) {
            continue;
        }
        let start = long(&ifd, 0x111)? as usize;
        let len = long(&ifd, 0x117)? as usize;
        let data = bytes.get(start..start.checked_add(len)?)?;
        if len == 0 || height != long(&ifd, 0x116)? {
            return None;
        }
        match reduced {
            0 if raw_offset.is_none()
                && width > 1620
                && height > 1080
                && short(&ifd, 0x106)? == 32803
                && short(&ifd, 0x115)? == 1
                && matches!(short(&ifd, 0x102)?, 12 | 14) =>
            {
                raw_offset = Some(start);
            }
            1 if preview.is_none() && len <= 4 * 1024 * 1024 => {
                let bits = ifd.entry(0x102)?;
                if bits.data_type != DataType::Short
                    || bits.data != [10, 0, 10, 0, 10, 0]
                    || !data.starts_with(&[0, 0, 0, 1, 64, 1])
                {
                    return None;
                }
                preview = Some((
                    start,
                    Frame {
                        width,
                        height,
                        hevc: data,
                    },
                ));
            }
            _ => return None,
        }
    }
    let (start, frame) = preview?;
    (start as u64 >= end && start + frame.hevc.len() <= raw_offset?).then_some(frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Vec<u8> {
        let mut bytes = b"II*\0\x08\0\0\0".to_vec();
        let mut ifd = |entries: &[(u16, u16, u32, u32)]| {
            bytes.extend((entries.len() as u16).to_le_bytes());
            for &(tag, kind, count, value) in entries {
                bytes.extend(tag.to_le_bytes());
                bytes.extend(kind.to_le_bytes());
                bytes.extend(count.to_le_bytes());
                bytes.extend(value.to_le_bytes());
            }
            bytes.extend([0; 4]);
        };
        ifd(&[
            (0x10f, 2, 18, 320),
            (0x110, 2, 10, 338),
            (0x112, 3, 1, 8),
            (0x14a, 4, 2, 348),
        ]);
        ifd(&[
            (0xfe, 4, 1, 0),
            (0x100, 4, 1, 8280),
            (0x101, 4, 1, 5520),
            (0x102, 3, 1, 14),
            (0x103, 3, 1, 34713),
            (0x106, 3, 1, 32803),
            (0x111, 4, 1, 370),
            (0x115, 3, 1, 1),
            (0x116, 4, 1, 5520),
            (0x117, 4, 1, 4),
        ]);
        ifd(&[
            (0xfe, 4, 1, 1),
            (0x100, 4, 1, 1620),
            (0x101, 4, 1, 1080),
            (0x102, 3, 3, 356),
            (0x103, 3, 1, 34713),
            (0x111, 4, 1, 362),
            (0x116, 4, 1, 1080),
            (0x117, 4, 1, 8),
        ]);
        bytes.resize(320, 0);
        bytes.extend(b"NIKON CORPORATION\0NIKON Z 8\0");
        bytes.extend(62u32.to_le_bytes());
        bytes.extend(188u32.to_le_bytes());
        bytes.extend([10, 0, 10, 0, 10, 0]);
        bytes.extend([0, 0, 0, 1, 64, 1, 12, 1]);
        bytes.extend([255, 16, 255, 80]);
        bytes
    }

    #[test]
    fn only_a_bounded_nikon_preview_in_front_of_the_cfa_qualifies() {
        let bytes = layout();
        let frame = probe(&bytes).unwrap();
        assert_eq!((frame.width, frame.height), (1620, 1080));
        assert_eq!(frame.hevc, &bytes[362..370]);
        for len in 0..bytes.len() {
            assert!(probe(&bytes[..len]).is_none());
        }
        for (offset, value) in [
            (320, b'X'),                  // make
            (348, 188),                   // duplicate directory
            (356, 8),                     // SDR
            (188 + 2 + 12 + 8, 0),        // different size
            (188 + 2 + 5 * 12 + 8, 0xff), // out of bounds
            (188 + 2 + 7 * 12 + 8, 9),    // crosses the raw strip
            (366, 0xff),                  // wrong stream
        ] {
            let mut bad = bytes.clone();
            bad[offset] = value;
            assert!(probe(&bad).is_none(), "offset {offset}");
        }
    }
}
