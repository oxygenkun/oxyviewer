//! Bounded Canon CR3 HDR-PQ camera images. Borrow the selected HEVC sample
//! without decoding or scanning other tracks for marker strings.

use crate::core::Reader;

#[derive(Debug)]
pub struct Preview<'a> {
    pub coded: (u32, u32),
    pub active: (u32, u32),
    pub config: &'a [u8],
    pub color: &'a [u8],
    pub pixels: &'a [u8],
    pub payload: &'a [u8],
}

#[derive(Debug)]
pub struct Grid<'a> {
    pub active: (u32, u32),
    pub tile: (u32, u32),
    pub config: &'a [u8],
    pub color: &'a [u8],
    pub pixels: &'a [u8],
    /// Row-major samples, with four-byte HEVC NAL lengths.
    pub items: Vec<&'a [u8]>,
}

const PREVIEW_UUID: &[u8] = b"\xea\xf4\x2b\x5e\x1c\x98\x4b\x88\xb9\xfb\xb7\xdc\x40\x6e\x4d\x16";
const HEADER_LIMIT: usize = 8 * 1024 * 1024;

struct Container<'a> {
    moov: &'a [u8],
    preview: Option<&'a [u8]>,
    mdat: &'a [u8],
    offset: usize,
}

fn atom<'a>(r: &mut Reader<'a>) -> Option<([u8; 4], &'a [u8])> {
    let len = r.read_u32_be().ok()?;
    let name = r.read_bytes(4).ok()?.try_into().ok()?;
    let size = if len == 1 {
        usize::try_from(r.read_u64_be().ok()?)
            .ok()?
            .checked_sub(16)?
    } else {
        (len as usize).checked_sub(8)?
    };
    Some((name, r.read_bytes(size).ok()?))
}

fn take<'a>(r: &mut Reader<'a>, kind: &[u8; 4]) -> Option<&'a [u8]> {
    let (name, body) = atom(r)?;
    (&name == kind).then_some(body)
}

// Only the terminal mdat may extend beyond the bounded box header area.
fn container(data: &[u8]) -> Option<Container<'_>> {
    let mut r = Reader::new(data);
    let brand = take(&mut r, b"ftyp")?;
    if !brand.starts_with(b"crx ") || !(12..=256).contains(&brand.len()) {
        return None;
    }
    let moov = take(&mut r, b"moov")?;
    let mut preview = None;
    for _ in 0..32 {
        if r.position() > HEADER_LIMIT {
            return None;
        }
        let (kind, body) = atom(&mut r)?;
        match &kind {
            b"uuid" if body.starts_with(PREVIEW_UUID) => {
                if preview.replace(body.get(16..)?).is_some() {
                    return None;
                }
            }
            b"mdat" if r.remaining() == 0 && !body.is_empty() && !moov.is_empty() => {
                return Some(Container {
                    moov,
                    preview,
                    mdat: body,
                    offset: data.len() - body.len(),
                });
            }
            b"uuid" | b"free" => {}
            _ => return None,
        }
    }
    None
}

fn pair(r: &mut Reader<'_>) -> Option<(u32, u32)> {
    Some((r.read_u16_be().ok()?.into(), r.read_u16_be().ok()?.into()))
}

fn padding(r: &mut Reader<'_>) -> Option<()> {
    if r.remaining() == 0 {
        return Some(());
    }
    let pad = take(r, b"free")?;
    (r.remaining() == 0 && pad.len() <= 7 && pad.iter().all(|b| *b == 0)).then_some(())
}

fn ue(bits: &mut impl Iterator<Item = u8>) -> Option<u32> {
    let mut zeros = 0;
    while bits.next()? == 0 {
        zeros += 1;
        if zeros > 16 {
            return None;
        }
    }
    let value = (0..zeros).try_fold(1u32, |v, _| Some((v << 1) | u32::from(bits.next()?)))?;
    Some(value - 1)
}

// Verify the hvcC parameter arrays and read the single-layer SPS far
// enough to bound decoder allocation before passing the sample to ImageIO.
fn configuration(config: &[u8], coded: (u32, u32)) -> Option<()> {
    let mut r = Reader::new(config);
    let head = r.read_bytes(23).ok()?;
    if config.len() > 4096
        || head[0] != 1
        || head[1] & 31 != 4
        || head[16..] != [0xfe, 0xfa, 0xfa, 0, 0, 15, 3]
    {
        return None;
    }
    for kind in [32, 33, 34] {
        if r.read_bytes(3).ok()? != [0x80 | kind, 0, 1] {
            return None;
        }
        let len = r.read_u16_be().ok()?;
        let unit = r.read_bytes(usize::from(len)).ok()?;
        if unit.len() < 4 || !unit.starts_with(&[kind << 1, 1]) {
            return None;
        }
        if kind == 32 {
            let profile = unit.windows(3).filter(|w| *w != [0, 0, 3]).map(|w| w[2]);
            if !unit.starts_with(&[64, 1, 12, 1, 255, 255])
                || !profile.skip(4).take(12).eq(head[1..13].iter().copied())
            {
                return None;
            }
        } else if kind == 33 {
            let mut body = unit.windows(3).filter(|w| *w != [0, 0, 3]).map(|w| w[2]);
            if body.next()? != 1 || !body.by_ref().take(12).eq(head[1..13].iter().copied()) {
                return None;
            }
            let mut bits = body.flat_map(|b| (0..8).rev().map(move |i| (b >> i) & 1));
            if ue(&mut bits)? != 0 || ue(&mut bits)? != 2 {
                return None;
            }
            let size = (ue(&mut bits)?, ue(&mut bits)?);
            // Some Canon previews declare 1080 display rows in CISZ but
            // store 1088 rows in the HEVC frame.
            if size.0 != coded.0
                || size.1 != coded.1.next_multiple_of(16)
                || bits.next()? != 0
                || ue(&mut bits)? != 2
                || ue(&mut bits)? != 2
            {
                return None;
            }
        } else if unit[2] & 0xc0 != 0xc0 {
            return None; // PPS 0 referring to SPS 0
        }
    }
    (r.remaining() == 0).then_some(())
}

struct Properties<'a> {
    coded: (u32, u32),
    config: &'a [u8],
    color: &'a [u8],
    pixels: &'a [u8],
}

fn properties<'a>(r: &mut Reader<'a>) -> Option<Properties<'a>> {
    let dimensions = take(r, b"CISZ")?.strip_prefix(&[0; 4])?;
    let mut size = Reader::new(dimensions);
    let coded = (size.read_u32_be().ok()?, size.read_u32_be().ok()?);
    if size.remaining() != 0 || !(1..=4096).contains(&coded.0) || !(1..=4096).contains(&coded.1) {
        return None;
    }
    let config = take(r, b"hvcC")?;
    configuration(config, coded)?;
    let color = take(r, b"colr")?;
    let pixels = take(r, b"pixi")?;
    if color != b"nclx\0\x09\0\x10\0\x09\x80" || pixels != [0, 0, 0, 0, 3, 10, 10, 10] {
        return None;
    }
    Some(Properties {
        coded,
        config,
        color,
        pixels,
    })
}

// Each IMGD or grid item contains one IDR picture. Do not search its
// entropy stream, and keep the NAL lengths for HEIF.
fn picture<'a>(r: &mut Reader<'a>) -> Option<&'a [u8]> {
    let len = r.read_u32_be().ok()? as usize;
    if len > HEADER_LIMIT {
        return None;
    }
    let sample = r.read_bytes(len).ok()?;
    let mut units = Reader::new(sample);
    for i in 0..4 {
        let length = units.read_u32_be().ok()? as usize;
        let unit = units.read_bytes(length).ok()?;
        if unit.len() < 4
            || !unit.starts_with(&[38, 1])
            || (unit[2] & 0x80 != 0) != (i == 0)
            || unit[2] & 0x20 == 0
        {
            return None;
        }
    }
    (units.remaining() == 0).then_some(sample)
}

/// Locate the single camera preview under Canon's top-level UUID. All
/// returned slices borrow from the input; the active rectangle starts at 0,0.
pub fn preview(data: &[u8]) -> Option<Preview<'_>> {
    let uuid = container(data)?
        .preview?
        .strip_prefix(&1u64.to_be_bytes())?;
    let mut outer = Reader::new(uuid);
    let mut body = Reader::new(take(&mut outer, b"PRVW")?);
    if outer.remaining() != 0
        || body.read_u32_be().ok()? != 1 << 24
        || body.read_u16_be().ok()? != 2
    {
        return None;
    }
    let active = pair(&mut body)?;
    if body.read_u16_be().ok()? != u16::MAX || body.read_u32_be().ok()? as usize != body.remaining()
    {
        return None;
    }
    let Properties {
        coded,
        config,
        color,
        pixels,
    } = properties(&mut body)?;
    if active.0 == 0
        || active.1 == 0
        || coded.0.checked_sub(active.0)? >= 64
        || coded.1.checked_sub(active.1)? >= 64
    {
        return None;
    }
    let mut image = Reader::new(take(&mut body, b"IMGD")?);
    let payload = picture(&mut image)?;
    if image.remaining() != 0 {
        return None;
    }
    padding(&mut body)?;
    Some(Preview {
        coded,
        active,
        config,
        color,
        pixels,
        payload,
    })
}

// Named, direct children only. The first track is Canon's camera
// rendering; never promote a later sensor or metadata track.
fn child<'a>(parent: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    let mut r = Reader::new(parent);
    let mut found = None;
    for _ in 0..32 {
        if r.remaining() == 0 {
            return found;
        }
        let (key, body) = atom(&mut r)?;
        if &key == kind {
            if kind == b"trak" {
                return Some(body);
            }
            if found.replace(body).is_some() {
                return None;
            }
        }
    }
    None
}

fn sample<'a>(table: &[u8], source: &Container<'a>) -> Option<&'a [u8]> {
    // One sample, one chunk, sample description 1. Reject competing offset
    // or compact size tables, even if the first table looked plausible.
    let single = 1u32.to_be_bytes();
    let stsc = child(table, b"stsc")?;
    if stsc != [[0; 4], single, single, single, single].as_flattened()
        || child(table, b"stts")? != [[0; 4], single, single, single].as_flattened()
    {
        return None;
    }
    let mut boxes = Reader::new(table);
    while boxes.remaining() > 0 {
        if matches!(&atom(&mut boxes)?.0, b"stco" | b"stz2") {
            return None;
        }
    }
    let offset = child(table, b"co64")?.strip_prefix(&1u64.to_be_bytes())?;
    if u64::from_be_bytes(offset.try_into().ok()?) != source.offset as u64 {
        return None;
    }
    let bytes = child(table, b"stsz")?.strip_prefix(&[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1])?;
    let length = u32::from_be_bytes(bytes.try_into().ok()?) as usize;
    if length > 64 * 1024 * 1024 {
        return None;
    }
    source.mdat.get(..length)
}

/// Canon's full camera rendering is stored in a single CRAW sample with
/// row-major HEVC tiles. Padding is confined to the right and bottom.
pub fn full(data: &[u8]) -> Option<Grid<'_>> {
    let source = container(data)?;
    let track = child(source.moov, b"trak")?;
    let header = child(track, b"tkhd")?;
    if header.len() != 84 || header[..4] != [0, 0, 0, 7] || header[12..16] != 1u32.to_be_bytes() {
        return None;
    }
    let media = child(track, b"mdia")?;
    if child(media, b"hdlr")?.get(8..12)? != b"vide" {
        return None;
    }
    let table = child(child(media, b"minf")?, b"stbl")?;
    let desc = child(table, b"stsd")?.strip_prefix(&1u64.to_be_bytes())?;
    let mut desc = Reader::new(desc);
    let entry = take(&mut desc, b"CRAW")?;
    if desc.remaining() != 0
        || entry.get(..8)? != 1u64.to_be_bytes()
        || entry.get(78..82)? != [0, 4, 0, 0]
    {
        return None;
    }
    let mut props = Reader::new(entry.get(82..)?);
    let mut hevc = Reader::new(take(&mut props, b"HEVC")?.strip_prefix(&1u32.to_be_bytes())?);
    padding(&mut props)?;
    let mut grid = Reader::new(take(&mut hevc, b"GRID")?);
    if grid.read_u32_be().ok()? != 0 {
        return None;
    }
    let count = grid.read_u32_be().ok()?;
    if !(1..=64).contains(&count) || grid.read_u16_be().ok()? != 0 {
        return None;
    }
    let rows = u32::from(grid.read_u8().ok()?) + 1;
    let cols = u32::from(grid.read_u8().ok()?) + 1;
    let active = pair(&mut grid)?;
    let Properties {
        coded: tile,
        config,
        color,
        pixels,
    } = properties(&mut hevc)?;
    if grid.remaining() != 0
        || hevc.remaining() != 0
        || active != pair(&mut Reader::new(entry.get(24..28)?))?
        || header[76..80] != (active.0 << 16).to_be_bytes()
        || header[80..84] != (active.1 << 16).to_be_bytes()
        || count != rows * cols
        || active.0.div_ceil(tile.0) != cols
        || active.1.div_ceil(tile.1) != rows
        || u64::from(tile.0) * u64::from(tile.1) * u64::from(count) > 64 * 1024 * 1024
    {
        return None;
    }
    let mut stream = Reader::new(sample(table, &source)?);
    let mut items = Vec::with_capacity(count as usize);
    for _ in 0..count {
        items.push(picture(&mut stream)?);
    }
    (stream.remaining() == 0).then_some(Grid {
        active,
        tile,
        config,
        color,
        pixels,
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        [&((8 + body.len()) as u32).to_be_bytes()[..], kind, body].concat()
    }

    // Minimal parameter-set prefixes for a 1632 x 1088 4:2:2 10-bit image.
    // The slice bodies are opaque to the parser.
    fn properties_bytes() -> Vec<u8> {
        let mut config = vec![
            1, 4, 8, 0, 0, 0, 157, 32, 0, 0, 0, 0, 120, 240, 0, 252, 254, 250, 250, 0, 0, 15, 3,
        ];
        let vps = [
            64, 1, 12, 1, 255, 255, 4, 8, 0, 0, 3, 0, 157, 32, 0, 0, 3, 0, 0, 120, 112, 36,
        ];
        let sps = [
            66, 1, 1, 4, 8, 0, 0, 3, 0, 157, 32, 0, 0, 3, 0, 0, 120, 176, 3, 48, 128, 17, 4, 217,
            94,
        ];
        for unit in [&vps[..], &sps, &[68, 1, 192, 115]] {
            config.extend([0x80 | unit[0] >> 1, 0, 1, 0, unit.len() as u8]);
            config.extend(unit);
        }
        [
            boxed(b"CISZ", b"\0\0\0\0\0\0\x06\x60\0\0\x04\x40"),
            boxed(b"hvcC", &config),
            boxed(b"colr", b"nclx\0\x09\0\x10\0\x09\x80"),
            boxed(b"pixi", &[0, 0, 0, 0, 3, 10, 10, 10]),
        ]
        .concat()
    }

    fn image() -> Vec<u8> {
        let mut data = 32u32.to_be_bytes().to_vec();
        for flag in [0xac, 0x26, 0x2d, 0x34] {
            data.extend([0, 0, 0, 4, 38, 1, flag, 85]);
        }
        data
    }

    fn position(data: &[u8], needle: &[u8]) -> usize {
        data.windows(needle.len())
            .position(|w| w == needle)
            .unwrap()
    }

    #[test]
    fn preview_requires_canon_owner_matching_properties_and_one_complete_picture() {
        let props = [properties_bytes(), boxed(b"IMGD", &image())].concat();
        let mut header = vec![1, 0, 0, 0, 0, 2, 6, 84, 4, 56, 255, 255];
        header.extend((props.len() as u32).to_be_bytes());
        header.extend(props);
        let preview_box = boxed(b"PRVW", &header);
        let uuid = boxed(
            b"uuid",
            &[PREVIEW_UUID, &1u64.to_be_bytes(), &preview_box].concat(),
        );
        let mut data = [
            boxed(b"ftyp", b"crx \0\0\0\x01crx "),
            boxed(b"moov", &[1]),
            uuid.clone(),
            boxed(b"mdat", &preview_box),
        ]
        .concat();
        let view = preview(&data).unwrap();
        assert_eq!(view.active, (1620, 1080));
        assert_eq!(view.coded, (1632, 1088));
        assert_eq!(view.payload, &image()[4..]);
        for len in 0..data.len() {
            assert!(preview(&data[..len]).is_none());
        }
        for (marker, offset) in [
            (PREVIEW_UUID, 0),
            (b"PRVW", 9),
            (b"PRVW", 19),
            (b"CISZ", 15),
            (b"hvcC", 21),
            (b"colr", 11),
            (b"pixi", 11),
            (b"IMGD", 7),
            (b"IMGD", 12),
            (b"IMGD", 22),
        ] {
            let pos = position(&data, marker) + offset;
            data[pos] ^= 128;
            assert!(preview(&data).is_none(), "{marker:?} + {offset}");
            data[pos] ^= 128;
        }
        let pos = position(&data, PREVIEW_UUID) - 8;
        data.splice(pos..pos, uuid);
        assert!(preview(&data).is_none());
    }

    #[test]
    fn grid_requires_matching_track_dimensions_sample_bounds_and_tile_count() {
        let mut tkhd = [0; 84];
        tkhd[3] = 7;
        tkhd[15] = 1;
        tkhd[76..].copy_from_slice(&[12, 168, 0, 0, 4, 56, 0, 0]);
        let mut entry = vec![0; 82];
        entry[7] = 1;
        entry[24..28].copy_from_slice(&[12, 168, 4, 56]);
        entry[79] = 4;
        let mut hevc = 1u32.to_be_bytes().to_vec();
        hevc.extend(boxed(
            b"GRID",
            &[0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 1, 12, 168, 4, 56],
        ));
        hevc.extend(properties_bytes());
        entry.extend(boxed(b"HEVC", &hevc));
        let mut desc = 1u64.to_be_bytes().to_vec();
        desc.extend(boxed(b"CRAW", &entry));
        let table = [
            boxed(b"stsd", &desc),
            boxed(
                b"stsc",
                &[0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1],
            ),
            boxed(b"stts", &[0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1]),
            boxed(b"stsz", &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 72]),
            boxed(b"co64", &[0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]),
        ]
        .concat();
        let media = [
            boxed(b"hdlr", b"\0\0\0\0\0\0\0\0vide"),
            boxed(b"minf", &boxed(b"stbl", &table)),
        ]
        .concat();
        let track = [boxed(b"tkhd", &tkhd), boxed(b"mdia", &media)].concat();
        let mut data = [
            boxed(b"ftyp", b"crx \0\0\0\x01crx "),
            boxed(b"moov", &boxed(b"trak", &track)),
        ]
        .concat();
        let offset = data.len() + 8;
        let pos = position(&data, b"co64") + 12;
        data[pos..pos + 8].copy_from_slice(&(offset as u64).to_be_bytes());
        data.extend(boxed(b"mdat", &[image(), image()].concat()));
        let grid = full(&data).unwrap();
        assert_eq!(grid.active, (3240, 1080));
        assert_eq!(grid.tile, (1632, 1088));
        assert_eq!(grid.items, [&image()[4..], &image()[4..]]);
        for (marker, offset) in [
            (b"tkhd", 80),
            (b"CRAW", 28),
            (b"GRID", 11),
            (b"GRID", 15),
            (b"co64", 19),
            (b"stsc", 23),
            (b"stsz", 19),
            (b"mdat", 7),
            (b"mdat", 43),
            (b"mdat", 44),
        ] {
            let pos = position(&data, marker) + offset;
            data[pos] ^= 1;
            assert!(full(&data).is_none(), "{marker:?} + {offset}");
            data[pos] ^= 1;
        }
    }
}
