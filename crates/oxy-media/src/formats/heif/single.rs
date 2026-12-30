//! Bounded, in-memory single-picture HEIF packaging for camera bitstreams.
//! Codec adapters validate the picture and color properties before wrapping.

/// All boxes are bounded by the 64 MiB stream limit plus a small header.
pub(crate) fn atom(out: &mut Vec<u8>, kind: &[u8; 4], write: impl FnOnce(&mut Vec<u8>)) {
    let start = out.len();
    out.extend([0; 4]);
    out.extend(kind);
    write(out);
    let size = (out.len() - start) as u32;
    out[start..start + 4].copy_from_slice(&size.to_be_bytes());
}

// Extract general_profile_tier_level without emulation-prevention bytes.
// hvcC also stores the original parameter NALs *with* those bytes.
fn profile(unit: &[u8], start: usize) -> Option<[u8; 12]> {
    let mut bytes = unit
        .get(start - 2..)?
        .windows(3)
        .filter(|w| *w != [0, 0, 3])
        .map(|w| w[2]);
    let mut profile = [0; 12];
    for byte in &mut profile {
        *byte = bytes.next()?;
    }
    Some(profile)
}

/// Build hvcC for a validated Main 10, 4:2:0 single-layer Annex B picture.
/// Inputs include NAL headers, but no start codes.
pub(crate) fn configuration(vps: &[u8], sps: &[u8], pps: &[u8]) -> Option<Vec<u8>> {
    let tier = profile(sps, 3)?;
    // One layer, VPS/SPS/PPS id 0, identical Main 10 profile and level.
    if [vps, sps, pps]
        .iter()
        .any(|unit| unit.len() > 4096 || unit.windows(3).any(|w| w == [0, 0, 1]))
        || !vps.starts_with(&[64, 1, 12, 1, 255, 255])
        || !sps.starts_with(&[66, 1])
        || !pps.starts_with(&[68, 1])
        || profile(vps, 6)? != tier
        || tier[0] & 31 != 2
        || *sps.get(2)? != 1
        || pps.get(2)? & 0xc0 != 0xc0
    {
        return None;
    }

    let mut out = Vec::new();
    out.push(1);
    out.extend(tier);
    // Probe verified 4:2:0, 10-bit luma/chroma, one nested
    // temporal layer. Four-byte NAL lengths, three arrays.
    out.extend([0xf0, 0, 0xfc, 0xfd, 0xfa, 0xfa, 0, 0, 0x0f, 3]);
    for unit in [vps, sps, pps] {
        out.extend([0x80 | (unit[0] >> 1), 0, 1]);
        out.extend((unit.len() as u16).to_be_bytes());
        out.extend_from_slice(unit);
    }
    Some(out)
}

pub(crate) struct Item<'a> {
    pub coded: (u32, u32),
    /// Counterclockwise quarter turns, matching HEIF irot.
    pub rotation: u8,
    pub config: &'a [u8],
    pub color: &'a [u8],
    pub pixels: &'a [u8],
}

impl Item<'_> {
    /// The returned header includes the mdat box prefix. The caller must
    /// append exactly payload_length bytes of length-prefixed NAL units.
    pub(crate) fn header(&self, payload_length: usize) -> Option<Vec<u8>> {
        let rotation = self.rotation;
        if self.coded.0 == 0
            || self.coded.1 == 0
            || rotation > 3
            || !(1..=64 * 1024 * 1024).contains(&payload_length)
            || !(23..=65536).contains(&self.config.len())
            || self.color.len() != 11
            || self.pixels.len() != 8
        {
            return None;
        }
        let mut out = Vec::with_capacity(payload_length + self.config.len() + 512);
        let mut location = 0;
        atom(&mut out, b"ftyp", |out| out.extend(b"heix\0\0\0\0mif1heix"));
        atom(&mut out, b"meta", |out| {
            out.extend([0; 4]);
            atom(out, b"hdlr", |out| {
                out.extend([0; 8]);
                out.extend(b"pict");
                out.extend([0; 13]);
            });
            atom(out, b"pitm", |out| out.extend([0, 0, 0, 0, 0, 1]));
            atom(out, b"iinf", |out| {
                out.extend([0, 0, 0, 0, 0, 1]);
                atom(out, b"infe", |out| {
                    out.extend([2, 0, 0, 0, 0, 1, 0, 0]);
                    out.extend(b"hvc1\0");
                });
            });
            atom(out, b"iloc", |out| {
                out.extend([0, 0, 0, 0, 0x44, 0, 0, 1, 0, 1, 0, 0, 0, 1]);
                location = out.len();
                out.extend([0; 4]);
                out.extend((payload_length as u32).to_be_bytes());
            });
            atom(out, b"iprp", |out| {
                atom(out, b"ipco", |out| {
                    atom(out, b"ispe", |out| {
                        out.extend([0; 4]);
                        out.extend(self.coded.0.to_be_bytes());
                        out.extend(self.coded.1.to_be_bytes());
                    });
                    atom(out, b"hvcC", |out| out.extend_from_slice(self.config));
                    atom(out, b"colr", |out| out.extend_from_slice(self.color));
                    atom(out, b"pixi", |out| out.extend_from_slice(self.pixels));
                    if rotation != 0 {
                        atom(out, b"irot", |out| out.push(rotation));
                    }
                });
                atom(out, b"ipma", |out| {
                    out.extend([0, 0, 0, 0, 0, 0, 0, 1, 0, 1]);
                    out.extend([if rotation == 0 { 4 } else { 5 }, 1, 0x82, 3, 4]);
                    if rotation != 0 {
                        out.push(0x85);
                    }
                });
            });
        });
        let offset = (out.len() + 8) as u32;
        out[location..location + 4].copy_from_slice(&offset.to_be_bytes());
        out.extend((payload_length as u32 + 8).to_be_bytes());
        out.extend(b"mdat");

        Some(out)
    }

    #[cfg(any(target_os = "macos", windows, test))]
    pub(crate) fn wrap(&self, payload: &[u8]) -> Option<Vec<u8>> {
        let mut out = self.header(payload.len())?;
        out.extend_from_slice(payload);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_item_keeps_properties_and_length_prefixed_payload() {
        let config = [1; 28];
        let color = b"nclx\0\x09\0\x10\0\x09\x80";
        let pixels = [0, 0, 0, 0, 3, 10, 10, 10];
        let item = Item {
            coded: (1664, 1080),
            rotation: 0,
            config: &config,
            color,
            pixels: &pixels,
        };
        let payload = [0, 0, 0, 4, 38, 1, 172, 18];
        let out = item.wrap(&payload).unwrap();
        for (kind, expected) in [
            (b"hvcC", &config[..]),
            (b"colr", &color[..]),
            (b"pixi", &pixels[..]),
        ] {
            let index = out.windows(4).position(|bytes| bytes == kind).unwrap() + 4;
            assert_eq!(&out[index..index + expected.len()], expected);
        }
        assert!(out.ends_with(&payload));
        assert!(!out.windows(4).any(|w| w == b"irot"));
        assert!(item.header(0).is_none());
        assert!(item.header(usize::MAX).is_none());
        assert!(
            Item {
                rotation: 4,
                ..item
            }
            .header(4)
            .is_none()
        );
    }
}
