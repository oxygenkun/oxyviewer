//! Bounded RAF frame metadata, independent of the embedded preview pixels.
//! Directory tags follow LibRaw's metadata/fuji.cpp (parse_fuji).

use crate::{
    core::Reader,
    tiff::{self, DataType, Ifd, IfdEntry},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Standard,
    /// A validated 6×6 X-Trans filter pattern.
    XTrans,
    /// Single tightly packed sensor strip with a 1 KiB FujiIFD header.
    PackedBayer {
        bits: u32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame<'a> {
    pub model: &'a str,
    pub layout: Layout,
    pub sensor: (u32, u32),
    pub origin: (u32, u32),
    pub crop: (u32, u32),
    pub orientation: u16,
}

// Tag 0x131 is in sensor coordinates. The unpacked and compressed sensor
// layouts can start on different rows of the same six-row filter pattern.
const X_TRANS: [[u8; 6]; 6] = [
    [1, 0, 2, 1, 2, 0],
    [2, 1, 1, 0, 1, 1],
    [0, 1, 1, 2, 1, 1],
    [1, 2, 0, 1, 0, 2],
    [0, 1, 1, 2, 1, 1],
    [2, 1, 1, 0, 1, 1],
];

fn x_trans_pattern(bytes: &[u8]) -> bool {
    bytes.len() == 36
        && (0..6).any(|offset| {
            bytes
                .as_chunks::<6>()
                .0
                .iter()
                .eq(X_TRANS.iter().cycle().skip(offset).take(6))
        })
}

fn field<'a, 'b>(dir: &'a Ifd<'b>, tag: u16) -> Option<&'a IfdEntry<'b>> {
    let mut matches = dir.entries.iter().filter(|entry| entry.tag == tag);
    let value = matches.next()?;
    matches.next().is_none().then_some(value)
}

#[cfg(feature = "jpeg")]
fn camera_size(jpeg: &[u8]) -> Option<(u32, u32)> {
    use crate::jpeg::{self, Marker};
    if !jpeg.ends_with(&[0xff, 0xd9]) {
        return None;
    }
    let segments = jpeg::camera_header(jpeg).ok()?;
    let mut frames = segments.iter().filter(|s| s.marker.is_sof());
    let frame = frames.next()?;
    let scan = segments.last()?;
    if frames.next().is_some()
        || frame.marker != Marker::Sof0
        || frame.data.len() != 15
        || frame.data[0] != 8
        || frame.data[5] != 3
        || scan.marker != Marker::Sos
        || scan.data.len() != 10
        || scan.data[0] != 3
        || scan.offset + 4 + scan.data.len() + 2 >= jpeg.len()
        || segments
            .iter()
            .filter(|s| s.exif_tiff_data().is_some())
            .count()
            != 1
    {
        return None;
    }
    pair(&frame.data[1..5])
}

#[cfg(not(feature = "jpeg"))]
fn camera_size(_jpeg: &[u8]) -> Option<(u32, u32)> {
    None
}

/// Require the EXIF identity to match the enclosing RAF header. Where
/// the aspect tag differs, also check the recorded preview in two places.
fn orientation(jpeg: &[u8], model: &str, expected: Option<(u32, u32)>) -> Option<u16> {
    let app = jpeg.strip_prefix(b"\xff\xd8\xff\xe1")?;
    let len = Reader::new(app).read_u16_be().ok()?;
    let data = app.get(2..usize::from(len))?.strip_prefix(b"Exif\0\0")?;
    let header = tiff::parse_header(data).ok()?;
    let be = header.big_endian;
    let dir = tiff::parse_ifd(data, header.ifd0_offset, be, false).ok()?;
    let tag = field(&dir, 0x112)?;
    if header.bigtiff
        || field(&dir, 0x10f)?.as_ascii()? != "FUJIFILM"
        || field(&dir, 0x110)?.as_ascii()? != model
        || tag.data_type != DataType::Short
    {
        return None;
    }
    if let Some(expected) = expected {
        let long = |dir: &Ifd<'_>, tag| {
            field(dir, tag)
                .filter(|v| v.data_type == DataType::Long)?
                .as_u32(be)
        };
        let offset = long(&dir, 0x8769)?;
        let exif = tiff::parse_ifd(data, u64::from(offset), be, false).ok()?;
        if (long(&exif, 0xa002)?, long(&exif, 0xa003)?) != expected
            || camera_size(jpeg)? != expected
        {
            return None;
        }
    }
    tag.as_u16(be).filter(|n| (1..=8).contains(n))
}

/// The raw block has its own little-endian FujiIFD preceding the sensor strip.
fn sensor(raw: &[u8], packed: bool) -> Option<((u32, u32), u32)> {
    let data = raw.get(..if packed { 1024 } else { 2048 })?;
    if !data.starts_with(b"II*\0") {
        return None;
    }
    let root = tiff::parse_ifd(
        data,
        tiff::parse_header(data).ok()?.ifd0_offset,
        false,
        false,
    )
    .ok()?;
    let offset = field(&root, 0xf000)
        .filter(|tag| tag.data_type == DataType::Ifd)?
        .as_u32(false)?;
    let dir = tiff::parse_ifd(data, u64::from(offset), false, false).ok()?;
    let long = |tag| {
        field(&dir, tag)
            .filter(|v| v.data_type == DataType::Long)?
            .as_u32(false)
    };
    let size = (long(0xf001)?, long(0xf002)?);
    let bits = long(0xf003)?;
    let length = long(0xf008)?;
    if long(0xf007)? as usize != data.len()
        || length == 0
        || length as usize != raw.len() - data.len()
    {
        return None;
    }
    if packed {
        // The directory describes a row in 32-bit words. Prove the full
        // strip size independently, including its last row, before accepting
        // the shorter header or 12-bit packing.
        let words = long(0xf005)?;
        if !matches!(bits, 12 | 14)
            || long(0xf004)? != 4
            || long(0xf006)? != 1
            || long(0xf009)? != 0
            || words.checked_mul(32)? != size.0.checked_mul(bits)?
            || words.checked_mul(4)?.checked_mul(size.1)? != length
        {
            return None;
        }
    } else if !matches!(bits, 14 | 16) {
        return None;
    }
    Some((size, bits))
}

// Directory pairs are big-endian height/width or top/left.
fn pair(field: &[u8]) -> Option<(u32, u32)> {
    let [a, b, c, d] = field.try_into().ok()?;
    Some((
        u16::from_be_bytes([c, d]).into(),
        u16::from_be_bytes([a, b]).into(),
    ))
}

// Cross-check 14-bit X-Trans storage independently of the two directories.
// LibRaw decoders/fuji_compressed.cpp: six rows per line, with a per-block
// quantization table only in lossy files.
fn x_trans_strip(raw: &[u8], (width, height): (u32, u32)) -> Option<()> {
    let strip = raw.get(2048..)?;
    if width.checked_mul(height)?.checked_mul(2)? as usize == strip.len() {
        return Some(());
    }
    let mut r = Reader::new(strip);
    let blocks = width.div_ceil(768);
    let lines = height / 6;
    let [b'I', b'S', lossless @ 0..=1, 16, 14] = *r.read_bytes(5).ok()? else {
        return None;
    };
    if !(1..=16).contains(&blocks)
        || height != lines * 6
        || pair(r.read_bytes(4).ok()?)? != (blocks * 768, height)
        || u32::from(r.read_u16_be().ok()?) != width
        || r.read_u16_be().ok()? != 768
        || u32::from(r.read_u8().ok()?) != blocks
        || u32::from(r.read_u16_be().ok()?) != lines
    {
        return None;
    }
    let mut bytes = 16 + (blocks * 4).next_multiple_of(16);
    if lossless == 0 {
        bytes += blocks * lines.next_multiple_of(16);
    }
    for _ in 0..blocks {
        let size = r.read_u32_be().ok()?;
        if size == 0 {
            return None;
        }
        bytes = bytes.checked_add(size)?;
    }
    (bytes as usize == strip.len()).then_some(())
}

/// Only return a frame when the raw IFD and RAF directory independently
/// agree on the sensor grid and the crop matches its declared aspect ratio.
pub fn frame(data: &[u8]) -> Option<Frame<'_>> {
    parse(data, false)
}

/// Verify the native sensor output only. An independently confirmed
/// 3:2 camera frame may coexist with a different shooting aspect (0x115).
/// This does not supply coordinates for an additional aspect crop.
pub fn native_frame(data: &[u8]) -> Option<Frame<'_>> {
    parse(data, true)
}

fn parse(data: &[u8], native: bool) -> Option<Frame<'_>> {
    if !data.starts_with(b"FUJIFILMCCD-RAW 0201") {
        return None;
    }
    let model = std::str::from_utf8(data.get(28..60)?)
        .ok()?
        .trim_end_matches('\0');
    let mut header = Reader::new(data);
    header.seek(84);
    let mut end = 108;
    let mut block = || {
        let start = header.read_u32_be().ok()? as usize;
        let length = header.read_u32_be().ok()? as usize;
        if start < end {
            return None;
        }
        end = start.checked_add(length)?;
        data.get(start..end)
    };
    let jpeg = block()?;
    let directory = block()?;
    let raw = block()?;
    if directory.len() > 128 * 1024 {
        return None;
    }
    let mut reader = Reader::new(directory);
    let count = reader.read_u32_be().ok()?;
    if count > 255 {
        return None;
    }
    let (mut full, mut origin, mut crop, mut ratio) = (None, None, None, None);
    let (mut landscape, mut portrait, mut mosaic, mut packing) = (None, None, None, None);
    let mut window = [None; 3];
    let mut duplicate = false;
    let mut x_trans = false;
    for _ in 0..count {
        let tag = reader.read_u16_be().ok()?;
        let len = reader.read_u16_be().ok()?;
        let field = reader.read_bytes(usize::from(len)).ok()?;
        let target = match tag {
            0x100 => &mut full,
            0x110 => &mut origin,
            0x111 => &mut crop,
            0x115 => &mut ratio,
            0x131 => {
                if x_trans || !x_trans_pattern(field) {
                    return None;
                }
                x_trans = true;
                continue;
            }
            _ => {
                // Auxiliary fields must agree when used as corroboration.
                let slot = match tag {
                    0x112 => &mut portrait,
                    0x113 => &mut landscape,
                    0x117..=0x119 => &mut window[usize::from(tag - 0x117)],
                    0x130 => &mut mosaic,
                    0x141 => &mut packing,
                    _ => continue,
                };
                duplicate |= slot.replace(field).is_some();
                continue;
            }
        };
        if target.replace(pair(field)?).is_some() {
            return None;
        }
    }
    let packed = !x_trans && model.starts_with('X') && mosaic == Some(&[10, 11, 9, 8][..]);
    let (sensor, bits) = sensor(raw, packed)?;
    let (x, y) = origin?;
    let (w, h) = crop?;
    let (rw, rh) = ratio?;
    if reader.remaining() != 0
        || full? != sensor
        || x + w > sensor.0
        || y + h > sensor.1
        || w == 0
        || h == 0
        || rw == 0
        || rh == 0
    {
        return None;
    }
    let mismatch = w * rh != h * rw;
    if mismatch && !native {
        return None;
    }
    if (packed || mismatch)
        && (duplicate
            || pair(landscape?)? != (w, h)
            || pair(portrait?)? != (h, w)
            || pair(packing?)? != (bits * 3, bits))
    {
        return None;
    }
    if x_trans && (mismatch || sensor == (6048, 4038)) {
        if bits != 14 {
            return None;
        }
        x_trans_strip(raw, sensor)?;
    }
    let expected = if mismatch {
        // The 0x111 rectangle, both dimension pairs (0x112, 0x113),
        // and the camera JPEG all describe the complete recorded area.
        // Require the exact sensor mode and its window, never infer a
        // centered crop from 0x115 alone.
        let mode = (model, sensor, (x, y), (w, h), (rw, rh));
        match mode {
            ("X-T200", (6016, 4014), (8, 7), (6000, 4000), (16, 9))
                if packed && bits == 14 && window == [None; 3] =>
            {
                Some((1920, 1280))
            }
            ("X-T50", (7872, 5196), (12, 21), (7728, 5152), (5, 4))
                if x_trans
                    && bits == 14
                    && mosaic? == [12; 4]
                    && pair(window[0]?)? == (0, 0)
                    && pair(window[1]?)? == (0, 0)
                    && pair(window[2]?)? == (w, h) =>
            {
                Some((4416, 2944))
            }
            _ => return None,
        }
    } else {
        None
    };
    let layout = if packed {
        Layout::PackedBayer { bits }
    } else if x_trans {
        Layout::XTrans
    } else {
        Layout::Standard
    };
    Some(Frame {
        model,
        layout,
        sensor,
        origin: (x, y),
        crop: (w, h),
        orientation: orientation(jpeg, model, expected)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ifd(data: &mut Vec<u8>, fields: &[(u16, u16, u32, u32)]) {
        data.extend((fields.len() as u16).to_le_bytes());
        for &(tag, kind, count, value) in fields {
            data.extend(tag.to_le_bytes());
            data.extend(kind.to_le_bytes());
            data.extend(count.to_le_bytes());
            data.extend(value.to_le_bytes());
        }
        data.extend([0; 4]);
    }

    fn sample(patterns: &[&[u8]]) -> Vec<u8> {
        sample_with_storage(patterns, None)
    }

    fn sample_with_storage(patterns: &[&[u8]], packed: Option<u16>) -> Vec<u8> {
        let (model, (w, h), (x, y), (cw, ch), (rw, rh)) = if packed.is_some() {
            (b"X-A5\0\0\0", (64, 46), (8, 7), (48, 32), (3, 2))
        } else if patterns.is_empty() {
            (
                b"GFX 100",
                (11808u16, 8754u16),
                (8, 7),
                (11648, 8736),
                (4, 3),
            )
        } else {
            (b"X-Pro3\0", (6384, 4182), (6, 13), (6240, 4160), (3, 2))
        };
        let mut bytes = b"FUJIFILMCCD-RAW 0201".to_vec();
        bytes.resize(28, 0);
        bytes.extend(model);
        bytes.resize(148, 0);
        let jpeg = bytes.len();
        bytes.extend(b"\xff\xd8\xff\xe1\0\x4bExif\0\0II*\0\x08\0\0\0");
        ifd(
            &mut bytes,
            &[(0x10f, 2, 9, 50), (0x110, 2, 8, 59), (0x112, 3, 1, 8)],
        );
        bytes.extend(b"FUJIFILM\0");
        bytes.extend(model);
        bytes.extend(b"\0\xff\xd9");
        let directory = bytes.len();
        let mut tags = vec![
            (0x100u16, h, w),
            (0x110, y, x),
            (0x111, ch, cw),
            (0x115, rh, rw),
        ];
        if let Some(bits) = packed {
            tags.extend([
                (0x112, cw, ch),
                (0x113, ch, cw),
                (0x130, 0x0a0b, 0x0908),
                (0x141, bits, bits * 3),
            ]);
        }
        bytes.extend(((tags.len() + patterns.len()) as u32).to_be_bytes());
        for (id, a, b) in tags {
            for word in [id, 4, a, b] {
                bytes.extend(word.to_be_bytes());
            }
        }
        for pattern in patterns {
            bytes.extend(0x131u16.to_be_bytes());
            bytes.extend((pattern.len() as u16).to_be_bytes());
            bytes.extend_from_slice(pattern);
        }
        let raw = bytes.len();
        bytes.extend(b"II*\0\x08\0\0\0");
        ifd(&mut bytes, &[(0xf000, 13, 1, 26)]);
        let bits = u32::from(packed.unwrap_or(14));
        let mut fields = vec![
            (0xf001, 4, 1, w.into()),
            (0xf002, 4, 1, h.into()),
            (0xf003, 4, 1, bits),
        ];
        let (start, length) = if packed.is_some() {
            let words = u32::from(w) * bits / 32;
            fields.extend([
                (0xf004, 4, 1, 4),
                (0xf005, 4, 1, words),
                (0xf006, 4, 1, 1),
                (0xf009, 4, 1, 0),
            ]);
            (1024, words * 4 * u32::from(h))
        } else {
            (2048, 16)
        };
        fields.extend([(0xf007, 4, 1, start), (0xf008, 4, 1, length)]);
        ifd(&mut bytes, &fields);
        bytes.resize(raw + (start + length) as usize, 0);
        let fields = [
            jpeg,
            directory - jpeg,
            directory,
            raw - directory,
            raw,
            bytes.len() - raw,
        ];
        for (slot, n) in bytes[84..108].as_chunks_mut::<4>().0.iter_mut().zip(fields) {
            *slot = (n as u32).to_be_bytes();
        }
        bytes
    }

    #[test]
    fn packed_bayer_needs_exact_row_and_strip_sizes_and_consistent_frame_tags() {
        for bits in [12, 14] {
            let mut data = sample_with_storage(&[], Some(bits));
            let parsed = frame(&data).unwrap();
            assert_eq!(parsed.layout, Layout::PackedBayer { bits: bits.into() });
            assert_eq!(parsed.crop, (48, 32));
            let reader = Reader::new(&data);
            let dir = reader.peek_u32(92, true).unwrap() as usize;
            let raw = reader.peek_u32(100, true).unwrap() as usize;
            // The X-T200 can declare 16:9 despite both frame pairs being
            // 3:2. The additional storage proof cannot resolve this conflict.
            data[dir + 32..dir + 36].copy_from_slice(&[0, 9, 0, 16]);
            assert!(frame(&data).is_none());
            assert!(native_frame(&data).is_none());
            data[dir + 32..dir + 36].copy_from_slice(&[0, 2, 0, 3]);
            for offset in [
                dir + 34,  // aspect ratio
                dir + 43,  // transposed crop
                dir + 51,  // crop
                dir + 59,  // layout
                dir + 65,  // bit depth
                raw + 60,  // FujiIFD bit depth
                raw + 84,  // words per row
                raw + 96,  // packing
                raw + 120, // strip offset
                raw + 132, // strip length
            ] {
                data[offset] ^= 1;
                assert!(frame(&data).is_none(), "changed byte {offset}");
                data[offset] ^= 1;
            }
            // Even a length consistent with the outer header must account
            // for every packed row.
            let short = (data.len() - raw - 4) as u32;
            data.truncate(raw + short as usize);
            data[104..108].copy_from_slice(&short.to_be_bytes());
            data[raw + 132..raw + 136].copy_from_slice(&(short - 1024).to_le_bytes());
            assert!(frame(&data).is_none());
        }
    }

    #[test]
    fn compressed_strip_validates_the_declared_grid_and_every_block() {
        for lossless in [0, 1] {
            let mut raw = vec![0; 2048];
            raw.extend([
                b'I', b'S', lossless, 16, 14, 0, 6, 6, 0, 4, 128, 3, 0, 2, 0, 1,
            ]);
            raw.extend(16u32.to_be_bytes());
            raw.extend(32u32.to_be_bytes());
            let tables = if lossless == 0 { 32 } else { 0 };
            raw.resize(2048 + 32 + tables + 48, 0);
            assert!(x_trans_strip(&raw, (1152, 6)).is_some());
            assert!(x_trans_strip(&raw[..raw.len() - 1], (1152, 6)).is_none());
            for offset in [0, 2, 3, 4, 6, 7, 10, 11, 13, 15, 19, 23] {
                raw[2048 + offset] ^= 1;
                assert!(x_trans_strip(&raw, (1152, 6)).is_none(), "changed {offset}");
                raw[2048 + offset] ^= 1;
            }
        }
    }

    #[cfg(feature = "jpeg")]
    #[test]
    fn shooting_aspect_can_only_establish_native_detail_with_matching_camera_evidence() {
        let fixtures =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for (file, expected) in [("3899.RAF", (6000, 4000)), ("7807.RAF", (7728, 5152))] {
            let path = fixtures.join(file);
            if !path.is_file() {
                continue;
            }
            let mut bytes = std::fs::read(path).unwrap();
            assert!(frame(&bytes).is_none());
            assert_eq!(native_frame(&bytes).unwrap().crop, expected);
            let r = Reader::new(&bytes);
            let jpeg = r.peek_u32(84, true).unwrap() as usize;
            let end = jpeg + r.peek_u32(88, true).unwrap() as usize;
            let dir = r.peek_u32(92, true).unwrap() as usize;
            let segments = crate::jpeg::camera_header(&bytes[jpeg..end]).unwrap();
            let sof = segments.iter().find(|s| s.marker.is_sof()).unwrap().offset;
            let mut changes = vec![jpeg + sof + 7, end - 1];
            let mut d = Reader::new(&bytes[dir..]);
            for _ in 0..d.read_u32_be().unwrap() {
                let tag = d.read_u16_be().unwrap();
                let len = d.read_u16_be().unwrap();
                if matches!(tag,0x110..=0x113 | 0x115 | 0x117..=0x119 | 0x130 | 0x141) {
                    changes.push(dir + d.position());
                }
                d.skip(len.into()).unwrap();
            }
            for pos in changes {
                bytes[pos] ^= 1;
                assert!(native_frame(&bytes).is_none(), "{file} changed {pos}");
                bytes[pos] ^= 1;
            }
        }
    }

    #[test]
    fn x_trans_requires_one_complete_filter_pattern() {
        let mut rows = X_TRANS;
        for _ in 0..2 {
            let pattern = rows.as_flattened();
            let data = sample(&[pattern]);
            let frame = frame(&data).unwrap();
            assert_eq!(frame.layout, Layout::XTrans);
            assert_eq!(frame.crop, (6240, 4160));
            rows.rotate_left(1);
        }
        let pattern = rows.as_flattened();
        assert!(frame(&sample(&[pattern, pattern])).is_none());
        assert!(frame(&sample(&[&pattern[..35]])).is_none());
        rows[0][0] ^= 1;
        assert!(frame(&sample(&[rows.as_flattened()])).is_none());
    }

    #[test]
    fn checks_both_sensor_descriptions_and_the_embedded_exif() {
        let mut data = sample(&[]);
        let parsed = frame(&data).unwrap();
        assert_eq!(parsed.layout, Layout::Standard);
        assert_eq!(parsed.orientation, 8);
        assert_eq!(parsed.sensor, (11808, 8754));
        assert_eq!(parsed.origin, (8, 7));
        assert_eq!(parsed.crop, (11648, 8736));
        assert!(frame(&data[..data.len() - 1]).is_none());
        let reader = Reader::new(&data);
        let dir = reader.peek_u32(92, true).unwrap() as usize;
        let raw = reader.peek_u32(100, true).unwrap() as usize;
        for offset in [
            28,            // model mismatch
            92,            // directory offset
            148 + 12 + 42, // EXIF orientation
            dir + 3,       // field count
            dir + 10,      // sensor width
            dir + 21,      // duplicate origin tag
            dir + 24,      // crop height
            dir + 35,      // aspect
            raw + 36,      // independent FujiIFD width
            raw + 84,      // raw strip length
        ] {
            data[offset] ^= 1;
            assert!(frame(&data).is_none(), "changed byte {offset}");
            data[offset] ^= 1;
        }
    }
}
