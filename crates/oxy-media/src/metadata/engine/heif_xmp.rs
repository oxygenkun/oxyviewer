//! Bounded HEIF primary-image XMP reads without opening a decoder context.

use std::io::{BufReader, Cursor, Read, Seek};

const LIMIT: u64 = 1024 * 1024;

/// Enable direct reads for the qualified Sony SHIF layout.
pub(super) fn read_shif(bytes: &[u8]) -> Option<String> {
    let mut reader = BufReader::new(Cursor::new(bytes));
    let ftyp = read_box(&mut reader, b"ftyp", 4096)?;
    if !ftyp.starts_with(b"SHIF")
        && !ftyp
            .get(8..)?
            .as_chunks::<4>()
            .0
            .iter()
            .any(|brand| brand == b"SHIF")
    {
        return None;
    }
    read_primary_xmp(&mut reader)
}

fn read_primary_xmp(reader: &mut BufReader<impl Read + Seek>) -> Option<String> {
    let meta = read_box(reader, b"meta", LIMIT)?;
    let meta = meta.strip_prefix(&[0; 4])?;
    let primary = child(meta, b"pitm")?.strip_prefix(&[0; 4])?;
    let primary = u16::from_be_bytes(primary.try_into().ok()?);
    let mut infos = child(meta, b"iinf")?.strip_prefix(&[0; 4])?;
    let count = take_number(&mut infos, 2)?;
    let mut item = None;
    for _ in 0..count {
        let (kind, info) = take_box(&mut infos)?;
        if kind != b"infe" || *info.first()? != 2 {
            return None;
        }
        if info.get(8..12)? != b"mime" {
            continue;
        }
        let mut strings = info.get(12..)?.split(|byte| *byte == 0);
        strings.next()?; // item name
        if strings.next()? != b"application/rdf+xml" {
            continue;
        }
        let id = u16::from_be_bytes(info.get(4..6)?.try_into().ok()?);
        if describes_primary(child(meta, b"iref")?, id, primary)? {
            // Defer ambiguous or encoded packets to the general reader.
            if item.replace(id).is_some()
                || !strings.next()?.is_empty()
                || info.get(6..8)? != [0; 2]
            {
                return None;
            }
        }
    }
    let bytes = read_item(reader, child(meta, b"iloc")?, u64::from(item?))?;
    String::from_utf8(bytes).ok()
}

fn read_box(reader: &mut impl Read, kind: &[u8; 4], limit: u64) -> Option<Vec<u8>> {
    let mut header = [0; 8];
    reader.read_exact(&mut header).ok()?;
    if &header[4..] != kind {
        return None;
    }
    let size = u64::from(u32::from_be_bytes(header[..4].try_into().ok()?));
    let size = size.checked_sub(8).filter(|size| *size <= limit)?;
    let mut body = vec![0; usize::try_from(size).ok()?];
    reader.read_exact(&mut body).ok()?;
    Some(body)
}

fn take_box<'a>(bytes: &mut &'a [u8]) -> Option<(&'a [u8], &'a [u8])> {
    let size = usize::try_from(take_number(bytes, 4)?.checked_sub(4)?).ok()?;
    let (item, rest) = bytes.split_at_checked(size)?;
    *bytes = rest;
    item.split_at_checked(4)
}

fn child<'a>(mut bytes: &'a [u8], wanted: &[u8; 4]) -> Option<&'a [u8]> {
    while !bytes.is_empty() {
        let (kind, body) = take_box(&mut bytes)?;
        if kind == wanted {
            return Some(body);
        }
    }
    None
}

fn describes_primary(refs: &[u8], item: u16, primary: u16) -> Option<bool> {
    let mut refs = refs.strip_prefix(&[0; 4])?;
    while !refs.is_empty() {
        let (kind, mut body) = take_box(&mut refs)?;
        if kind != b"cdsc" || take_number(&mut body, 2)? != u64::from(item) {
            continue;
        }
        let count = take_number(&mut body, 2)?;
        for _ in 0..count {
            if take_number(&mut body, 2)? == u64::from(primary) {
                return Some(true);
            }
        }
    }
    Some(false)
}

fn read_item(
    reader: &mut BufReader<impl Read + Seek>,
    iloc: &[u8],
    wanted: u64,
) -> Option<Vec<u8>> {
    let mut locations = iloc.strip_prefix(&[1, 0, 0, 0])?;
    let sizes = take_number(&mut locations, 2)?;
    let offset_size = (sizes >> 12) as usize;
    let length_size = ((sizes >> 8) & 15) as usize;
    let base_size = ((sizes >> 4) & 15) as usize;
    let index_size = (sizes & 15) as usize;
    let count = take_number(&mut locations, 2)?;
    for _ in 0..count {
        let id = take_number(&mut locations, 2)?;
        let method = take_number(&mut locations, 2)?;
        let reference = take_number(&mut locations, 2)?;
        let base = take_number(&mut locations, base_size)?;
        let count = take_number(&mut locations, 2)?;
        if id != wanted {
            let bytes = usize::try_from(count).ok()? * (index_size + offset_size + length_size);
            locations = locations.get(bytes..)?;
            continue;
        }
        if method != 0 || reference != 0 || count != 1 || length_size == 0 {
            return None;
        }
        take_number(&mut locations, index_size)?;
        let offset = base.checked_add(take_number(&mut locations, offset_size)?)?;
        let length = take_number(&mut locations, length_size)?;
        if length > LIMIT {
            return None;
        }
        let mut bytes = vec![0; usize::try_from(length).ok()?];
        let position = i64::try_from(reader.stream_position().ok()?).ok()?;
        reader
            .seek_relative(i64::try_from(offset).ok()?.checked_sub(position)?)
            .ok()?;
        reader.read_exact(&mut bytes).ok()?;
        return Some(bytes);
    }
    None
}

fn take_number(bytes: &mut &[u8], width: usize) -> Option<u64> {
    if width > 8 {
        return None;
    }
    let (value, rest) = bytes.split_at_checked(width)?;
    *bytes = rest;
    Some(value.iter().fold(0, |n, byte| (n << 8) | u64::from(*byte)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{SeekFrom, Write};

    fn bmff_box(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let size = u32::try_from(body.len() + 8).unwrap();
        [size.to_be_bytes().as_slice(), kind, body].concat()
    }

    #[test]
    fn reads_only_the_xmp_extent_describing_the_primary_image() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let packet = "<x:xmpmeta><rdf:Description xmp:Rating='4'/></x:xmpmeta>";
        let offset = 2 * 1024 * 1024_u32;
        let info = bmff_box(
            b"infe",
            b"\x02\0\0\x01\0\x0c\0\0mime\0application/rdf+xml\0\0",
        );
        let reference = bmff_box(b"cdsc", b"\0\x0c\0\x01\0\x07");
        let location = [
            b"\x01\0\0\0\x44\0\0\x01\0\x0c\0\0\0\0\0\x01".as_slice(),
            &offset.to_be_bytes(),
            &u32::try_from(packet.len()).unwrap().to_be_bytes(),
        ]
        .concat();
        let meta = [
            &[0; 4][..],
            &bmff_box(b"pitm", b"\0\0\0\0\0\x07"),
            &bmff_box(b"iinf", &[b"\0\0\0\0\0\x01".as_slice(), &info].concat()),
            &bmff_box(b"iref", &[&[0; 4][..], &reference].concat()),
            &bmff_box(b"iloc", &location),
        ]
        .concat();
        let shif = bmff_box(b"ftyp", b"heix\0\0\0\0SHIF");
        file.write_all(&shif).unwrap();
        file.write_all(&bmff_box(b"meta", &meta)).unwrap();
        file.seek(SeekFrom::Start(u64::from(offset))).unwrap();
        file.write_all(packet.as_bytes()).unwrap();
        assert_eq!(
            read_shif(&std::fs::read(file.path()).unwrap()),
            Some(packet.into())
        );

        file.seek(SeekFrom::Start(0)).unwrap();
        file.write_all(&bmff_box(b"ftyp", b"heix\0\0\0\0mif1"))
            .unwrap();
        assert_eq!(read_shif(&std::fs::read(file.path()).unwrap()), None);
        file.seek(SeekFrom::Start(0)).unwrap();
        file.write_all(&shif).unwrap();

        file.as_file().set_len(u64::from(offset)).unwrap();
        assert_eq!(read_shif(&std::fs::read(file.path()).unwrap()), None);
    }
}
