//! The single-stream FUJIFILM FlashPix preview layout. Other FlashPix
//! directories, fragmented streams and extensions are deliberately unsupported.

use super::{JpegRange, unique};
use crate::{
    jpeg::{self, App1Kind},
    tiff::{self, DataType},
};

/// Recognize the 11648 × 8736 GFX camera layout and its embedded 640 × 480
/// preview. Callers must independently check color and XMP edit history.
/// The embedded scan has no orientation of its own.
pub fn fuji_gfx_preview(prefix: &[u8], orientation: u16) -> Option<JpegRange> {
    let header = jpeg::camera_header(prefix).ok()?;
    let [soi, exif, rest @ ..] = header.as_slice() else {
        return None;
    };
    if soi.offset != 0 || !camera_exif(exif.exif_tiff_data()?, orientation)? {
        return None;
    }
    let rest = match rest {
        [xmp, rest @ ..] if xmp.app1_kind() == Some(App1Kind::Xmp) => rest,
        _ => rest,
    };
    // The exact sequence excludes additional metadata, including duplicate
    // EXIF, other MP images and conflicting color or crop declarations.
    if !rest
        .iter()
        .map(|s| s.marker_byte)
        .eq([0xe2, 0xe2, 0xe2, 0xc4, 0xdb, 0xdd, 0xc0, 0xda])
        || !baseline_422(rest[6].data, 11648, 8736)
    {
        return None;
    }
    let range = stream_range(rest[0].data, rest[1].data, rest[2].data, rest[2].offset + 4)?;
    let child = prefix
        .get(range.offset as usize..)?
        .get(..range.length as usize)?;
    let markers = jpeg::camera_header(child).ok()?;
    (markers
        .iter()
        .map(|s| s.marker_byte)
        .eq([0xd8, 0xc4, 0xdb, 0xc0, 0xda])
        && baseline_422(markers[3].data, 640, 480)
        && jpeg::scan_entropy_coded_data(child, markers[4].offset + 4 + markers[4].data.len())
            == child.len() - 2)
        .then_some(range)
}

fn baseline_422(data: &[u8], width: u16, height: u16) -> bool {
    let [w, x] = width.to_be_bytes();
    let [h, y] = height.to_be_bytes();
    data == [8, h, y, w, x, 3, 1, 0x21, 0, 2, 0x11, 1, 3, 0x11, 1]
}

fn camera_exif(data: &[u8], orientation: u16) -> Option<bool> {
    let header = tiff::parse_header(data).ok()?;
    let be = header.big_endian;
    let root = tiff::parse_ifd(data, header.ifd0_offset, be, false).ok()?;
    let ascii = |tag| unique(&root, tag, DataType::Ascii)?.as_ascii();
    let model = ascii(0x0110)?;
    let version = ascii(0x0131)?
        .strip_prefix("Digital Camera ")?
        .strip_prefix(model)?
        .strip_prefix(" Ver")?;
    let thumb = tiff::parse_ifd(data, root.next_ifd_offset, be, false).ok()?;
    let pointer = unique(&root, tiff::exif::TAG_EXIF_IFD_POINTER, DataType::Long)?.as_u32(be)?;
    let exif = tiff::parse_ifd(data, pointer.into(), be, false).ok()?;
    Some(
        !header.bigtiff
            && ascii(0x010f)? == "FUJIFILM"
            && matches!(
                model,
                "GFX 100" | "GFX100 II" | "GFX100RF" | "GFX100S" | "GFX100S II"
            )
            && matches!(
                version.as_bytes(),
                [b'0'..=b'9', b'.', b'0'..=b'9', b'0'..=b'9']
            )
            && (1..=8).contains(&orientation)
            && unique(&root, 0x0112, DataType::Short)?.as_u16(be)? == orientation
            && unique(&thumb, 0x0112, DataType::Short)?.as_u16(be)? == orientation
            && unique(&exif, 0xa002, DataType::Long)?.as_u32(be)? == 11648
            && unique(&exif, 0xa003, DataType::Long)?.as_u32(be)? == 8736,
    )
}

// Contents list: FUJIFILM storage (including its class ID), 37-byte Property
// stream, then the variable big-endian stream length and the Preview name.
const DIRECTORY: &[u8; 93] = b"FPXR\0\0\x01\0\x03\xff\xff\xff\xff\0\
    /\0F\0U\0J\0I\0F\0I\0L\0M\0\0\0\
    \x9b\x5c\x69\x99\x8f\x83\x6c\x83\x77\x42\x32\x38\x28\x07\x01\x3f\
    \0\0\0\x25\0/\0F\0U\0J\0I\0F\0I\0L\0M\0/\0P\0r\0o\0p\0e\0r\0t\0y\0\0\0";
const PREVIEW_NAME: &[u8; 37] = b"\0/\0F\0U\0J\0I\0F\0I\0L\0M\0/\0P\0r\0e\0v\0i\0e\0w\0\0\0";

// Both streams start at offset zero. Property encodes width 640 and height 480.
const PROPERTY: &[u8; 50] = b"FPXR\0\0\x02\0\x01\0\0\0\0\
    \x01\x01\0\0\x02\x01\0\0\0\0\0\0\0\x02\x80\
    \x01\x01\0\0\0\0\0\0\x01\xe0\0\0\0\0\0\0\0\0\0\0\0\0";
const PREVIEW: &[u8; 13] = b"FPXR\0\0\x02\0\x02\0\0\0\0";
const LEADING_ZEROS: usize = 47;

// The strict JPEG header parser already guarantees adjacent segments,
// lengths within u16 and offsets inside the bounded prefix.
fn stream_range(
    directory: &[u8],
    property: &[u8],
    payload: &[u8],
    offset: usize,
) -> Option<JpegRange> {
    let bytes = directory
        .strip_prefix(DIRECTORY)?
        .strip_suffix(PREVIEW_NAME)?;
    let size = u32::from_be_bytes(bytes.try_into().ok()?) as usize;
    let stream = payload.strip_prefix(PREVIEW)?;
    if property != PROPERTY || stream.len() != size {
        return None;
    }
    let data = stream.strip_prefix(&[0; LEADING_ZEROS])?;
    let padding = data.iter().rev().take(64).position(|&b| b != 0)?;
    let jpeg = &data[..data.len() - padding];
    if !jpeg.starts_with(b"\xff\xd8") || !jpeg.ends_with(b"\xff\xd9") {
        return None;
    }
    Some(JpegRange {
        offset: (offset + PREVIEW.len() + LEADING_ZEROS) as u64,
        length: jpeg.len() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const JPEG: &[u8] = b"\xff\xd8sample\xff\xd9";

    fn segments(padding: usize) -> [Vec<u8>; 3] {
        let size = LEADING_ZEROS + JPEG.len() + padding;
        let mut directory = DIRECTORY.to_vec();
        directory.extend((size as u32).to_be_bytes());
        directory.extend(PREVIEW_NAME);
        let mut preview = PREVIEW.to_vec();
        preview.resize(60, 0);
        preview.extend(JPEG);
        preview.resize(60 + JPEG.len() + padding, 0);
        [directory, PROPERTY.to_vec(), preview]
    }

    fn parse([directory, property, preview]: &[Vec<u8>; 3]) -> Option<JpegRange> {
        stream_range(directory, property, preview, 65668)
    }

    #[test]
    fn returns_only_the_jpeg_with_bounded_zero_padding() {
        for padding in [0, 37, 63] {
            assert_eq!(
                parse(&segments(padding)),
                Some(JpegRange {
                    offset: 65728,
                    length: JPEG.len() as u64,
                })
            );
        }
        assert_eq!(parse(&segments(64)), None);
    }

    #[test]
    fn rejects_other_directories_dimensions_lengths_offsets_and_envelopes() {
        for (part, position) in [
            (0, 8),
            (0, 34),
            (0, 53),
            (0, 96),
            (0, 125),
            (1, 8),
            (1, 12),
            (1, 27),
            (1, 37),
            (2, 8),
            (2, 12),
            (2, 59),
            (2, 60),
            (2, 60 + JPEG.len() - 1),
            (2, 60 + JPEG.len()),
        ] {
            let mut parts = segments(1);
            parts[part][position] ^= 1;
            assert_eq!(parse(&parts), None, "part {part} byte {position}");
        }
    }

    #[test]
    fn rejects_every_truncated_segment() {
        let parts = segments(0);
        for (index, segment) in parts.iter().enumerate() {
            for end in 0..segment.len() {
                let mut truncated = parts.clone();
                truncated[index].truncate(end);
                assert_eq!(parse(&truncated), None);
            }
        }
    }
}
