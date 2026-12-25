//! Borrow uncompressed RGB pixels from the primary directory of a classic TIFF.
//! Secondary directories (including Nikon's 160×120 thumbnail) cannot supply
//! missing image tags or pixels.

use crate::{
    core::Reader,
    tiff::{self, DataType, Ifd, IfdEntry},
};
use std::ops::Range;

#[cfg(all(feature = "jpeg", feature = "xmp"))]
mod nikon;

pub struct Frame<'a> {
    pub width: u32,
    pub height: u32,
    pub orientation: u8,
    pub rgb: &'a [u8],
    pub icc: Option<&'a [u8]>,
    /// Camera JPEG in storage orientation, with the primary strip's profile.
    pub preview: Option<&'a [u8]>,
}

pub fn probe(bytes: &[u8]) -> Option<Frame<'_>> {
    // parse_header also recognizes BigTIFF and some camera RAW signatures.
    if !matches!(bytes.get(..4)?, b"II*\0" | b"MM\0*") {
        return None;
    }
    let header = tiff::parse_header(bytes).ok()?;
    let be = header.big_endian;
    let offset = usize::try_from(header.ifd0_offset).ok()?;
    if offset < 8 || !offset.is_multiple_of(2) || bytes.get(offset..)?.len() < 6 {
        return None;
    }
    let ifd = tiff::parse_ifd(bytes, header.ifd0_offset, be, false).ok()?;
    // Classic TIFF requires strictly ascending, unique tag IDs.
    if !ifd.entries.is_sorted_by(|a, b| a.tag < b.tag) {
        return None;
    }
    let number = |tag| unsigned(ifd.entry(tag)?, be);
    let short = |tag, default| match ifd.entry(tag) {
        Some(entry) if entry.data_type == DataType::Short => entry.as_u16(be),
        Some(_) => None,
        None => default,
    };
    let width = number(256)?;
    let height = number(257)?;
    let orientation = u8::try_from(short(274, Some(1))?).ok()?;
    if width == 0
        || height == 0
        || !(1..=8).contains(&orientation)
        || !channels(ifd.entry(258)?, be, 8) // BitsPerSample
        || short(259, None)? != 1 // Compression
        || short(262, None)? != 2 // PhotometricInterpretation = RGB
        || short(266, Some(1))? != 1 // FillOrder
        || short(277, None)? != 3 // SamplesPerPixel
        || number(278)? < height // RowsPerStrip
        || short(284, Some(1))? != 1 // PlanarConfiguration = chunky
        || short(317, Some(1))? != 1 // Predictor
        || ifd.entry(339).is_some_and(|entry| !channels(entry, be, 1)) // unsigned
        || ifd.entry(254).is_some() && number(254)? != 0 // reduced images, pages or masks
        || short(255, Some(1))? != 1
    {
        return None;
    }
    let start = usize::try_from(number(273)?).ok()?;
    let count = number(279)?;
    if count != width.checked_mul(height)?.checked_mul(3)? {
        return None;
    }
    let strip = start..start.checked_add(usize::try_from(count).ok()?)?;
    let rgb = bytes.get(strip.clone())?;
    check_layout(bytes, &ifd, offset, strip)?;
    let icc = match ifd.entry(34675) {
        Some(entry) => Some(rgb_profile(entry)?),
        None => None,
    };
    #[cfg(all(feature = "jpeg", feature = "xmp"))]
    let preview = nikon::preview(&bytes[..start], &ifd, (width, height), icc);
    #[cfg(not(all(feature = "jpeg", feature = "xmp")))]
    let preview = None;
    Some(Frame {
        width,
        height,
        orientation,
        rgb,
        icc,
        preview,
    })
}

fn unsigned(entry: &IfdEntry<'_>, be: bool) -> Option<u32> {
    match entry.data_type {
        DataType::Short => entry.as_u16(be).map(u32::from),
        DataType::Long => entry.as_u32(be),
        _ => None,
    }
}

fn channels(entry: &IfdEntry<'_>, be: bool, value: u16) -> bool {
    let word = if be {
        value.to_be_bytes()
    } else {
        value.to_le_bytes()
    };
    entry.data_type == DataType::Short
        && entry.count == 3
        && entry.data.len() == 6
        && entry.data.as_chunks::<2>().0 == [word; 3]
}

fn check_layout(bytes: &[u8], ifd: &Ifd<'_>, offset: usize, strip: Range<usize>) -> Option<()> {
    // The metadata reader tolerates a missing next-IFD pointer and truncated
    // external values. Borrowing a pixel slice requires the entire directory.
    let directory_end = offset.checked_add(6 + ifd.entries.len() * 12)?;
    let outside_ifd = |range: &Range<usize>| {
        range.start >= 8 && (range.end <= offset || range.start >= directory_end)
    };
    let outside_strip = |range: &Range<usize>| range.end <= strip.start || range.start >= strip.end;
    if directory_end > bytes.len() || !outside_ifd(&strip) {
        return None;
    }
    if ifd.next_ifd_offset != 0 {
        let start = usize::try_from(ifd.next_ifd_offset).ok()?;
        let next = start..start.checked_add(6)?;
        if next.end > bytes.len() || !outside_ifd(&next) || !outside_strip(&next) {
            return None;
        }
    }
    for entry in &ifd.entries {
        if entry.count == 0
            || entry.value_size() != entry.data.len() as u64
            || !matches!(entry.raw_type, 1..=13)
            // Tiles, SubIFDs, extra samples and DNG are outside this layout.
            || matches!(entry.tag, 322..=325 | 330 | 338 | 50706)
        {
            return None;
        }
        if !entry.inline {
            let range: Range<usize> = bytes.subslice_range(entry.data)?.into();
            if !outside_ifd(&range) || !outside_strip(&range) {
                return None;
            }
        }
    }
    Some(())
}

fn rgb_profile<'a>(entry: &IfdEntry<'a>) -> Option<&'a [u8]> {
    // ICC integers are big-endian regardless of TIFF byte order. Check the
    // envelope without decoding profile text or copying the color tables.
    let profile = entry.data;
    let reader = Reader::new(profile);
    let word = |offset| reader.peek_u32(offset, true).ok().map(|v| v as usize);
    if entry.data_type != DataType::Undefined
        || !(132..=4 * 1024 * 1024).contains(&profile.len())
        || word(0)? != profile.len()
        || &profile[16..20] != b"RGB "
        || &profile[36..40] != b"acsp"
    {
        return None;
    }
    let tags = word(128)?;
    if !(1..=1000).contains(&tags) {
        return None;
    }
    let end = 132 + tags * 12;
    for tag in (132..end).step_by(12) {
        let offset = word(tag + 4)?;
        let size = word(tag + 8)?;
        if offset < end
            || !offset.is_multiple_of(4)
            || size < 8
            || offset.checked_add(size)? > profile.len()
        {
            return None;
        }
    }
    Some(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RGB: u32 = 512;
    const BITS: u32 = 224;
    const PROFILE: u32 = 256;

    fn image(be: bool, orientation: u16, extra: &[(u16, u16, u32, u32)]) -> Vec<u8> {
        let short = |n: u16| if be { n.to_be_bytes() } else { n.to_le_bytes() };
        let long = |n: u32| if be { n.to_be_bytes() } else { n.to_le_bytes() };
        let mut bytes = if be { b"MM".to_vec() } else { b"II".to_vec() };
        bytes.extend(short(42));
        bytes.extend(long(8));
        let mut fields = vec![
            (256, 3, 1, 3),
            (257, 4, 1, 2),
            (258, 3, 3, BITS),
            (259, 3, 1, 1),
            (262, 3, 1, 2),
            (273, 4, 1, RGB),
            (274, 3, 1, orientation.into()),
            (277, 3, 1, 3),
            (278, 4, 1, 2),
            (279, 4, 1, 18),
        ];
        fields.extend_from_slice(extra);
        fields.sort_unstable_by_key(|field| field.0);
        bytes.extend(short(fields.len() as u16));
        for (tag, kind, count, value) in fields {
            bytes.extend(short(tag));
            bytes.extend(short(kind));
            bytes.extend(long(count));
            if kind == 3 && count == 1 {
                bytes.extend(short(value as u16));
                bytes.extend([0, 0]);
            } else {
                bytes.extend(long(value));
            }
        }
        bytes.resize(BITS as usize, 0);
        bytes.extend(short(8).repeat(3));
        bytes.resize(RGB as usize, 0);
        bytes.extend(0..18);
        bytes
    }

    #[test]
    fn borrows_one_strip_without_reorienting_storage() {
        for be in [true, false] {
            for orientation in 1..=8 {
                let bytes = image(be, orientation, &[(284, 3, 1, 1)]);
                let frame = probe(&bytes).unwrap();
                assert_eq!((frame.width, frame.height), (3, 2));
                assert_eq!(u16::from(frame.orientation), orientation);
                assert!(std::ptr::eq(frame.rgb, &bytes[RGB as usize..]));
                assert!(frame.icc.is_none());
                assert!(frame.preview.is_none());
            }
        }
    }

    #[test]
    fn rejects_conflicting_or_transformed_pixels() {
        for extra in [
            (254, 4, 1, 1),           // thumbnail
            (266, 3, 1, 2),           // reversed bits
            (274, 3, 1, 1),           // duplicate, even if identical
            (284, 3, 1, 2),           // planar
            (317, 3, 1, 2),           // horizontal predictor
            (324, 4, 1, RGB),         // tile offsets
            (338, 3, 1, 1),           // alpha
            (339, 3, 3, BITS),        // not unsigned
            (34675, 7, 132, PROFILE), // malformed ICC
            (34675, 7, 132, RGB),     // truncated ICC
        ] {
            assert!(probe(&image(false, 1, &[extra])).is_none(), "{extra:?}");
        }
        for orientation in [0, 9, 257] {
            assert!(probe(&image(false, orientation, &[])).is_none());
        }
    }

    #[test]
    fn bounds_icc_tables_independently_of_tiff_byte_order() {
        for be in [true, false] {
            let mut bytes = image(be, 1, &[(34675, 7, 164, PROFILE)]);
            let profile = &mut bytes[PROFILE as usize..][..164];
            profile[..4].copy_from_slice(&164_u32.to_be_bytes());
            profile[16..20].copy_from_slice(b"RGB ");
            profile[36..40].copy_from_slice(b"acsp");
            profile[128..132].copy_from_slice(&1_u32.to_be_bytes());
            profile[132..136].copy_from_slice(b"wtpt");
            profile[136..140].copy_from_slice(&144_u32.to_be_bytes());
            profile[140..144].copy_from_slice(&20_u32.to_be_bytes());
            profile[144..148].copy_from_slice(b"XYZ ");
            let icc = probe(&bytes).unwrap().icc.unwrap();
            assert!(std::ptr::eq(icc, &bytes[PROFILE as usize..][..164]));
            for (offset, value) in [(0, 165_u32), (128, u32::MAX), (136, 140), (140, 21)] {
                let mut damaged = bytes.clone();
                let start = PROFILE as usize + offset;
                damaged[start..start + 4].copy_from_slice(&value.to_be_bytes());
                assert!(probe(&damaged).is_none());
            }
        }
    }

    #[test]
    fn rejects_truncation_overlaps_and_invalid_sample_layouts() {
        let bytes = image(false, 1, &[]);
        for end in 0..bytes.len() {
            assert!(probe(&bytes[..end]).is_none());
        }
        for (tag, value) in [
            (256, 0),
            (257, u32::MAX),
            (259, 5),
            (262, 6),
            (273, 0),
            (273, 20),
            (273, BITS),
            (273, u32::MAX),
            (277, 4),
            (278, 1),
            (279, 17),
            (279, 19),
        ] {
            let mut damaged = bytes.clone();
            let field = damaged[10..130]
                .as_chunks_mut::<12>()
                .0
                .iter_mut()
                .find(|field| field[..2] == u16::to_le_bytes(tag))
                .unwrap();
            field[8..].copy_from_slice(&value.to_le_bytes());
            assert!(probe(&damaged).is_none(), "{tag}={value}");
        }
        for (offset, value) in [(2, 0x55), (BITS as usize + 2, 16), (10 + 5 * 12 + 4, 2)] {
            let mut damaged = bytes.clone();
            damaged[offset] = value;
            assert!(probe(&damaged).is_none(), "offset {offset}");
        }
    }
}
