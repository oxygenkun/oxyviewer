//! Sony ARW framing metadata and the camera JPEG in IFD2.
//! All coordinates are in the unrotated sensor grid.

use crate::tiff::{self, DataType, Ifd};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub orientation: u8,
    pub default_crop: Area,
    pub sony_crop: Area,
}

pub fn frame(data: &[u8]) -> Option<Frame> {
    Some(directories(data)?.0)
}

/// An ARQ composite stores four 14-bit samples in 16-bit words at each
/// pixel. Keep this layout separate from a single-shot CFA or YCbCr RAW.
pub fn pixel_shift_frame(data: &[u8]) -> Option<Frame> {
    let (frame, primary, raw, be) = sony_directories(data)?;
    if short(&raw, 0x106, be)? != 32892
        || short(&raw, 0x103, be)? != 1
        || short(&raw, 0x7000, be)? != 0
        || short(&raw, 0x102, be)? != 14
        || short(&raw, 0x115, be)? != 4
        || short(&raw, 0x11c, be)? != 1
        || long(&raw, 0x117, be)? != u64::from(frame.width) * u64::from(frame.height) * 8
    {
        return None;
    }
    verify_metadata(data, frame, &primary, &raw, be)?;
    Some(frame)
}

/// Require a single, complete CFA strip and an EXIF output size confirming
/// Sony's selected frame. Lossless and reduced RAW layouts use different grids.
pub fn native_frame(data: &[u8]) -> Option<Frame> {
    let (primary, raw, be) = sony_ifds(data)?;
    let tagged = tagged_frame(&primary, &raw, be);
    let frame = tagged.or_else(|| rx0_frame(&primary, &raw, be))?;
    let bytes_per_pixel = match (short(&raw, 0x103, be)?, short(&raw, 0x7000, be)?) {
        (1, 0) => 2,     // Uncompressed, stored as 16-bit words.
        (32767, 2) => 1, // ARW2, one byte per sample on average.
        _ => return None,
    };
    if short(&raw, 0x106, be)? != 32803
        || !matches!(short(&raw, 0x102, be)?, 12 | 14)
        || short(&raw, 0x115, be)? != 1
        || long(&raw, 0x117, be)?
            != u64::from(frame.width) * u64::from(frame.height) * bytes_per_pixel
    {
        return None;
    }
    let exif = verify_metadata(data, frame, &primary, &raw, be)?;
    if tagged.is_none() {
        verify_rx0_notes(data, &exif)?;
    }
    Some(frame)
}

// The original RX0 omits both crop pairs. Its 12-bit ARW2 grid shares
// the RX0 II's 12-pixel borders and eight extra columns on the right.
// Only infer the complete frame, never a selected aspect or a partial tag.
fn rx0_frame(primary: &Ifd<'_>, raw: &Ifd<'_>, be: bool) -> Option<Frame> {
    if be
        || primary.entry(0x110)?.as_ascii()? != "DSC-RX0"
        || [0xc61f, 0xc620, 0x74c7, 0x74c8]
            .iter()
            .any(|&tag| raw.entry(tag).is_some())
        || short(raw, 0x100, be)? != 4832
        || short(raw, 0x101, be)? != 3224
        || short(raw, 0x102, be)? != 12
        || short(raw, 0x7000, be)? != 2
        || short(raw, 0x11c, be)? != 1
    {
        return None;
    }
    let active = Area {
        x: 12,
        y: 12,
        width: 4800,
        height: 3200,
    };
    Some(Frame {
        width: 4832,
        height: 3224,
        orientation: u8::try_from(short(primary, 0x112, be)?).ok()?,
        default_crop: active,
        sony_crop: active,
    })
}

fn verify_rx0_notes(data: &[u8], exif: &Ifd<'_>) -> Option<()> {
    // RX0 stores an unprefixed IFD with file-relative offsets. Confine
    // both the directory and FullImageSize (height first) to MakerNote.
    let notes = exif.entry(0x927c)?;
    if notes.raw_type != DataType::Undefined as u16 || notes.count != notes.data.len() as u64 {
        return None;
    }
    let base = (notes.data.as_ptr() as usize).checked_sub(data.as_ptr() as usize)?;
    let maker = tiff::parse_ifd_with_base(notes.data, 0, false, -(base as i64)).ok()?;
    let mut tags = std::collections::HashSet::with_capacity(maker.entries.len());
    (maker.entries.iter().all(|entry| tags.insert(entry.tag))
        && short(&maker, 0xb001, false)? == 364
        && pair(&maker, 0xb02b, false)? == [3200, 4800])
    .then_some(())
}

fn verify_metadata<'a>(
    data: &'a [u8],
    frame: Frame,
    primary: &Ifd<'_>,
    raw: &Ifd<'_>,
    be: bool,
) -> Option<Ifd<'a>> {
    let strip = long(raw, 0x111, be)?;
    let count = long(raw, 0x117, be)?;
    if !(1..=8).contains(&frame.orientation)
        || long(raw, 0xfe, be)? != 0
        || u32::from(short(raw, 0x116, be)?) != frame.height
        || count == 0
        || strip + count > data.len() as u64
    {
        return None;
    }
    let exif = tiff::parse_ifd(data, long(primary, 0x8769, be)?, be, false).ok()?;
    let strip_start = data.get(strip as usize..)?.as_ptr();
    for dir in [primary, raw, &exif] {
        if dir.offset + 6 + 12 * dir.entries.len() as u64 > strip
            || (dir.entry(0x112).is_some()
                && short(dir, 0x112, be)? != u16::from(frame.orientation))
        {
            return None;
        }
        // Out-of-line values (including both crop pairs) must also be
        // in the metadata, outside the sensor samples.
        let mut tags = std::collections::HashSet::with_capacity(dir.entries.len());
        for entry in &dir.entries {
            if entry.data.as_ptr_range().end > strip_start || !tags.insert(entry.tag) {
                return None;
            }
        }
    }
    (long(&exif, 0xa002, be)? == u64::from(frame.sony_crop.width)
        && long(&exif, 0xa003, be)? == u64::from(frame.sony_crop.height))
    .then_some(exif)
}

/// Type 4 stores lossless tiles. SonyRawImageSize excludes tile padding
/// but includes sensor margins on both sides of the default frame.
pub fn tiled_camera_jpeg(data: &[u8]) -> Option<(Frame, &[u8])> {
    let (frame, primary, raw, be) = directories(data)?;
    if short(&raw, 0x103, be)? != 7
        || short(&raw, 0x7000, be)? != 4
        || !matches!(
            (short(&raw, 0x106, be)?, short(&raw, 0x115, be)?),
            (32803, 1) | (6, 3)
        )
        || short(&raw, 0x142, be)? != 512
        || short(&raw, 0x143, be)? != 512
    {
        return None;
    }
    verify_metadata(data, frame, &primary, &raw, be)?;
    let [width, height] = pair(&raw, 0x7038, be)?;
    let a = frame.default_crop;
    let axis = |margin: u32, extent: u32, sensor: u32, padded: u32| {
        (1..=sensor / 100).contains(&margin)
            && extent.checked_add(margin * 2) == Some(sensor)
            && sensor.checked_next_multiple_of(512) == Some(padded)
    };
    if !axis(a.x, a.width, width, frame.width) || !axis(a.y, a.height, height, frame.height) {
        return None;
    }
    verify_tiles(&raw, be, (frame.width / 512) * (frame.height / 512))?;
    ifd2_jpeg(data, frame, &primary, &raw, be)
}

fn verify_tiles(raw: &Ifd<'_>, be: bool, count: u32) -> Option<()> {
    if !(1..=1024).contains(&count) {
        return None;
    }
    let values = |tag| {
        let entry = raw.entry(tag)?;
        if entry.data_type != DataType::Long
            || entry.count != u64::from(count)
            || entry.value_size() != entry.data.len() as u64
        {
            return None;
        }
        Some(tiff::read_u64_array(entry, be))
    };
    let mut tiles: Vec<_> = values(0x144)?.into_iter().zip(values(0x145)?).collect();
    // TIFF lists tiles in raster order, Sony writes them in columns.
    // Their extents must partition the RAW strip without gaps or overlaps.
    tiles.sort_unstable();
    let start = long(raw, 0x111, be)?;
    let mut next = start;
    for (offset, length) in tiles {
        if offset != next || length == 0 {
            return None;
        }
        next += length;
    }
    (next == start + long(raw, 0x117, be)?).then_some(())
}

/// Sony type 6 RAW is unsupported by some decoders. Require the IFD2
/// JPEG to describe the complete default frame, with no additional crop.
/// The caller must independently verify JPEG dimensions and orientation.
pub fn camera_jpeg(data: &[u8]) -> Option<(Frame, &[u8])> {
    let (frame, primary, raw, be) = directories(data)?;
    if short(&raw, 0x0103, be)? != 32766 || short(&raw, 0x7000, be)? != 6 {
        return None;
    }
    ifd2_jpeg(data, frame, &primary, &raw, be)
}

fn ifd2_jpeg<'a>(
    data: &'a [u8],
    frame: Frame,
    primary: &Ifd<'_>,
    raw: &Ifd<'_>,
    be: bool,
) -> Option<(Frame, &'a [u8])> {
    let active = frame.default_crop;
    if active != frame.sony_crop
        || active.width == 0
        || active.height == 0
        || active.x.checked_add(active.width)? > frame.width
        || active.y.checked_add(active.height)? > frame.height
        || !(1..=8).contains(&frame.orientation)
    {
        return None;
    }
    let next = |dir: &Ifd<'_>| {
        if dir.next_ifd_offset <= dir.offset {
            return None;
        }
        tiff::parse_ifd(data, dir.next_ifd_offset, be, false).ok()
    };
    let preview = next(&next(primary)?)?;
    if short(&preview, 0x0103, be)? != 7
        || short(&preview, 0x0106, be)? != 6
        || short(&preview, 0x0112, be)? != u16::from(frame.orientation)
        || u32::from(short(&preview, 0x0100, be)?) != active.width
        || u32::from(short(&preview, 0x0101, be)?) != active.height
    {
        return None;
    }
    let start = long(&preview, 0x0201, be)?;
    let length = long(&preview, 0x0202, be)?;
    let strip = long(raw, 0x0111, be)?;
    let count = long(raw, 0x0117, be)?;
    if start <= raw.offset.max(preview.offset)
        || !(4..=64 * 1024 * 1024).contains(&length)
        || start + length > strip
        || count == 0
        || strip + count > data.len() as u64
    {
        return None;
    }
    Some((frame, data.get(start as usize..(start + length) as usize)?))
}

fn directories(data: &[u8]) -> Option<(Frame, Ifd<'_>, Ifd<'_>, bool)> {
    let (frame, primary, raw, be) = sony_directories(data)?;
    // The main image may be CFA or a reduced-size, losslessly stored YCbCr RAW.
    match short(&raw, 0x0106, be)? {
        32803 => {}
        6 if short(&raw, 0x0103, be)? == 7 && short(&raw, 0x7000, be)? == 4 => {}
        _ => return None,
    }
    Some((frame, primary, raw, be))
}

fn sony_directories(data: &[u8]) -> Option<(Frame, Ifd<'_>, Ifd<'_>, bool)> {
    let (primary, raw, be) = sony_ifds(data)?;
    Some((tagged_frame(&primary, &raw, be)?, primary, raw, be))
}

fn sony_ifds(data: &[u8]) -> Option<(Ifd<'_>, Ifd<'_>, bool)> {
    let header = tiff::parse_header(data).ok()?;
    if header.bigtiff {
        return None;
    }
    let be = header.big_endian;
    let primary = tiff::parse_ifd(data, header.ifd0_offset, be, false).ok()?;
    if primary.entry(0x010f)?.as_ascii()? != "SONY" {
        return None;
    }
    let offset = primary.entry(0x014a)?;
    if offset.data_type != DataType::Long {
        return None;
    }
    let raw = tiff::parse_ifd(data, u64::from(offset.as_u32(be)?), be, false).ok()?;
    Some((primary, raw, be))
}

fn tagged_frame(primary: &Ifd<'_>, raw: &Ifd<'_>, be: bool) -> Option<Frame> {
    let area = |origin, size| {
        let [x, y] = pair(raw, origin, be)?;
        let [width, height] = pair(raw, size, be)?;
        Some(Area {
            x,
            y,
            width,
            height,
        })
    };
    Some(Frame {
        width: short(raw, 0x0100, be)?.into(),
        height: short(raw, 0x0101, be)?.into(),
        orientation: u8::try_from(short(primary, 0x0112, be)?).ok()?,
        default_crop: area(0xc61f, 0xc620)?,
        sony_crop: area(0x74c7, 0x74c8)?,
    })
}

fn pair(ifd: &Ifd<'_>, id: u16, be: bool) -> Option<[u32; 2]> {
    let tag = ifd.entry(id)?;
    if tag.data_type != DataType::Long || tag.count != 2 {
        return None;
    }
    let [a, b] = tiff::read_u64_array(tag, be).try_into().ok()?;
    Some([a as u32, b as u32])
}

fn short(ifd: &Ifd<'_>, tag: u16, big_endian: bool) -> Option<u16> {
    let entry = ifd.entry(tag)?;
    if entry.data_type != DataType::Short {
        return None;
    }
    entry.as_u16(big_endian)
}

fn long(ifd: &Ifd<'_>, tag: u16, big_endian: bool) -> Option<u64> {
    let entry = ifd.entry(tag)?;
    if entry.data_type != DataType::Long {
        return None;
    }
    entry.as_u32(big_endian).map(u64::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directory(data: &mut Vec<u8>, entries: &[(u16, u16, u32, u32)]) {
        data.extend((entries.len() as u16).to_le_bytes());
        for &(tag, kind, count, value) in entries {
            data.extend(tag.to_le_bytes());
            data.extend(kind.to_le_bytes());
            data.extend(count.to_le_bytes());
            data.extend(value.to_le_bytes());
        }
        data.extend([0; 4]);
    }

    #[test]
    fn tiled_frame_requires_exact_sensor_margins_and_complete_tile_coverage() {
        let mut bytes = b"II*\0\x08\0\0\0".to_vec();
        directory(
            &mut bytes,
            &[
                (0x10f, 2, 5, 62),
                (0x112, 3, 1, 1),
                (0x14a, 4, 1, 194),
                (0x8769, 4, 1, 74),
            ],
        );
        bytes[58] = 68;
        bytes.extend(b"SONY\0\0");
        directory(&mut bytes, &[]);
        bytes[70] = 104;
        directory(&mut bytes, &[(0xa002, 4, 1, 1000), (0xa003, 4, 1, 500)]);
        directory(
            &mut bytes,
            &[
                (0x100, 3, 1, 1000),
                (0x101, 3, 1, 500),
                (0x103, 3, 1, 7),
                (0x106, 3, 1, 6),
                (0x112, 3, 1, 1),
                (0x201, 4, 1, 480),
                (0x202, 4, 1, 4),
            ],
        );
        directory(
            &mut bytes,
            &[
                (0xfe, 4, 1, 0),
                (0x100, 3, 1, 1024),
                (0x101, 3, 1, 512),
                (0x103, 3, 1, 7),
                (0x106, 3, 1, 6),
                (0x111, 4, 1, 484),
                (0x115, 3, 1, 3),
                (0x116, 3, 1, 512),
                (0x117, 4, 1, 32),
                (0x142, 3, 1, 512),
                (0x143, 3, 1, 512),
                (0x144, 4, 2, 456),
                (0x145, 4, 2, 464),
                (0x7000, 3, 1, 4),
                (0x7038, 4, 2, 448),
                (0xc61f, 4, 2, 432),
                (0xc620, 4, 2, 440),
                (0x74c7, 4, 2, 432),
                (0x74c8, 4, 2, 440),
            ],
        );
        bytes.resize(432, 0);
        for value in [8u32, 4, 1000, 500, 1016, 508, 500, 484, 16, 16] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.resize(480, 0);
        bytes.extend([0xff, 0xd8, 0xff, 0xd9]);
        bytes.resize(516, 0);
        assert_eq!(tiled_camera_jpeg(&bytes).unwrap().1, &bytes[480..484]);
        assert!(camera_jpeg(&bytes).is_none());
        assert!(tiled_camera_jpeg(&bytes[..515]).is_none());
        for index in [
            84,  // EXIF width
            114, // IFD2 width
            162, // IFD2 orientation
            216, // padded width
            276, // samples per pixel
            312, // tile width
            332, // tile count
            360, // RAW type
            432, // crop origin
            448, // unpadded sensor width
            456, // gap between tiles
            464, // tile extends beyond the strip
        ] {
            bytes[index] ^= 1;
            assert!(tiled_camera_jpeg(&bytes).is_none(), "changed byte {index}");
            bytes[index] ^= 1;
        }
    }

    fn single_strip() -> Vec<u8> {
        let mut bytes = b"II*\0\x08\0\0\0".to_vec();
        directory(
            &mut bytes,
            &[
                (0x10f, 2, 5, 62),
                (0x112, 3, 1, 8),
                (0x14a, 4, 1, 100),
                (0x8769, 4, 1, 70),
            ],
        );
        bytes.extend(b"SONY\0");
        bytes.resize(70, 0);
        directory(&mut bytes, &[(0xa002, 4, 1, 28), (0xa003, 4, 1, 16)]);
        directory(
            &mut bytes,
            &[
                (0xfe, 4, 1, 0),
                (0x100, 3, 1, 32),
                (0x101, 3, 1, 24),
                (0x102, 3, 1, 12),
                (0x103, 3, 1, 32767),
                (0x106, 3, 1, 32803),
                (0x111, 4, 1, 336),
                (0x115, 3, 1, 1),
                (0x116, 3, 1, 24),
                (0x117, 4, 1, 768),
                (0x7000, 3, 1, 2),
                (0xc61f, 4, 2, 304),
                (0xc620, 4, 2, 312),
                (0x74c7, 4, 2, 320),
                (0x74c8, 4, 2, 328),
                (0x11c, 3, 1, 1),
            ],
        );
        bytes.resize(304, 0);
        for v in [2u32, 2, 28, 20, 2, 4, 28, 16] {
            bytes.extend(v.to_le_bytes());
        }
        bytes.resize(336 + 768, 0);
        bytes
    }

    #[test]
    fn pixel_shift_requires_four_interleaved_samples_and_the_arq_photometric_tag() {
        let mut bytes = single_strip();
        assert!(pixel_shift_frame(&bytes).is_none());
        bytes[146] = 14;
        bytes[158..160].copy_from_slice(&1u16.to_le_bytes());
        bytes[170..172].copy_from_slice(&32892u16.to_le_bytes());
        bytes[194] = 4;
        bytes[218..222].copy_from_slice(&6144u32.to_le_bytes());
        bytes[230] = 0;
        bytes.resize(336 + 6144, 0);
        assert!(pixel_shift_frame(&bytes).is_some());
        assert!(native_frame(&bytes).is_none());
        assert!(frame(&bytes).is_none());
        for index in [146, 158, 170, 194, 218, 230, 290] {
            bytes[index] ^= 1;
            assert!(pixel_shift_frame(&bytes).is_none(), "changed byte {index}");
            bytes[index] ^= 1;
        }
    }

    #[test]
    #[ignore = "requires Sony RX0 and RX0 II fixtures"]
    fn rx0_full_frame_matches_the_tagged_default_of_the_rx0_ii() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        let original = std::fs::read(root.join("2409.ARW")).unwrap();
        let successor = std::fs::read(root.join("3355.ARW")).unwrap();
        let rx0 = native_frame(&original).unwrap();
        let rx0_ii = native_frame(&successor).unwrap();
        assert!(frame(&original).is_none());
        assert_eq!(frame(&successor), Some(rx0_ii));
        assert_eq!(rx0.default_crop, rx0_ii.default_crop);
        assert_eq!(rx0.sony_crop, rx0.default_crop);
        assert_eq!(rx0_ii.sony_crop.height, 2704);
    }

    #[test]
    fn rx0_requires_absent_crop_tags_and_matching_exif_and_maker_note() {
        let mut bytes = b"II*\0\x08\0\0\0".to_vec();
        directory(
            &mut bytes,
            &[
                (0x10f, 2, 5, 74),
                (0x110, 2, 8, 80),
                (0x112, 3, 1, 6),
                (0x14a, 4, 1, 168),
                (0x8769, 4, 1, 88),
            ],
        );
        bytes.extend(b"SONY\0\0DSC-RX0\0");
        directory(
            &mut bytes,
            &[
                (0x927c, 7, 38, 130),
                (0xa002, 4, 1, 4800),
                (0xa003, 4, 1, 3200),
            ],
        );
        directory(&mut bytes, &[(0xb001, 3, 1, 364), (0xb02b, 4, 2, 160)]);
        bytes.extend(3200u32.to_le_bytes());
        bytes.extend(4800u32.to_le_bytes());
        directory(
            &mut bytes,
            &[
                (0xfe, 4, 1, 0),
                (0x100, 3, 1, 4832),
                (0x101, 3, 1, 3224),
                (0x102, 3, 1, 12),
                (0x103, 3, 1, 32767),
                (0x106, 3, 1, 32803),
                (0x111, 4, 1, 336),
                (0x115, 3, 1, 1),
                (0x116, 3, 1, 3224),
                (0x117, 4, 1, 4832 * 3224),
                (0x11c, 3, 1, 1),
                (0x7000, 3, 1, 2),
                (0x7001, 3, 1, 1),
            ],
        );
        bytes.resize(336 + 4832 * 3224, 0);
        let parsed = native_frame(&bytes).unwrap();
        assert_eq!(parsed.orientation, 6);
        assert_eq!(parsed.default_crop, parsed.sony_crop);
        assert_eq!(
            parsed.default_crop,
            Area {
                x: 12,
                y: 12,
                width: 4800,
                height: 3200,
            }
        );
        assert!(frame(&bytes).is_none());
        assert!(native_frame(&bytes[..bytes.len() - 1]).is_none());
        for index in [
            86,  // model
            98,  // MakerNote offset
            110, // EXIF width
            122, // EXIF height
            140, // Sony model ID
            152, // FullImageSize offset
            160, // Sony height
            164, // Sony width
            190, // stored width
            202, // stored height
            214, // bit depth
            310, // RAW type
        ] {
            bytes[index] ^= 1;
            assert!(native_frame(&bytes).is_none(), "changed byte {index}");
            bytes[index] ^= 1;
        }
        for tag in [0xc61fu16, 0xc620, 0x74c7, 0x74c8] {
            bytes[314..316].copy_from_slice(&tag.to_le_bytes());
            assert!(native_frame(&bytes).is_none(), "partial tag {tag:#x}");
        }
    }

    #[test]
    fn native_frame_requires_consistent_exif_and_a_complete_cfa_strip() {
        let mut bytes = single_strip();
        let frame = native_frame(&bytes).unwrap();
        assert_eq!(frame.orientation, 8);
        assert_eq!(frame.sony_crop.height, 16);
        assert!(native_frame(&bytes[..bytes.len() - 1]).is_none());
        for index in [
            30,  // orientation
            80,  // EXIF output width
            110, // reduced image
            158, // compression
            206, // rows per strip
            218, // strip length
            230, // RAW type
            332, // selected height
        ] {
            bytes[index] ^= 1;
            assert!(native_frame(&bytes).is_none(), "changed byte {index}");
            bytes[index] ^= 1;
        }
        bytes[158..160].copy_from_slice(&1u16.to_le_bytes());
        bytes[230] = 0;
        assert!(native_frame(&bytes).is_none());
        bytes[218..222].copy_from_slice(&1536u32.to_le_bytes());
        bytes.resize(336 + 1536, 0);
        assert_eq!(native_frame(&bytes), Some(frame));
        bytes.copy_within(304..312, 336);
        bytes[242..246].copy_from_slice(&336u32.to_le_bytes());
        assert!(native_frame(&bytes).is_none());
    }

    #[test]
    fn type_six_requires_matching_ifd2_and_a_separate_raw_strip() {
        let mut bytes = b"II*\0\x08\0\0\0".to_vec();
        directory(
            &mut bytes,
            &[(0x10f, 2, 5, 50), (0x112, 3, 1, 1), (0x14a, 4, 1, 160)],
        );
        bytes[46] = 64; // IFD1
        bytes.extend(b"SONY\0");
        bytes.resize(64, 0);
        directory(&mut bytes, &[]);
        bytes[66] = 70; // IFD2
        directory(
            &mut bytes,
            &[
                (0x100, 3, 1, 7008),
                (0x101, 3, 1, 4672),
                (0x103, 3, 1, 7),
                (0x106, 3, 1, 6),
                (0x112, 3, 1, 1),
                (0x201, 4, 1, 360),
                (0x202, 4, 1, 4),
            ],
        );
        directory(
            &mut bytes,
            &[
                (0x100, 3, 1, 7040),
                (0x101, 3, 1, 4688),
                (0x103, 3, 1, 32766),
                (0x106, 3, 1, 32803),
                (0x111, 4, 1, 364),
                (0x117, 4, 1, 1),
                (0x7000, 3, 1, 6),
                (0xc61f, 4, 2, 300),
                (0xc620, 4, 2, 308),
                (0x74c7, 4, 2, 300),
                (0x74c8, 4, 2, 308),
            ],
        );
        bytes.resize(300, 0);
        for v in [12u32, 8, 7008, 4672] {
            bytes.extend(v.to_le_bytes());
        }
        bytes.resize(360, 0);
        bytes.extend([0xff, 0xd8, 0xff, 0xd9, 0]);
        assert_eq!(camera_jpeg(&bytes).unwrap().1, &bytes[360..364]);
        assert!(camera_jpeg(&bytes[..364]).is_none());
        for index in [
            66,  // IFD chain
            80,  // IFD2 width
            128, // IFD2 orientation
            140, // IFD2 offset overlaps the strip
            152, // IFD2 length overlaps the strip
            194, // compression
            242, // RAW type
            308, // default and Sony crop widths
        ] {
            bytes[index] ^= 1;
            assert!(camera_jpeg(&bytes).is_none(), "changed byte {index}");
            bytes[index] ^= 1;
        }
    }

    #[test]
    fn camera_and_default_areas_require_the_raw_sony_subdirectory() {
        let mut data = b"II*\0\x08\0\0\0".to_vec();
        directory(
            &mut data,
            &[(0x10f, 2, 5, 50), (0x112, 3, 1, 8), (0x14a, 4, 1, 56)],
        );
        data.extend(b"SONY\0\0");
        directory(
            &mut data,
            &[
                (0x100, 3, 1, 4928),
                (0x101, 3, 1, 3708),
                (0x106, 3, 1, 32803),
                (0xc61f, 4, 2, 146),
                (0xc620, 4, 2, 154),
                (0x74c7, 4, 2, 162),
                (0x74c8, 4, 2, 170),
            ],
        );
        for value in [12_u32, 18, 4896, 3672, 12, 478, 4896, 2752] {
            data.extend(value.to_le_bytes());
        }
        let parsed = frame(&data).unwrap();
        assert_eq!(parsed.orientation, 8);
        assert_eq!((parsed.width, parsed.height), (4928, 3708));
        assert_eq!(
            parsed.default_crop,
            Area {
                x: 12,
                y: 18,
                width: 4896,
                height: 3672
            }
        );
        assert_eq!(
            parsed.sony_crop,
            Area {
                x: 12,
                y: 478,
                width: 4896,
                height: 2752
            }
        );
        assert_eq!(frame(&data[..data.len() - 1]), None);
        data[50] = b'X';
        assert_eq!(frame(&data), None);
        data[50] = b'S';
        data[58 + 6 * 12 + 4] = 3;
        assert_eq!(frame(&data), None);
    }
}
