//! Repackage one probed HLG photo as a HEIF primary item for ImageIO.
//! Keep the camera's coded slices and prefix SEI intact. No pixel conversion.

use super::Frame;
use crate::formats::heif::{
    hlg::{START, nal},
    single,
};

/// Convert four-byte Annex B starts to four-byte lengths in a single pass.
/// Accept prefix SEI followed by just one IDR picture using PPS 0.
fn picture(mut input: &[u8], out: &mut Vec<u8>) -> Option<()> {
    let mut started = false;
    let mut count = 0;
    while !input.is_empty() {
        let bytes = input.strip_prefix(START)?;
        let end = match bytes.windows(3).position(|w| w == [0, 0, 1]) {
            Some(index) => index.checked_sub(1)?,
            None => bytes.len(),
        };
        let unit = &bytes[..end];
        input = &bytes[end..];
        count += 1;
        if count > 128 || unit.len() < 4 {
            return None;
        }
        match unit[..2] {
            [78, 1] if !started => {} // prefix SEI
            [40, 1] => {
                // First-slice flag, no-output flag, then Exp-Golomb PPS id.
                let first_slice = unit[2] & 0x80 != 0;
                if first_slice == started || unit[2] & 0x20 == 0 {
                    return None;
                }
                started = true;
            }
            _ => return None,
        }
        out.extend((unit.len() as u32).to_be_bytes());
        out.extend_from_slice(unit);
    }
    started.then_some(())
}

pub(crate) fn wrap(frame: &Frame<'_>) -> Option<Vec<u8>> {
    let rotation = match frame.orientation {
        1 => 0,
        3 => 2,
        6 => 3,
        8 => 1,
        _ => return None,
    };
    if frame.hevc.len() > 64 * 1024 * 1024 {
        return None;
    }
    let prefix = &frame.hevc[..frame.hevc.len().min(4096)];
    let mut rest = prefix;
    nal(&mut rest, 35)?;
    let vps = nal(&mut rest, 32)?;
    let sps = nal(&mut rest, 33)?;
    let pps = nal(&mut rest, 34)?;
    let payload = &frame.hevc[prefix.len() - rest.len()..];
    let config = single::configuration(vps, sps, pps)?;
    let item = single::Item {
        coded: (frame.encoded.0.width, frame.encoded.0.height),
        rotation,
        config: &config,
        color: b"nclx\0\x09\0\x12\0\x09\0",
        pixels: &[0, 0, 0, 0, 3, 10, 10, 10],
    };
    let mut out = item.header(payload.len())?;
    picture(payload, &mut out)?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::super::{EncodedDimensions, hlg_dimensions};
    use super::*;

    fn sample() -> Vec<u8> {
        // S5 parameter headers through VUI, then synthetic SEI and slices.
        let mut stream = Vec::new();
        for unit in [
            &[70, 1, 16][..],
            &[
                64, 1, 12, 1, 255, 255, 34, 32, 0, 0, 3, 0, 144, 16, 0, 0, 3, 0, 0, 180, 112, 36,
            ],
            &[
                66, 1, 1, 34, 32, 0, 0, 3, 0, 144, 16, 0, 0, 3, 0, 0, 180, 160, 0, 187, 8, 0, 250,
                19, 101, 123, 180, 163, 50, 170, 192, 90, 132, 137, 4, 219,
            ],
            &[68, 1, 192, 114],
            &[78, 1, 6, 1, 208, 128],
            &[40, 1, 172, 24],
            &[40, 1, 37, 216],
        ] {
            stream.extend(START);
            stream.extend(unit);
        }
        stream
    }

    fn frame(hevc: &[u8], orientation: u8) -> Frame<'_> {
        Frame {
            encoded: EncodedDimensions((5984, 4000).into()),
            orientation,
            jpeg: &[],
            header: Default::default(),
            hevc,
        }
    }

    fn contents<'a>(bytes: &'a [u8], kind: &[u8; 4]) -> &'a [u8] {
        let start = bytes.windows(4).position(|w| w == kind).unwrap() - 4;
        let size = u32::from_be_bytes(bytes[start..start + 4].try_into().unwrap()) as usize;
        &bytes[start + 8..start + size]
    }

    #[test]
    fn preserves_hlg_signal_and_all_slices_in_the_primary_item() {
        let stream = sample();
        let input = frame(&stream, 1);
        assert_eq!(hlg_dimensions(&stream), Some(input.encoded));
        let out = wrap(&input).unwrap();
        let config = contents(&out, b"hvcC");
        assert_eq!(
            &config[..13],
            &[1, 34, 32, 0, 0, 0, 144, 16, 0, 0, 0, 0, 180]
        );
        assert_eq!(&config[16..23], &[0xfd, 0xfa, 0xfa, 0, 0, 15, 3]);
        assert_eq!(contents(&out, b"pixi"), &[0, 0, 0, 0, 3, 10, 10, 10]);
        assert_eq!(contents(&out, b"colr"), b"nclx\0\x09\0\x12\0\x09\0");
        let location = contents(&out, b"iloc");
        let offset = u32::from_be_bytes(location[14..18].try_into().unwrap()) as usize;
        let length = u32::from_be_bytes(location[18..22].try_into().unwrap()) as usize;
        assert_eq!(contents(&out, b"mdat"), &out[offset..offset + length]);
        assert_eq!(
            &out[offset..],
            &[
                0, 0, 0, 6, 78, 1, 6, 1, 208, 128, 0, 0, 0, 4, 40, 1, 172, 24, 0, 0, 0, 4, 40, 1,
                37, 216
            ]
        );
        assert!(!out.windows(4).any(|w| w == b"irot"));
    }

    #[test]
    fn maps_non_mirrored_orientations_to_essential_rotations() {
        let stream = sample();
        for (orientation, turns) in [(3, 2), (6, 3), (8, 1)] {
            let out = wrap(&frame(&stream, orientation)).unwrap();
            assert_eq!(contents(&out, b"irot"), &[turns]);
            assert!(contents(&out, b"ipma").ends_with(&[5, 1, 0x82, 3, 4, 0x85]));
        }
        for orientation in [0, 2, 4, 5, 7, 9] {
            assert!(wrap(&frame(&stream, orientation)).is_none());
        }
    }

    #[test]
    fn rejects_conflicting_parameters_and_additional_pictures() {
        let stream = sample();
        let len = stream.len();
        for index in [
            17,       // contradictory VPS profile
            len - 10, // missing first slice
            len - 4,  // foreign NAL
            len - 2,  // second first slice
        ] {
            let mut broken = stream.clone();
            broken[index] ^= 0x80;
            assert!(wrap(&frame(&broken, 1)).is_none());
        }
        assert!(wrap(&frame(&stream[..len - 16], 1)).is_none());
        assert!(wrap(&frame(&stream[..len - 2], 1)).is_none());
    }
}
