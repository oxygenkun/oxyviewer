//! Bounded HEIF item geometry. Trust only properties associated with the
//! requested item. The host decoder separately verifies thumbnail ownership.
use crate::{ImageDimensions, types::PreviewDisplaySize};

#[cfg(target_os = "macos")]
mod thumbnail;

pub(super) const METADATA_LIMIT: usize = 2 * 1024 * 1024;

struct BoxView<'a> {
    kind: &'a [u8],
    body: &'a [u8],
}

fn boxes(mut bytes: &[u8]) -> Option<Vec<BoxView<'_>>> {
    let mut result = Vec::new();
    while !bytes.is_empty() {
        let kind = bytes.get(4..8)?;
        let size = number(bytes, 0, 4)?;
        let (size, header) = match size {
            0 => (bytes.len(), 8),
            1 => (usize::try_from(number(bytes, 8, 8)?).ok()?, 16),
            size => (usize::try_from(size).ok()?, 8),
        };
        result.push(BoxView {
            kind,
            body: bytes.get(header..size)?,
        });
        bytes = bytes.get(size..)?;
    }
    Some(result)
}

fn number(bytes: &[u8], start: usize, len: usize) -> Option<u64> {
    bytes
        .get(start..start.checked_add(len)?)?
        .iter()
        .try_fold(0_u64, |n, b| n.checked_mul(256)?.checked_add(u64::from(*b)))
}

fn unique<'a>(boxes: &[BoxView<'a>], kind: &[u8; 4]) -> Option<&'a [u8]> {
    let mut matching = boxes.iter().filter(|b| b.kind == kind);
    let body = matching.next()?.body;
    matching.next().is_none().then_some(body)
}

pub(super) fn meta_body(bytes: &[u8]) -> Option<&[u8]> {
    let bytes = &bytes[..bytes.len().min(METADATA_LIMIT)];
    let mut offset = 0;
    loop {
        let size = number(bytes, offset, 4)?;
        let (size, header) = if size == 1 {
            (usize::try_from(number(bytes, offset + 8, 8)?).ok()?, 16)
        } else {
            (usize::try_from(size).ok()?, 8)
        };
        if size < header {
            return None;
        }
        let end = offset.checked_add(size)?;
        let data = bytes.get(offset + header..end)?;
        if bytes.get(offset + 4..offset + 8)? == b"meta" {
            return Some(data);
        }
        offset = end;
    }
}

pub(crate) struct Metadata<'a> {
    primary_id: u32,
    references: Option<&'a [u8]>,
    iprp: Vec<BoxView<'a>>,
    properties: Vec<BoxView<'a>>,
}

impl<'a> Metadata<'a> {
    /// Only consume a complete top-level meta box. The following mdat may
    /// extend beyond this prefix even when all properties are available.
    pub(crate) fn parse(bytes: &'a [u8]) -> Option<Self> {
        let meta = meta_body(bytes)?;
        if meta.get(..4)? != [0; 4] {
            return None;
        }
        let children = boxes(meta.get(4..)?)?;
        let pitm = unique(&children, b"pitm")?;
        let width = match pitm.get(..4)? {
            [0, 0, 0, 0] => 2,
            [1, 0, 0, 0] => 4,
            _ => return None,
        };
        if pitm.len() != 4 + width {
            return None;
        }
        let id = number(pitm, 4, width)?;
        let primary_id = u32::try_from(id).ok().filter(|&id| id != 0)?;
        let iprp = boxes(unique(&children, b"iprp")?)?;
        let properties = boxes(unique(&iprp, b"ipco")?)?;

        Some(Self {
            primary_id,
            references: unique(&children, b"iref"),
            iprp,
            properties,
        })
    }

    pub(crate) fn primary(&self) -> Option<(PreviewDisplaySize, u8)> {
        self.item(self.primary_id)
    }

    /// Return the item's counterclockwise quarter-turns only if the
    /// decoder's oriented dimensions agree with ispe and irot.
    pub(crate) fn preview_turn(&self, id: u32, upright: ImageDimensions) -> Option<u8> {
        let (size, turn) = self.item(id)?;
        let dimensions = if turn % 2 == 0 {
            (size.width, size.height)
        } else {
            (size.height, size.width)
        };
        (dimensions == (upright.width, upright.height)).then_some(turn)
    }

    fn associations(&self, id: u32) -> Option<Vec<&BoxView<'a>>> {
        if id == 0 {
            return None;
        }
        let mut associations = Vec::new();
        for ipma in self.iprp.iter().filter(|b| b.kind == b"ipma") {
            let data = ipma.body;
            let version = *data.first()?;
            if version > 1 {
                return None;
            }
            let flags = number(data, 1, 3)?;
            if flags > 1 {
                return None;
            }
            let wide = flags == 1;
            let mut cursor = 8;
            let entries = number(data, 4, 4)?;
            for _ in 0..entries {
                let id_size = if version == 0 { 2 } else { 4 };
                let item = number(data, cursor, id_size)?;
                cursor += id_size;
                let count = *data.get(cursor)?;
                cursor += 1;
                let len = if wide { 2 } else { 1 };
                if item != u64::from(id) {
                    cursor = cursor.checked_add(usize::from(count) * len)?;
                    if cursor > data.len() {
                        return None;
                    }
                    continue;
                }
                for _ in 0..count {
                    let index = number(data, cursor, len)? & if wide { 0x7fff } else { 0x7f };
                    cursor += len;
                    if index != 0 {
                        if associations.len() == 255 {
                            return None;
                        }
                        associations.push(self.properties.get(usize::try_from(index - 1).ok()?)?);
                    }
                }
            }
            if cursor != data.len() {
                return None;
            }
        }
        Some(associations)
    }

    /// SHIF declares color on the coded tiles, not on the primary grid.
    /// Require one shared profile on every tile of that grid. A stray colr
    /// property or another item's profile cannot authorize a conversion.
    pub(super) fn grid_nclx(&self) -> Option<&[u8]> {
        let profile = unique(&self.properties, b"colr")?.strip_prefix(b"nclx")?;
        self.require_color_on_grid_tiles()?;
        Some(profile)
    }

    fn require_color_on_grid_tiles(&self) -> Option<()> {
        // Bound repeated association walks independently of the prefix cap.
        if unique(&self.iprp, b"ipma")?.len() > 4096 {
            return None;
        }
        let refs = boxes(self.references?.strip_prefix(&[0; 4])?)?;
        let grid = unique(&refs, b"dimg")?;
        let count = number(grid, 2, 2)?;
        if number(grid, 0, 2)? != u64::from(self.primary_id)
            || !(1..=32).contains(&count)
            || grid.len() != 4 + 2 * count as usize
        {
            return None;
        }
        for tile in grid[4..].as_chunks::<2>().0 {
            let id = u32::from(u16::from_be_bytes(*tile));
            let props = self.associations(id)?;
            if !props.iter().any(|p| p.kind == b"colr") || !props.iter().any(|p| p.kind == b"hvcC")
            {
                return None;
            }
        }
        Some(())
    }

    pub(crate) fn item(&self, id: u32) -> Option<(PreviewDisplaySize, u8)> {
        let mut dimensions = None;
        let mut rotation = None;
        for property in self.associations(id)? {
            match property.kind {
                b"ispe" => {
                    if dimensions.is_some()
                        || property.body.len() != 12
                        || property.body[..4] != [0; 4]
                    {
                        return None;
                    }
                    dimensions = Some(PreviewDisplaySize {
                        width: u32::try_from(number(property.body, 4, 4)?).ok()?,
                        height: u32::try_from(number(property.body, 8, 4)?).ok()?,
                    });
                }
                b"irot" => {
                    if rotation.is_some() || property.body.len() != 1 || property.body[0] > 3 {
                        return None;
                    }
                    rotation = Some(property.body[0]);
                }
                // These transforms require additional coordinate handling.
                b"imir" | b"clap" | b"pasp" => return None,
                _ => {}
            }
        }
        let dimensions = dimensions?;
        (dimensions.width > 0 && dimensions.height > 0)
            .then_some((dimensions, rotation.unwrap_or(0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut bytes = u32::try_from(body.len() + 8)
            .unwrap()
            .to_be_bytes()
            .to_vec();
        bytes.extend_from_slice(kind);
        bytes.extend_from_slice(body);
        bytes
    }

    fn dimensions(width: u32, height: u32) -> Vec<u8> {
        let mut body = vec![0; 4];
        body.extend_from_slice(&width.to_be_bytes());
        body.extend_from_slice(&height.to_be_bytes());
        atom(b"ispe", &body)
    }

    #[test]
    fn grid_color_requires_agreement_across_the_primary_tiles() {
        let props = [
            atom(b"colr", b"nclx\0\x01\0\x0d\0\x05\0"),
            atom(b"hvcC", &[1]),
            dimensions(7008, 4672),
        ]
        .concat();
        for (grid_id, second_color, expected) in [(7, 1, true), (8, 1, false), (7, 0, false)] {
            let ipma = [
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                3,
                0,
                1,
                2,
                1,
                2,
                0,
                2,
                2,
                second_color,
                2,
                0,
                7,
                1,
                3,
            ];
            let iprp = atom(
                b"iprp",
                &[atom(b"ipco", &props), atom(b"ipma", &ipma)].concat(),
            );
            let grid = atom(b"dimg", &[0, grid_id, 0, 2, 0, 1, 0, 2]);
            let refs = atom(b"iref", &[vec![0; 4], grid].concat());
            let bytes = atom(
                b"meta",
                &[vec![0; 4], atom(b"pitm", &[0, 0, 0, 0, 0, 7]), refs, iprp].concat(),
            );
            assert_eq!(
                Metadata::parse(&bytes).unwrap().grid_nclx().is_some(),
                expected
            );
        }
    }

    #[test]
    fn primary_uses_associations_instead_of_largest_size_or_first_rotation() {
        let properties = [
            dimensions(9999, 9999),
            atom(b"irot", &[1]),
            dimensions(7008, 4672),
            atom(b"irot", &[3]),
        ]
        .concat();
        // Primary item 7 references only properties 3 and 4. Cover both the
        // short and wide forms of item IDs and property associations.
        for wide in [false, true] {
            let pitm = if wide {
                vec![1, 0, 0, 0, 0, 0, 0, 7]
            } else {
                vec![0, 0, 0, 0, 0, 7]
            };
            let mut ipma = vec![u8::from(wide), 0, 0, u8::from(wide), 0, 0, 0, 1];
            ipma.extend_from_slice(if wide { &[0, 0, 0, 7] } else { &[0, 7] });
            ipma.push(2);
            ipma.extend_from_slice(if wide {
                &[0x80, 3, 0x80, 4]
            } else {
                &[0x83, 0x84]
            });
            let iprp = atom(
                b"iprp",
                &[atom(b"ipco", &properties), atom(b"ipma", &ipma)].concat(),
            );
            let bytes = atom(b"meta", &[vec![0; 4], atom(b"pitm", &pitm), iprp].concat());
            assert_eq!(
                Metadata::parse(&bytes).unwrap().primary(),
                Some((
                    PreviewDisplaySize {
                        width: 7008,
                        height: 4672
                    },
                    3
                ))
            );
            for end in 0..bytes.len() {
                assert!(Metadata::parse(&bytes[..end]).is_none());
            }
        }
    }

    #[test]
    fn verifies_each_items_own_transform_and_rejects_unhandled_transforms() {
        for (extra, expected) in [
            (atom(b"irot", &[1]), Some(1)),
            (atom(b"imir", &[0]), None),
            (atom(b"clap", &[0; 32]), None),
            (atom(b"irot", &[4]), None),
            (atom(b"pasp", &[0; 8]), None),
            (dimensions(720, 480), None),
        ] {
            let props = [
                dimensions(7008, 4672),
                atom(b"irot", &[3]),
                dimensions(720, 480),
                extra,
            ]
            .concat();
            let ipma = [0, 0, 0, 0, 0, 0, 0, 2, 0, 7, 2, 1, 2, 0, 8, 2, 3, 4];
            let iprp = atom(
                b"iprp",
                &[atom(b"ipco", &props), atom(b"ipma", &ipma)].concat(),
            );
            let bytes = atom(
                b"meta",
                &[vec![0; 4], atom(b"pitm", &[0, 0, 0, 0, 0, 7]), iprp].concat(),
            );
            let meta = Metadata::parse(&bytes).unwrap();
            assert_eq!(meta.preview_turn(7, (4672, 7008).into()), Some(3));
            assert_eq!(meta.preview_turn(7, (7008, 4672).into()), None);
            assert_eq!(meta.preview_turn(8, (480, 720).into()), expected);
            if expected.is_none() {
                assert!(meta.item(8).is_none());
            }
            assert!(meta.item(9).is_none());
        }
    }
}
