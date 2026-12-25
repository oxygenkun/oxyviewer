//! Panasonic RAW preview ranges in IFD0. 0x002e is JpgFromRaw; newer
//! cameras store the large JpgFromRaw2 in 0x0127. These are byte-array tags,
//! not a JPEG-offset/length tag pair. No RAW entropy scanning is performed.
//! Reference: https://exiftool.org/TagNames/PanasonicRaw.html
use super::geometry::Rw2Crop;
use crate::types::PreviewContentRect;
use std::io::{self, Read, Seek, SeekFrom};

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct JpegRange {
    pub offset: u64,
    pub length: u32,
    secondary: bool,
}

/// JpgFromRaw2's TIFF byte count includes alignment padding (00/FF), which is
/// not part of the JPEG. Preserve all JPEG bytes through EOI and keep strict
/// artifact validation; do not relax it to accept arbitrary trailing data.
pub(crate) fn payload_length(
    reader: &mut (impl Read + Seek),
    range: &JpegRange,
) -> io::Result<Option<u32>> {
    let count = range.length.min(4096);
    reader.seek(SeekFrom::Start(
        range.offset + u64::from(range.length - count),
    ))?;
    let mut tail = vec![0; count as usize];
    reader.read_exact(&mut tail)?;
    if range.secondary
        && range.offset.is_multiple_of(512)
        && range.length.is_multiple_of(512)
        && let Some(length) = half_sector_end(&tail)
    {
        return Ok(Some(range.length - count + length as u32));
    }
    let end = tail
        .iter()
        .rposition(|byte| !matches!(byte, 0 | 0xff))
        .map_or(0, |last| last + 1);
    Ok((end >= 2 && tail[end - 2..end] == [0xff, 0xd9])
        .then_some(range.length - count + end as u32))
}

// Some JpgFromRaw2 entries count whole 512-byte sectors but only initialize
// the first half of the final sector. At the real EOI, the writer pads with
// FF to an 8-byte boundary and then zeros to the 256-byte boundary. Never
// expose the remaining bytes (which can contain unrelated buffer data).
fn half_sector_end(tail: &[u8]) -> Option<usize> {
    let sector = tail.len().checked_sub(512)?;
    let used = &tail[..sector + 256];
    let end = used.iter().rposition(|&b| !matches!(b, 0 | 0xff))? + 1;
    let aligned = end.next_multiple_of(8);
    (end > sector
        && used[..end].ends_with(&[0xff, 0xd9])
        && used[end..aligned].iter().all(|&b| b == 0xff)
        && used[aligned..].iter().all(|&b| b == 0))
    .then_some(end)
}

pub(crate) fn jpeg_ranges(reader: &mut (impl Read + Seek)) -> io::Result<Vec<JpegRange>> {
    let mut ranges = Vec::new();
    visit_directory(reader, |tag, format, length, value, size| {
        let offset = u64::from(value);
        if matches!(tag, 0x002e | 0x0127)
            && format == 7
            && (5..=128 * 1024 * 1024).contains(&length)
            && offset >= 8
            && offset + u64::from(length) <= size
            && !ranges
                .iter()
                .any(|range: &JpegRange| range.offset == offset)
        {
            ranges.push(JpegRange {
                offset,
                length,
                secondary: tag == 0x0127,
            });
        }
    })?;
    Ok(ranges)
}

/// The IFD0 sensor borders and selected frame both use exclusive right
/// and bottom edges. Ignore incomplete or contradictory camera metadata.
pub(crate) fn crop(reader: &mut (impl Read + Seek)) -> Option<Rw2Crop> {
    let mut sensor = [None; 6];
    let mut frame = [None; 4];
    let mut orientation = None;
    let mut invalid = false;
    visit_directory(reader, |tag, format, count, value, _| {
        let slot = match tag {
            0x0002..=0x0007 => &mut sensor[usize::from(tag - 2)],
            0x002f..=0x0032 => &mut frame[usize::from(tag - 0x2f)],
            0x0112 => &mut orientation,
            _ => return,
        };
        if format != 3 || count != 1 || slot.replace(value).is_some() {
            invalid = true;
        }
    })
    .ok()?;
    if invalid {
        return None;
    }
    let [Some(width), Some(height), top, left, bottom, right] = sensor else {
        return None;
    };
    let rect = |[top, left, bottom, right]: [Option<u32>; 4]| {
        Some(PreviewContentRect {
            x: left?,
            y: top?,
            width: right?.checked_sub(left?)?,
            height: bottom?.checked_sub(top?)?,
        })
    };
    Rw2Crop::new(
        rect([top, left, bottom, right])?,
        rect(frame)?,
        u8::try_from(orientation?).ok()?,
        width,
        height,
    )
}

fn visit_directory(
    reader: &mut (impl Read + Seek),
    mut visit: impl FnMut(u16, u16, u32, u32, u64),
) -> io::Result<()> {
    let size = reader.seek(SeekFrom::End(0))?;
    reader.seek(SeekFrom::Start(0))?;
    let mut header = [0; 8];
    reader.read_exact(&mut header)?;
    let little = match &header[..4] {
        b"II\x55\0" => true,
        b"MM\0\x55" => false,
        _ => return Ok(()),
    };
    let word = |bytes: [u8; 2]| {
        if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        }
    };
    let dword = |bytes: [u8; 4]| {
        if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        }
    };
    let directory = u64::from(dword(header[4..8].try_into().unwrap()));
    if directory < 8 || directory.checked_add(2).is_none_or(|end| end > size) {
        return Ok(());
    }
    reader.seek(SeekFrom::Start(directory))?;
    let mut count = [0; 2];
    reader.read_exact(&mut count)?;
    let count = usize::from(word(count));
    if count > 1024 || directory + 2 + count as u64 * 12 + 4 > size {
        return Ok(());
    }
    let mut entries = vec![0; count * 12];
    reader.read_exact(&mut entries)?;
    for entry in entries.as_chunks::<12>().0 {
        let tag = word(entry[..2].try_into().unwrap());
        let format = word(entry[2..4].try_into().unwrap());
        let length = dword(entry[4..8].try_into().unwrap());
        let value = if format == 3 && length == 1 {
            u32::from(word(entry[8..10].try_into().unwrap()))
        } else {
            dword(entry[8..12].try_into().unwrap())
        };
        visit(tag, format, length, value, size);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn rw2(tag: u16, format: u16, length: u32, offset: u32) -> Vec<u8> {
        let mut data = b"II\x55\0\x08\0\0\0\x01\0".to_vec();
        data.extend(tag.to_le_bytes());
        data.extend(format.to_le_bytes());
        data.extend(length.to_le_bytes());
        data.extend(offset.to_le_bytes());
        data.resize(128, 0);
        data
    }

    fn directory(entries: &[(u16, u16)]) -> Vec<u8> {
        let mut bytes = b"II\x55\0\x08\0\0\0".to_vec();
        bytes.extend((entries.len() as u16).to_le_bytes());
        for &(tag, value) in entries {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(3_u16.to_le_bytes());
            bytes.extend(1_u32.to_le_bytes());
            bytes.extend(u32::from(value).to_le_bytes());
        }
        bytes.extend([0; 4]);
        bytes
    }

    #[test]
    fn ifd0_crop_maps_camera_jpeg_and_developed_pixels_to_the_same_square() {
        let mut tags = vec![
            (2, 5040),
            (3, 3688),
            (4, 8),
            (5, 8),
            (6, 3680),
            (7, 4904),
            (0x2f, 12),
            (0x30, 624),
            (0x31, 3676),
            (0x32, 4288),
            (0x112, 1),
        ];
        let frame = crop(&mut Cursor::new(directory(&tags))).unwrap();
        for (canvas, developed, x, y, edge) in [
            ((512, 384), false, 64, 0, 384),
            ((1920, 1440), false, 242, 2, 1436),
            ((4912, 3688), true, 624, 12, 3664),
        ] {
            let geometry = frame
                .geometry(canvas.into(), developed.then_some(canvas.into()))
                .unwrap();
            assert_eq!(
                geometry.content_rect,
                PreviewContentRect {
                    x,
                    y,
                    width: edge,
                    height: edge
                }
            );
            assert_eq!(
                (geometry.display_size.width, geometry.display_size.height),
                (3664, 3664)
            );
        }
        tags.push((0x30, 12));
        assert!(crop(&mut Cursor::new(directory(&tags))).is_none());
        tags.truncate(9);
        assert!(crop(&mut Cursor::new(directory(&tags))).is_none());
    }

    #[test]
    fn large_preview_uses_byte_count_and_offset_from_jpgfromraw2() {
        for tag in [0x002e, 0x0127] {
            assert_eq!(
                jpeg_ranges(&mut Cursor::new(rw2(tag, 7, 64, 32))).unwrap(),
                vec![JpegRange {
                    offset: 32,
                    length: 64,
                    secondary: tag == 0x0127,
                }]
            );
        }
    }

    #[test]
    fn unrelated_sensor_data_invalid_types_and_ranges_are_not_previews() {
        for (tag, format, length, offset) in [
            (0x0118, 7, 64, 32),
            (0x0127, 4, 64, 32),
            (0x0127, 7, 4, 32),
            (0x0127, 7, 64, 100),
            (0x0127, 7, u32::MAX, 32),
            (0x0127, 7, 64, u32::MAX),
        ] {
            assert!(
                jpeg_ranges(&mut Cursor::new(rw2(tag, format, length, offset)))
                    .unwrap()
                    .is_empty()
            );
        }
        let mut wrong_magic = rw2(0x0127, 7, 64, 32);
        wrong_magic[2] = 42;
        assert!(
            jpeg_ranges(&mut Cursor::new(wrong_magic))
                .unwrap()
                .is_empty()
        );
        let mut unbounded = rw2(0x0127, 7, 64, 32);
        unbounded[8..10].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(jpeg_ranges(&mut Cursor::new(unbounded)).unwrap().is_empty());
    }

    #[test]
    fn partial_sector_requires_secondary_tag_alignment_and_exact_fill() {
        let mut data = vec![0; 1536];
        data[512..514].copy_from_slice(&[0xff, 0xd8]);
        data[1033..1035].copy_from_slice(&[0xff, 0xd9]);
        data[1035..1040].fill(0xff);
        data[1280..].fill(0x39);
        let read = |data: &[u8], secondary, offset, length| {
            payload_length(
                &mut Cursor::new(data),
                &JpegRange {
                    offset,
                    length,
                    secondary,
                },
            )
            .unwrap()
        };
        assert_eq!(read(&data, true, 512, 1024), Some(523));
        assert_eq!(read(&data, false, 512, 1024), None);
        assert_eq!(read(&data, true, 511, 1024), None);
        assert_eq!(read(&data, true, 512, 1023), None);
        for at in [1033, 1034, 1035, 1039, 1040, 1279] {
            data[at] ^= 1;
            assert_eq!(read(&data, true, 512, 1024), None, "byte {at}");
            data[at] ^= 1;
        }
    }

    #[test]
    fn only_terminal_alignment_padding_is_removed() {
        let jpeg = [0xff, 0xd8, 1, 0, 0xff, 0, 3, 0xff, 0xd9];
        for suffix in [&[][..], &[0xff, 0xff, 0, 0][..]] {
            let bytes = [jpeg.as_slice(), suffix].concat();
            let range = JpegRange {
                offset: 0,
                length: bytes.len() as u32,
                secondary: false,
            };
            assert_eq!(
                payload_length(&mut Cursor::new(bytes), &range).unwrap(),
                Some(jpeg.len() as u32)
            );
        }
        for bytes in [vec![0xff, 0xd8, 0, 0], [jpeg.as_slice(), &[7]].concat()] {
            let range = JpegRange {
                offset: 0,
                length: bytes.len() as u32,
                secondary: false,
            };
            assert_eq!(
                payload_length(&mut Cursor::new(bytes), &range).unwrap(),
                None
            );
        }
    }
}
