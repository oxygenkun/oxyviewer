//! Compact Nikon camera XMP carried beside a JPEG multi-picture index.
//! The general XMP edit check must still reject arbitrary CreatorTool values.
use super::{JpegRange, mpf_entries, unique};
use crate::{
    jpeg,
    tiff::{self, DataType},
};

/// Return only the three linked ranges of a matching camera packet. The caller
/// checks image boundaries and the full-HD child's header before decoding.
pub fn nikon_mpf_ranges(prefix: &[u8], source_length: u64) -> Option<[JpegRange; 3]> {
    let segments = jpeg::camera_header(prefix).ok()?;
    let [soi, exif, packet, index, quant, a, b, scan] = segments.as_slice() else {
        return None;
    };
    if soi.offset != 0
        || index.marker_byte != 0xe2
        || !index.data.starts_with(b"MPF\0")
        || quant.marker_byte != 0xdb
        || scan.marker_byte != 0xda
    {
        return None;
    }
    let (width, height) = baseline_size(a, b)?;
    let data = exif.exif_tiff_data()?;
    let header = tiff::parse_header(data).ok()?;
    if header.bigtiff || header.big_endian {
        return None;
    }
    let root = tiff::parse_ifd(data, header.ifd0_offset, false, false).ok()?;
    let text = |tag| {
        unique(&root, tag, DataType::Ascii)?
            .as_ascii()
            .map(|s| s.trim_end_matches(' '))
    };
    let model = text(0x0110)?;
    let version = text(0x0131)?.strip_prefix("Ver.")?;
    let pointer = unique(&root, tiff::exif::TAG_EXIF_IFD_POINTER, DataType::Long)?.as_u32(false)?;
    let exif = tiff::parse_ifd(data, pointer.into(), false, false).ok()?;
    let size = |tag| unique(&exif, tag, DataType::Short)?.as_u16(false);
    let date = unique(&exif, 0x9003, DataType::Ascii)?.as_ascii()?;
    let fraction = unique(&exif, 0x9291, DataType::Ascii)?.as_ascii()?;
    let camera = text(0x010f)? == "NIKON CORPORATION"
        && (1..=8).contains(&unique(&root, 0x0112, DataType::Short)?.as_u16(false)?)
        && size(0xa002)? == width
        && size(0xa003)? == height
        && text(0x0132)? == date
        && matches_packet(packet.xmp_data()?, model, version, date, fraction);
    if !camera {
        return None;
    }
    let entries = mpf_entries(&index.data[4..], (index.offset + 8) as u64, source_length).ok()?;
    let [primary, vga, hd] = entries.as_slice() else {
        return None;
    };
    (primary.attribute == 0xa003_0000
        && primary.dependents == [2, 3]
        && vga.attribute == 0x4001_0001
        && vga.dependents == [0, 0]
        && hd.attribute == 0x4001_0002
        && hd.dependents == [0, 0]
        && primary.range.length > prefix.len() as u64
        && hd.range.offset + hd.range.length == source_length)
        .then_some([primary.range, vga.range, hd.range])
}

const PACKET_START: &str = concat!(
    "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>",
    r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#,
    r#"<rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/"><xmp:CreatorTool>"#,
);

fn matches_packet(xml: &[u8], model: &str, version: &str, date: &str, fraction: &str) -> bool {
    let Ok(xml) = std::str::from_utf8(xml) else {
        return false;
    };
    // Require the complete in-camera packet. Never ignore extra properties,
    // development instructions, a second description or an editor toolkit.
    let Some((creator, rest)) = xml
        .strip_prefix(PACKET_START)
        .and_then(|body| body.split_once("</xmp:CreatorTool><xmp:CreateDate>"))
    else {
        return false;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    let Some((major, minor)) = version.split_once('.') else {
        return false;
    };
    if !model.starts_with("NIKON ")
        || !model
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'_'))
        || !digits(major)
        || !digits(minor)
        || minor.len() != 2
        || major.len() > 2
        || creator.trim_end_matches(' ') != format!("{model} Ver.{version}")
        || date.len() != 19
        || !date.is_ascii()
        || fraction.len() != 2
        || !digits(fraction)
        || !date.bytes().enumerate().all(|(i, c)| match i {
            4 | 7 | 13 | 16 => c == b':',
            10 => c == b' ',
            _ => c.is_ascii_digit(),
        })
    {
        return false;
    }
    let timestamp = format!(
        "{}T{}.{fraction}",
        date[..10].replace(':', "-"),
        &date[11..]
    );
    rest.strip_prefix(&timestamp)
        .and_then(|s| s.strip_prefix("</xmp:CreateDate><xmp:Rating>"))
        .and_then(|s| s.split_once("</xmp:Rating> </rdf:Description></rdf:RDF></x:xmpmeta>"))
        .is_some_and(|(rating, tail)| {
            matches!(rating, "-1" | "0" | "1" | "2" | "3" | "4" | "5")
                && tail.trim_start_matches([' ', '\n', '\r']) == r#"<?xpacket end="w"?>"#
        })
}

fn baseline_size(a: &jpeg::Segment<'_>, b: &jpeg::Segment<'_>) -> Option<(u16, u16)> {
    let frame = match (a.marker_byte, b.marker_byte) {
        (0xc0, 0xc4) => a,
        (0xc4, 0xc0) => b,
        _ => return None,
    };
    let &[8, h, y, w, x, 3, 1, 0x21, 0, 2, 0x11, 1, 3, 0x11, 1] = frame.data else {
        return None;
    };
    Some((u16::from_be_bytes([w, x]), u16::from_be_bytes([h, y])))
}

/// The child inherits the camera orientation and sRGB. Its only metadata
/// is a padded EXIF segment containing the two dimensions, with no transforms.
pub fn nikon_mpf_thumbnail_header(prefix: &[u8]) -> bool {
    let Ok(header) = jpeg::camera_header(prefix) else {
        return false;
    };
    let [soi, exif, quant, a, b, scan] = header.as_slice() else {
        return false;
    };
    if soi.offset != 0
        || quant.marker_byte != 0xdb
        || scan.marker_byte != 0xda
        || baseline_size(a, b) != Some((1620, 1080))
    {
        return false;
    }
    let Some(tiff) = exif.exif_tiff_data() else {
        return false;
    };
    // Root IFD at 8, one ExifIFD pointer to 28. SHORT (1620, 1080).
    const DIMENSIONS: &[u8] =
        b"II*\0\x08\0\0\0\x01\0i\x87\x04\0\x01\0\0\0\x1c\0\0\0\0\0\0\0\0\0\x02\0\
        \x02\xa0\x03\0\x01\0\0\0T\x06\0\0\x03\xa0\x03\0\x01\0\0\x008\x04\0\0\0\0\0\0";
    exif.data.len() == 65532
        && tiff
            .strip_prefix(DIMENSIONS)
            .is_some_and(|padding| padding.iter().all(|&b| b == 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_packet_requires_the_exif_identity_time_and_no_edits() {
        let xml = format!(
            "{PACKET_START}NIKON Z 8 Ver.01.00   </xmp:CreatorTool>\
             <xmp:CreateDate>2023-05-27T19:25:06.71</xmp:CreateDate>\
             <xmp:Rating>0</xmp:Rating> </rdf:Description></rdf:RDF></x:xmpmeta>  <?xpacket end=\"w\"?>"
        );
        let accepts = |text: &str| {
            matches_packet(
                text.as_bytes(),
                "NIKON Z 8",
                "01.00",
                "2023:05:27 19:25:06",
                "71",
            )
        };
        assert!(accepts(&xml));
        for (from, to) in [
            ("Z 8", "Z 9"),
            ("Ver.01.00", "Ver.02.00"),
            ("06.71", "06.70"),
            ("<xmp:Rating>", "<crs:Crop>1</crs:Crop><xmp:Rating>"),
            ("</rdf:Description>", "</rdf:Description><rdf:Description/>"),
            ("<?xpacket end=", "edited<?xpacket end="),
        ] {
            assert!(!accepts(&xml.replace(from, to)), "{to}");
        }
        assert!(!accepts(&xml[..xml.len() - 1]));
    }

    #[test]
    #[ignore = "requires the local Nikon Z8 camera fixture"]
    fn nikon_camera_headers_reject_mismatched_and_edited_metadata() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/DSC_0293.JPG");
        let bytes = std::fs::read(path).unwrap();
        let primary = &bytes[..128 * 1024];
        let length = bytes.len() as u64;
        let [_, vga, hd] = nikon_mpf_ranges(primary, length).unwrap();
        assert!(nikon_mpf_ranges(primary, length + 1).is_none());
        let headers = jpeg::camera_header(primary).unwrap();
        let child = |range: JpegRange| &bytes[range.offset as usize..][..68 * 1024];
        assert!(!nikon_mpf_thumbnail_header(child(vga)));
        assert!(nikon_mpf_thumbnail_header(child(hd)));
        assert!(!nikon_mpf_thumbnail_header(&child(hd)[..65536]));
        let mut changed = child(hd).to_vec();
        changed[128] = 1;
        assert!(!nikon_mpf_thumbnail_header(&changed));
        for key in [
            "NIKON Z 8 Ver.",
            "2023-05-27T",
            "NIKON CORPORATION",
            "Ver.01.00",
        ] {
            let mut changed = primary.to_vec();
            let offset = primary
                .windows(key.len())
                .position(|s| s == key.as_bytes())
                .unwrap();
            changed[offset] = b'X';
            assert!(nikon_mpf_ranges(&changed, length).is_none(), "{key}");
        }
        let mut edited = primary.to_vec();
        let start = headers[2].offset + 4 + headers[2].data.len() - 200;
        edited[start..start + 10].copy_from_slice(b"<crs:Crop>");
        assert!(nikon_mpf_ranges(&edited, length).is_none());
    }
}
