//! Restricted Main 10 HEVC still-picture headers. The caller chooses the
//! expected HLG signal before exposing any pixels to a decoder.

use crate::types::EncodedDimensions;

#[derive(PartialEq, Eq)]
pub(crate) enum Range {
    Limited,
    #[cfg(any(target_os = "macos", windows))]
    Full,
}

pub(crate) const START: &[u8] = &[0, 0, 0, 1];

pub(crate) fn nal<'a>(input: &mut &'a [u8], kind: u8) -> Option<&'a [u8]> {
    let bytes = input.strip_prefix(START)?;
    let end = bytes[..bytes.len().min(4096)]
        .windows(4)
        .position(|window| window == START)?;
    if end < 3 || !bytes.starts_with(&[kind << 1, 1]) {
        return None;
    }
    *input = &bytes[end..];
    Some(&bytes[..end])
}

fn read(bits: &mut impl Iterator<Item = u8>, count: u32) -> Option<u32> {
    (0..count).try_fold(0, |value, _| Some((value << 1) | u32::from(bits.next()?)))
}

/// Unsigned Exp-Golomb, bounded to 31 leading zero bits.
fn ue(bits: &mut impl Iterator<Item = u8>) -> Option<u32> {
    let mut base = 1u32;
    while bits.next()? == 0 {
        base = base.checked_mul(2)?;
    }
    Some(base - 1 + read(bits, base.trailing_zeros())?)
}

/// Walk the two observed layouts, including VUI and conformance offsets.
/// Accept only active dimensions, never right/bottom encoder padding.
pub(crate) fn dimensions(sps: &[u8], range: Range) -> Option<EncodedDimensions> {
    if !sps.starts_with(&[66, 1, 1]) || sps.get(3)? & 31 != 2 || sps.len() > 4096 {
        return None; // single temporal layer, layer 0, Main 10
    }
    // Drop NAL header, emulation prevention bytes, layer byte and 12-byte profile.
    let mut bits = sps
        .windows(3)
        .filter(|w| *w != [0, 0, 3])
        .map(|w| w[2])
        .skip(13)
        .flat_map(|byte| (0..8).rev().map(move |n| (byte >> n) & 1));
    if ue(&mut bits)? != 0 || ue(&mut bits)? != 1 {
        return None; // SPS id 0, 4:2:0
    }
    let limited = range == Range::Limited;
    let mut width = ue(&mut bits)?;
    let mut height = ue(&mut bits)?;
    let crop = bits.next()? == 1;
    if crop == limited {
        return None;
    }
    if crop {
        // Nikon records a zero-origin conformance window in chroma samples.
        if width > 2048 || height > 1152 || ue(&mut bits)? != 0 {
            return None;
        }
        width = width.checked_sub(ue(&mut bits)?.checked_mul(2)?)?;
        if ue(&mut bits)? != 0 {
            return None;
        }
        height = height.checked_sub(ue(&mut bits)?.checked_mul(2)?)?;
    }
    if width == 0 || height == 0 || ue(&mut bits)? != 2 || ue(&mut bits)? != 2 {
        return None; // both channel depths 10 bits
    }

    ue(&mut bits)?; // POC precision
    bits.next()?; // Ordering information for the sole layer
    for _ in 0..9 {
        // Three ordering and six block/transform sizes
        ue(&mut bits)?;
    }
    if bits.next()? == 1 && bits.next()? != 0 {
        return None; // custom scaling list
    }
    read(&mut bits, 2)?; // AMP and SAO
    if bits.next()? == 1 {
        if !limited {
            return None;
        }
        // PCM
        read(&mut bits, 8)?;
        ue(&mut bits)?;
        ue(&mut bits)?;
        bits.next()?;
    }
    let references = ue(&mut bits)?;
    if references > 2 || (limited && references != 0) {
        return None;
    }
    for i in 0..references {
        // Nikon's still-picture SPS has two empty, explicit reference sets.
        if (i > 0 && bits.next()? != 0) || ue(&mut bits)? != 0 || ue(&mut bits)? != 0 {
            return None;
        }
    }
    if bits.next()? != 0 {
        return None;
    } // no long-term references
    read(&mut bits, 2)?; // temporal prediction and smoothing
    // VUI with square (Panasonic) or unspecified (Nikon) aspect ratio,
    // no overscan, video signal present.
    if limited {
        if read(&mut bits, 12)? != 0b1100_0000_0101 {
            return None;
        }
        read(&mut bits, 3)?; // video format
    } else if read(&mut bits, 7)? != 0b100_1101 {
        return None;
    }
    // Full-range flag, explicit BT.2020 / HLG / BT.2020 nonconstant.
    if read(&mut bits, 2)? != if limited { 1 } else { 3 } || read(&mut bits, 24)? != 0x09_12_09 {
        return None;
    }
    Some(EncodedDimensions((width, height).into()))
}

#[cfg(test)]
#[test]
fn rejects_excessive_exp_golomb_prefixes() {
    assert!(ue(&mut std::iter::repeat_n(0, 32)).is_none());
}
