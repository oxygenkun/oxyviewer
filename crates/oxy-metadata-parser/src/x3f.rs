//! X3F 4.x (Quattro) directory and camera-rendered JPEG.
//! Section layout: https://github.com/LibRaw/LibRaw/blob/master/internal/x3f_tools.h

use crate::jpeg::{self, Marker, Segment};

/// Return the full camera JPEG without section alignment bytes. The X3F
/// header, SECi dimensions and JPEG SOF must agree. Entropy decoding stays
/// with the consumer. Never search raw sensor data for JPEG markers.
pub fn x3f_jpeg(bytes: &[u8]) -> Option<&[u8]> {
    Some(image(bytes)?.jpeg)
}

pub(super) struct Image<'a> {
    jpeg: &'a [u8],
    pub(super) segments: Vec<Segment<'a>>,
}

fn word(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

pub(super) fn image(data: &[u8]) -> Option<Image<'_>> {
    const HEADER: usize = 52;
    const SECTION_VERSION: u32 = 2 << 16;
    if !data.starts_with(b"FOVb") || word(data, 4)? >> 16 != 4 {
        return None;
    }
    let size = (word(data, 40)?, word(data, 44)?);
    if size.0 == 0 || size.1 == 0 {
        return None;
    }
    let trailer = data.len().checked_sub(4)?;
    let offset = word(data, trailer)? as usize;
    let directory = data.get(offset..trailer)?;
    if offset < HEADER || !directory.starts_with(b"SECd") || word(directory, 4)? != SECTION_VERSION
    {
        return None;
    }
    let count = word(directory, 8)? as usize;
    if !(1..=50).contains(&count) || directory.len() != 12 + count * 12 {
        return None;
    }
    let mut candidate = None;
    for entry in directory[12..].as_chunks::<12>().0 {
        let start = word(entry, 0)? as usize;
        let len = word(entry, 4)? as usize;
        let end = start.checked_add(len)?;
        if start < HEADER || len < 8 || end > offset {
            return None;
        }
        if &entry[8..] != b"IMA2" {
            continue;
        }
        let section = data.get(start..end)?;
        if !section.starts_with(b"SECi") || word(section, 4)? != SECTION_VERSION {
            return None;
        }
        if (word(section, 8)?, word(section, 12)?) != (2, 18)
            || (word(section, 16)?, word(section, 20)?) != size
        {
            continue;
        }
        if candidate.is_some() || word(section, 24)? != 0 {
            return None;
        }
        candidate = Some(&section[28..]);
    }
    let payload = candidate?;
    if payload.len() > 64 * 1024 * 1024 {
        return None;
    }
    // Quattro sections may be zero-aligned to the next 32-byte boundary.
    let padding = payload
        .iter()
        .rev()
        .take(32)
        .take_while(|&&b| b == 0)
        .count();
    let jpeg = &payload[..payload.len() - padding];
    if !jpeg.starts_with(&[0xff, 0xd8]) || !jpeg.ends_with(&[0xff, 0xd9]) {
        return None;
    }
    let segments = jpeg::camera_header(jpeg).ok()?;
    let mut frames = segments.iter().filter(|s| s.marker.is_sof());
    let frame = frames.next()?.data;
    let scan = segments.last()?;
    if frames.next().is_some()
        || frame.len() != 15
        || frame[0] != 8
        || frame[5] != 3
        || scan.marker != Marker::Sos
        || scan.data.len() != 10
        || scan.data[0] != 3
        || scan.offset + 4 + scan.data.len() + 2 >= jpeg.len()
    {
        return None;
    }
    let height = u16::from_be_bytes([frame[1], frame[2]]);
    let width = u16::from_be_bytes([frame[3], frame[4]]);
    ((u32::from(width), u32::from(height)) == size).then_some(Image { jpeg, segments })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::FileType;

    // Only structural markers are used; entropy decoding belongs to the renderer.
    const JPEG: &[u8] = &[
        0xff, 0xd8, 0xff, 0xc0, 0, 17, 8, 0, 24, 0, 32, 3, 1, 17, 0, 2, 17, 1, 3, 17, 1, 0xff,
        0xda, 0, 12, 3, 1, 0, 2, 17, 3, 17, 0, 63, 0, 90, 0xff, 0xd9,
    ];
    const SECTION: usize = 52;
    const PAYLOAD: usize = SECTION + 28;
    const DIRECTORY: usize = PAYLOAD + JPEG.len() + 20;

    fn sample() -> Vec<u8> {
        let mut bytes = b"FOVb".to_vec();
        bytes.extend(0x40001u32.to_le_bytes());
        bytes.resize(40, 0);
        for value in [32u32, 24, 0] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(b"SECi");
        for value in [2u32 << 16, 2, 18, 32, 24, 0] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(JPEG);
        bytes.resize(DIRECTORY, 0);
        bytes.extend(b"SECd");
        for value in [2u32 << 16, 1, SECTION as u32, (DIRECTORY - SECTION) as u32] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(b"IMA2");
        bytes.extend((DIRECTORY as u32).to_le_bytes());
        bytes
    }

    #[test]
    fn exposes_only_the_camera_jpeg_and_keeps_the_raw_file_type() {
        let data = sample();
        assert_eq!(x3f_jpeg(&data), Some(JPEG));
        let document = crate::read(&data).unwrap();
        assert_eq!(document.file_type(), Some(FileType::X3f));
        assert!(FileType::X3f.is_raw());
        let parsed = image(&data).unwrap();
        let scan = parsed.segments.last().unwrap();
        assert_eq!(scan.marker, Marker::Sos);
        assert_eq!(scan.entropy_data, None);
    }

    #[test]
    fn requires_a_valid_directory_and_matching_section_frame_and_scan() {
        let data = sample();
        for end in 0..data.len() {
            assert!(x3f_jpeg(&data[..end]).is_none());
        }
        for index in [
            6,
            40,
            44,
            SECTION,
            SECTION + 8,
            SECTION + 12,
            SECTION + 16,
            SECTION + 20,
            PAYLOAD,
            PAYLOAD + 2,
            PAYLOAD + 10,
            PAYLOAD + 22,
            PAYLOAD + JPEG.len() - 1,
            DIRECTORY - 1,
            DIRECTORY,
            DIRECTORY + 8,
            DIRECTORY + 12,
            DIRECTORY + 16,
            DIRECTORY + 20,
            DIRECTORY + 24,
        ] {
            let mut broken = data.clone();
            broken[index] ^= 1;
            assert!(x3f_jpeg(&broken).is_none(), "index {index}");
            assert!(crate::read(&broken).is_err(), "index {index}");
        }
    }

    #[test]
    fn refuses_ambiguous_sections_and_out_of_bounds_directory_entries() {
        let mut data = sample();
        for offset in [
            DIRECTORY + 8,
            DIRECTORY + 12,
            DIRECTORY + 16,
            DIRECTORY + 24,
        ] {
            let mut broken = data.clone();
            broken[offset..offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
            assert!(x3f_jpeg(&broken).is_none());
        }
        data[DIRECTORY + 8] = 2;
        let entry = data[DIRECTORY + 12..DIRECTORY + 24].to_vec();
        data.splice(DIRECTORY + 24..DIRECTORY + 24, entry);
        assert!(x3f_jpeg(&data).is_none());
    }

    #[cfg(feature = "tiff")]
    #[test]
    fn reads_quattro_camera_exif_when_fixtures_are_available() {
        use crate::core::TagValue;
        let folder =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for (name, orientation) in [
            ("2494", 1),
            ("sigma_sd_quattro_h", 1),
            ("sigma_sd_quattro_h_29", 8),
        ] {
            let path = folder.join(format!("{name}.X3F"));
            if !path.is_file() {
                continue;
            }
            let file = crate::open(path).unwrap();
            assert!(x3f_jpeg(file.data()).is_some());
            let tags = file.parse().unwrap().tags();
            let value = |key: &str| {
                tags.iter()
                    .find(|tag| tag.group == "EXIF" && tag.name == key)
                    .unwrap()
            };
            assert_eq!(value("Make").value, "SIGMA");
            assert_eq!(value("Model").value, "sd Quattro H");
            assert_eq!(
                value("Orientation").typed_value,
                Some(TagValue::U16(orientation))
            );
        }
    }
}
