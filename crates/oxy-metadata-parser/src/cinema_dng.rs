//! SIGMA fp CinemaDNG stores one uncompressed CFA frame in IFD0. The
//! developer can output its DefaultCrop directly, omitting sensor margins.

use crate::tiff::{self, DataType, Ifd};

fn longs<const N: usize>(ifd: &Ifd<'_>, tag: u16) -> Option<[u32; N]> {
    let field = ifd.entry(tag)?;
    if field.data_type != DataType::Long || field.count != N as u64 {
        return None;
    }
    let words: [[u8; 4]; N] = field.data.as_chunks::<4>().0.try_into().ok()?;
    Some(words.map(u32::from_le_bytes))
}

/// Validate the default video frame against an independent sensor measurement.
pub fn sigma_fp_crop(bytes: &[u8], canvas: (u32, u32)) -> Option<(u32, u32)> {
    // All relevant tags, including frame rate, precede the sensor strip.
    let prefix = &bytes[..bytes.len().min(128 * 1024)];
    if !prefix.starts_with(b"II*\0") {
        return None;
    }
    let offset = tiff::parse_header(prefix).ok()?.ifd0_offset;
    let ifd = tiff::parse_ifd(prefix, offset, false, false).ok()?;
    let short = |tag| {
        let entry = ifd.entry(tag)?;
        (entry.data_type == DataType::Short).then(|| entry.as_u16(false))?
    };
    let version = ifd.entry(0xc612)?;
    let (rate, divisor) = ifd.entry(0xc764)?.as_srational(false)?;
    if ifd.next_ifd_offset != 0
        || !ifd.entries.windows(2).all(|w| w[0].tag < w[1].tag)
        || ifd.entry(0x014a).is_some() // SubIFDs
        || ifd.entry(0x0201).is_some() // embedded JPEG
        || ifd.entry(0xc61e).is_some() // non-default pixel scaling
        || version.data_type != DataType::Byte
        || version.data != [1, 4, 0, 0]
        || ifd.entry(0x010f)?.as_ascii()? != "SIGMA"
        || ifd.entry(0x0110)?.as_ascii()? != "SIGMA fp"
        || rate <= 0 || divisor <= 0
        || longs(&ifd, 0x00fe)? != [0]
        || !matches!(short(0x0102)?, 8 | 10 | 12)
        || short(0x0103)? != 1
        || short(0x0106)? != 32803
        || short(0x0112)? != 1
    {
        return None;
    }
    let [width] = longs(&ifd, 0x0100)?;
    let [height] = longs(&ifd, 0x0101)?;
    let [x, y] = longs(&ifd, 0xc61f)?;
    let [w, h] = longs(&ifd, 0xc620)?;
    // Require independent agreement with the full LibRaw canvas and the
    // whole-strip ActiveArea. Only the symmetric video overscan is removed.
    (canvas == (width, height)
        && longs(&ifd, 0xc68d)? == [0, 0, height, width]
        && [x, y] == [8, 5]
        && w > 0
        && h > 0
        && width.checked_sub(2 * x)? == w
        && height.checked_sub(2 * y)? == h
        && u64::from(w) * 9 == u64::from(h) * 16)
        .then_some((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    // One little-endian IFD with the same field types as an fp frame.
    fn header() -> Vec<u8> {
        let mut bytes = b"II*\0\x08\0\0\0".to_vec();
        let fields = [
            (0xfe_u16, 4_u16, 1_u32, 0_u32),
            (0x100, 4, 1, 1936),
            (0x101, 4, 1, 1090),
            (0x102, 3, 1, 12),
            (0x103, 3, 1, 1),
            (0x106, 3, 1, 32803),
            (0x10f, 2, 6, 200),
            (0x110, 2, 9, 206),
            (0x112, 3, 1, 1),
            (0xc612, 1, 4, 0x401),
            (0xc61f, 4, 2, 216),
            (0xc620, 4, 2, 224),
            (0xc68d, 4, 4, 232),
            (0xc764, 10, 1, 248),
        ];
        bytes.extend((fields.len() as u16).to_le_bytes());
        for (tag, kind, count, value) in fields {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(kind.to_le_bytes());
            bytes.extend(count.to_le_bytes());
            bytes.extend(value.to_le_bytes());
        }
        bytes.resize(200, 0);
        bytes.extend(b"SIGMA\0SIGMA fp\0\0");
        for word in [8_u32, 5, 1920, 1080, 0, 0, 1090, 1936, 24000, 1000] {
            bytes.extend(word.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn requires_one_unscaled_video_frame_and_exact_sensor_and_crop_tags() {
        let mut bytes = header();
        let canvas = (1936, 1090);
        assert_eq!(sigma_fp_crop(&bytes, canvas), Some((1920, 1080)));
        assert_eq!(sigma_fp_crop(&bytes, (1920, 1080)), None);
        assert_eq!(sigma_fp_crop(&bytes[..255], canvas), None);
        for index in [
            18,  // reduced-resolution IFD
            54,  // unsupported bit depth
            66,  // compression
            114, // orientation
            132, // wrong DefaultCropOrigin field type
            178, // linked IFD
            212, // different model
            216, 220, // crop origin
            224, 228, // crop size
            232, 236, 240, 244, // active area
        ] {
            bytes[index] ^= 1;
            assert_eq!(sigma_fp_crop(&bytes, canvas), None, "changed byte {index}");
            bytes[index] ^= 1;
        }
        bytes[252..].fill(0);
        assert_eq!(sigma_fp_crop(&bytes, canvas), None);
    }
}
