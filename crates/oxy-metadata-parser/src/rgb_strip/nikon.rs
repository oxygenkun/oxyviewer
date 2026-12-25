//! Nikon TIFF MakerNote 2.11. All JPEG offsets are relative to its own
//! TIFF header. An unrecognized preview layout leaves the RGB strip intact.

use crate::{
    core::Reader,
    jpeg::{self, Marker},
    tiff::{self, DataType, Ifd},
    xmp,
};
use std::ops::Range;

pub(super) fn preview<'a>(
    metadata: &'a [u8],
    primary: &Ifd<'_>,
    size: (u32, u32),
    icc: Option<&[u8]>,
) -> Option<&'a [u8]> {
    if !metadata.starts_with(b"II*\0")
        || primary.entry(271)?.as_ascii()? != "NIKON CORPORATION"
        || primary
            .entries
            .iter()
            .any(|e| matches!(e.tag, 33723 | 34377 | 37724))
    {
        return None;
    }
    let model = primary.entry(272)?.as_ascii()?;
    if !matches!(
        (model, size),
        ("NIKON D850", (8256, 5504)) | ("NIKON Z 6", (6048, 4024))
    ) {
        return None;
    }
    let firmware = primary.entry(305)?.as_ascii()?.trim_end();
    let packet = primary.entry(700)?;
    if packet.data_type != DataType::Byte || !camera_xmp(packet.data, model, firmware) {
        return None;
    }
    let exif_start = long(primary, 34665)?;
    let exif = directory(metadata, exif_start)?;
    let maker = exif.entry(0x927c)?;
    let area = metadata.subslice_range(maker.data)?;
    if maker.data_type != DataType::Undefined
        || maker.count > 64 * 1024 * 1024
        || area.end != metadata.len()
        || area.start < exif_start + 6 + 12 * exif.entries.len()
        || metadata.subslice_range(packet.data)?.end > exif_start
        || exif.next_ifd_offset != 0
    {
        return None;
    }
    let inner = maker.data.strip_prefix(b"Nikon\0\x02\x11\0\0")?;
    if !inner.starts_with(b"II*\0\x08\0\0\0") {
        return None;
    }
    let nikon = directory(inner, 8)?;
    let first = long(&nikon, 0x11)?;
    if first < 8 + 6 + 12 * nikon.entries.len()
        || nikon.next_ifd_offset != 0
        || nikon.entry(1)?.data != b"0211"
        || nikon.entry(4)?.as_ascii()?.trim_end() != "RGB"
        || !nikon
            .entries
            .iter()
            .all(|e| inner.subslice_range(e.data).is_some_and(|r| r.end <= first))
    {
        return None;
    }
    match (short(&nikon, 0x1e)?, short(&exif, 0xa001)?, icc) {
        (1, 1, None) => {}
        (2, 65535, Some(profile)) if profile.get(4..8)? == b"NKON" => {}
        _ => return None,
    }
    images(inner, first, size)
}

fn camera_xmp(packet: &[u8], model: &str, firmware: &str) -> bool {
    let Some((major, minor)) = firmware
        .strip_prefix("Ver.")
        .and_then(|s| s.split_once('.'))
    else {
        return false;
    };
    if !(1..=2).contains(&major.len())
        || minor.len() != 2
        || !major
            .bytes()
            .chain(minor.bytes())
            .all(|v| v.is_ascii_digit())
        || packet.len() > 16 * 1024
    {
        return false;
    }
    let Ok(xml) = std::str::from_utf8(packet) else {
        return false;
    };
    // Two packet delimiters, three paired wrapper elements and three
    // paired properties. Do not ignore extra blocks beyond the RDF tree.
    if !xml.starts_with("<?xpacket begin=")
        || !xml.ends_with(r#"<?xpacket end="w"?>"#)
        || xml.matches('<').count() != 14
    {
        return false;
    }
    let Ok(parsed) = xmp::parse_xmp(xml) else {
        return false;
    };
    let [tool, date, rating] = parsed.properties.as_slice() else {
        return false;
    };
    parsed
        .properties
        .iter()
        .all(|p| p.namespace == xmp::ns::XMP)
        && tool.name == "CreatorTool"
        && tool.value.as_str() == Some(format!("{model} {firmware}").as_str())
        && date.name == "CreateDate"
        && rating.name == "Rating"
}

fn directory(data: &[u8], offset: usize) -> Option<Ifd<'_>> {
    let count = usize::from(Reader::new(data).peek_u16(offset, false).ok()?);
    if !(1..=128).contains(&count)
        || !offset.is_multiple_of(2)
        || data.get(offset..)?.len() < 6 + 12 * count
    {
        return None;
    }
    let dir = tiff::parse_ifd(data, offset as u64, false, false).ok()?;
    (dir.entries.is_sorted_by(|a, b| a.tag < b.tag)
        && dir
            .entries
            .iter()
            .all(|e| e.count > 0 && e.value_size() == e.data.len() as u64))
    .then_some(dir)
}

fn long(ifd: &Ifd<'_>, tag: u16) -> Option<usize> {
    let entry = ifd.entry(tag)?;
    (entry.data_type == DataType::Long).then_some(entry.as_u32(false)? as usize)
}

fn short(ifd: &Ifd<'_>, tag: u16) -> Option<u16> {
    let entry = ifd.entry(tag)?;
    (entry.data_type == DataType::Short).then_some(entry.as_u16(false)?)
}

struct Image {
    directory: Range<usize>,
    payload: Range<usize>,
    next: usize,
}

fn image(data: &[u8], offset: usize, max_len: usize) -> Option<Image> {
    let dir = directory(data, offset)?;
    // Two resolution rationals follow the seven fields. Nikon pads the
    // directory by up to one word to align these values in the outer TIFF.
    let mut end = offset.checked_add(6 + 7 * 12)?;
    if dir.entries.len() != 7
        || short(&dir, 259)? != 6
        || short(&dir, 296)? != 2
        || short(&dir, 531)? != 2
    {
        return None;
    }
    for tag in [282, 283] {
        let field = dir.entry(tag)?;
        let (n, d) = field.as_rational(false)?;
        let range = data.subslice_range(field.data)?;
        if n == 0 || d == 0 || !matches!(range.start.checked_sub(end)?, 0 | 2) {
            return None;
        }
        end = range.end;
    }
    let start = long(&dir, 513)?;
    let len = long(&dir, 514)?;
    if len > max_len || start < end {
        return None;
    }
    Some(Image {
        directory: offset..end,
        payload: start..start.checked_add(len)?,
        next: dir.next_ifd_offset as usize,
    })
}

fn images(data: &[u8], first: usize, size: (u32, u32)) -> Option<&[u8]> {
    let small = image(data, first, 1024 * 1024)?;
    let full = image(data, small.next, 48 * 1024 * 1024)?;
    let medium = image(data, full.next, 8 * 1024 * 1024)?;
    // The second directory owns the last JPEG. The medium preview is
    // physically between the third directory and that full-size image.
    if small.payload.end > full.directory.start
        || full.directory.end > medium.directory.start
        || medium.payload.end > full.payload.start
        || medium.next != 0
    {
        return None;
    }
    jpeg_frame(data.get(small.payload)?, (640, 424))?;
    jpeg_frame(data.get(full.payload)?, size)?;
    jpeg_frame(data.get(medium.payload)?, (1620, 1080))
}

fn jpeg_frame(data: &[u8], size: (u32, u32)) -> Option<&[u8]> {
    if !data.starts_with(&[0xff, 0xd8]) || !data.ends_with(&[0xff, 0xd9]) {
        return None;
    }
    let header = jpeg::camera_header(&data[..data.len().min(4096)]).ok()?;
    let [_, quant, a, b, scan] = header.as_slice() else {
        return None;
    };
    let (frame, huffman) = match (a.marker, b.marker) {
        (Marker::Sof0, Marker::Dht) => (a, b),
        (Marker::Dht, Marker::Sof0) => (b, a),
        _ => return None,
    };
    let [8, yh, yl, xh, xl, 3, ..] = *frame.data else {
        return None;
    };
    let actual = (
        u16::from_be_bytes([xh, xl]) as u32,
        u16::from_be_bytes([yh, yl]) as u32,
    );
    (actual == size
        && quant.marker == Marker::Dqt
        && quant.data.len() == 130
        && huffman.data.len() == 416
        && frame.data.len() == 15
        && frame.chroma_subsampling() == Some("4:2:2")
        && scan.marker == Marker::Sos
        && scan.data.len() == 10
        && scan.data[0] == 3
        && scan.offset + 4 + scan.data.len() + 2 < data.len())
    .then_some(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_firmware_and_xmp_must_agree_and_have_no_edits() {
        let xml = r#"<?xpacket begin=""?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/"><xmp:CreatorTool>NIKON Z 6 Ver.02.10 </xmp:CreatorTool><xmp:CreateDate>2021-12-21T16:56:05.80</xmp:CreateDate><xmp:Rating>0</xmp:Rating></rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#;
        let accepts = |xml: &str| camera_xmp(xml.as_bytes(), "NIKON Z 6", "Ver.02.10");
        assert!(accepts(xml));
        assert!(!accepts(&xml.replace("Rating", "ModifyDate")));
        assert!(!accepts(&xml.replace("NIKON Z 6", "NX Studio")));
        assert!(!accepts(&xml.replace("Ver.02.10", "Ver.02.20")));
        assert!(!accepts(&xml.replace(
            "</rdf:Description>",
            "<xmp:MetadataDate>edited</xmp:MetadataDate></rdf:Description>"
        )));
        assert!(!accepts(&xml[..xml.len() - 1]));
        assert!(!camera_xmp(xml.as_bytes(), "NIKON Z 6", "Ver.editor"));
    }

    // Only the container and marker boundaries are under test here.
    fn put_image(data: &mut [u8], offset: usize, next: u32, start: u32, w: u16, h: u16) -> usize {
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xdb, 0, 132];
        jpeg.extend([0; 130]);
        jpeg.extend([0xff, 0xc4, 1, 162]);
        jpeg.extend([0; 416]);
        jpeg.extend([0xff, 0xc0, 0, 17, 8]);
        jpeg.extend(h.to_be_bytes());
        jpeg.extend(w.to_be_bytes());
        jpeg.extend([3, 1, 0x21, 0, 2, 0x11, 1, 3, 0x11, 1]);
        jpeg.extend([
            0xff, 0xda, 0, 12, 3, 1, 0, 2, 17, 3, 17, 0, 63, 0, 1, 0xff, 0xd9,
        ]);
        let dpi = offset as u32 + 90;
        let mut dir = 7_u16.to_le_bytes().to_vec();
        for (tag, kind, value) in [
            (259, 3, 6),
            (282, 5, dpi),
            (283, 5, dpi + 8),
            (296, 3, 2),
            (513, 4, start),
            (514, 4, jpeg.len() as u32),
            (531, 3, 2),
        ] {
            dir.extend(u16::to_le_bytes(tag));
            dir.extend(u16::to_le_bytes(kind));
            dir.extend(1_u32.to_le_bytes());
            dir.extend(value.to_le_bytes());
        }
        for n in [next, 300, 1, 300, 1] {
            dir.extend(n.to_le_bytes());
        }
        data[offset..offset + dir.len()].copy_from_slice(&dir);
        let end = start as usize + jpeg.len();
        data[start as usize..end].copy_from_slice(&jpeg);
        end
    }

    #[test]
    fn validates_all_directories_before_borrowing_only_the_third_payload() {
        let mut data = [0_u8; 4096];
        put_image(&mut data, 32, 1024, 256, 640, 424);
        let end = put_image(&mut data, 1024, 1152, 3072, 8256, 5504);
        let medium = put_image(&mut data, 1152, 0, 2048, 1620, 1080);
        let get = |d: &[u8]| images(d, 32, (8256, 5504)).is_some();
        let preview = images(&data, 32, (8256, 5504)).unwrap();
        assert!(std::ptr::eq(preview, &data[2048..medium]));
        assert!(images(&data, 32, (6048, 4024)).is_none());
        assert!(!get(&data[..end - 1]));
        for (offset, value) in [
            (32 + 10, 1_u32),      // compression
            (32 + 86, 32),         // IFD cycle
            (1024 + 86, 0),        // missing third directory
            (1152 + 86, 32),       // unexpected fourth directory
            (1024 + 58, 2048),     // full and medium alias
            (1152 + 58, 1152),     // JPEG overlaps directory
            (1152 + 70, u32::MAX), // impossible length
        ] {
            let mut bad = data;
            bad[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert!(!get(&bad), "offset {offset}");
        }
        for offset in [256, 2048, 3072, medium - 1, end - 1] {
            let mut bad = data;
            bad[offset] ^= 1;
            assert!(!get(&bad));
        }
    }
}
