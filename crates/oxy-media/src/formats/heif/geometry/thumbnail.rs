//! Camera-authored, direct-file thumbnails only. libheif verifies ownership,
//! opacity and oriented geometry before this second, independent item walk.
use super::{Metadata, boxes, meta_body, number, unique};
use crate::formats::heif::single;
use std::borrow::Cow;

fn extent(loc: &[u8], id: u32) -> Option<(usize, usize)> {
    // iloc v1, 32-bit offset and length, no base offset or extent index.
    let rows = loc.strip_prefix(&[1, 0, 0, 0, 0x44, 0])?;
    let count = number(rows, 0, 2)? as usize;
    if count > 256 || rows.len() != 2 + count * 16 {
        return None;
    }
    let mut found = None;
    for row in rows[2..].as_chunks::<16>().0 {
        if row[6..8] != [0, 1] {
            return None;
        }
        if number(row, 0, 2)? == u64::from(id) {
            if found.is_some() || row[2..6] != [0; 4] {
                return None;
            }
            found = Some((number(row, 8, 4)? as usize, number(row, 12, 4)? as usize));
        }
    }
    found
}

fn item_data(bytes: &[u8], id: u32) -> Option<(&[u8], &[u8])> {
    let meta = boxes(meta_body(bytes)?.get(4..)?)?;
    let info = unique(&meta, b"iinf")?.strip_prefix(&[0; 4])?;
    if info.len() > 64 * 1024 {
        return None;
    }
    let entries = boxes(info.get(2..)?)?;
    if entries.len() != number(info, 0, 2)? as usize || entries.len() > 256 {
        return None;
    }
    let mut matches = entries
        .iter()
        .filter(|e| e.kind == b"infe" && number(e.body, 4, 2) == Some(u64::from(id)));
    let entry = matches.next()?.body;
    if matches.next().is_some() || entry.get(..4)? != [2, 0, 0, 0] || entry.get(6..8)? != [0, 0] {
        return None;
    }
    let (offset, length) = extent(unique(&meta, b"iloc")?, id)?;
    if !(8..=4 * 1024 * 1024).contains(&length) {
        return None;
    }
    Some((
        entry.get(8..12)?,
        bytes.get(offset..offset.checked_add(length)?)?,
    ))
}

impl<'a> Metadata<'a> {
    /// Some cameras repeat the same profile in separate property boxes.
    /// Require byte equality and actual linkage to the primary or every tile.
    fn camera_profile(&self) -> Option<&'a [u8]> {
        let mut profiles = self.properties.iter().filter(|p| p.kind == b"colr");
        let color = profiles.next()?.body;
        if profiles.any(|p| p.body != color) {
            return None;
        }
        let primary = self.associations(self.primary_id)?;
        if primary.iter().any(|p| p.kind == b"hvcC") {
            if !primary.iter().any(|p| p.kind == b"colr") {
                return None;
            }
        } else {
            self.require_color_on_grid_tiles()?;
        }
        Some(color)
    }

    pub(crate) fn thumbnail(&self, bytes: &'a [u8], id: u32) -> Option<Cow<'a, [u8]>> {
        let (size, turn) = self.item(id)?;
        let coded = (size.width, size.height);
        if self.primary()?.1 != turn || !matches!(coded, (1620, 1080) | (1920, 1280)) {
            return None;
        }
        let (kind, data) = item_data(bytes, id)?;
        let props = self.associations(id)?;
        let color = self.camera_profile()?;
        match kind {
            b"hvc1" if coded == (1620, 1080) => {
                let property = |kind: &[u8]| {
                    let mut iter = props.iter().filter(|p| p.kind == kind);
                    let body = iter.next()?.body;
                    iter.next().is_none().then_some(body)
                };
                let config = property(b"hvcC")?;
                let pixels = property(b"pixi")?;
                if property(b"colr")? != color
                    || !matches!(
                        color,
                        b"nclx\0\x09\0\x10\0\x09\x80" | b"nclx\0\x09\0\x12\0\x09\x80"
                    )
                    || pixels != [0, 0, 0, 0, 3, 10, 10, 10]
                    || config.first() != Some(&1)
                    || config.get(21)? & 3 != 3
                    || data.get(4..6)? != [38, 1]
                {
                    return None;
                }
                single::Item {
                    coded,
                    rotation: turn,
                    config,
                    color,
                    pixels,
                }
                .wrap(data)
                .map(Cow::Owned)
            }
            b"jpeg"
                if turn == 0
                    && matches!(
                        color,
                        b"nclx\0\x01\0\x0d\0\x05\0" | b"nclx\0\x01\0\x0d\0\x05\x80"
                    ) =>
            {
                let header = crate::formats::jpeg::probe(
                    &mut std::io::Cursor::new(data),
                    data.len() as u64,
                    || false,
                )
                .ok()?;
                let dimensions = header.encoded_dimensions?.0;
                (header.complete
                    && header.exif.orientation.is_none()
                    && !header.has_icc
                    && !header.has_edit_metadata
                    && (dimensions.width, dimensions.height) == coded
                    && data.ends_with(&[255, 217]))
                .then_some(Cow::Borrowed(data))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requires_a_linked_primary_profile_and_rejects_color_conflicts() {
        use super::super::BoxView;
        let color = b"nclx\0\x09\0\x10\0\x09\x80";
        let mut metadata = Metadata {
            primary_id: 1,
            references: None,
            iprp: vec![BoxView {
                kind: b"ipma",
                body: &[0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 2, 1, 2],
            }],
            properties: vec![
                BoxView {
                    kind: b"hvcC",
                    body: &[1],
                },
                BoxView {
                    kind: b"colr",
                    body: color,
                },
                BoxView {
                    kind: b"colr",
                    body: color,
                },
            ],
        };
        assert_eq!(metadata.camera_profile(), Some(color.as_slice()));
        metadata.properties[2].body = b"nclx\0\x09\0\x12\0\x09\x80";
        assert!(metadata.camera_profile().is_none());
        metadata.properties[2].body = color;
        metadata.iprp[0].body = &[0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 1, 1];
        assert!(metadata.camera_profile().is_none());
    }

    #[test]
    fn rejects_indirect_duplicate_and_truncated_extents() {
        let mut loc = vec![1, 0, 0, 0, 0x44, 0, 0, 1];
        let entry = [2, 1, 0, 0, 0, 0, 0, 1, 0, 0, 2, 0, 0, 0, 0, 100];
        loc.extend(entry);
        assert_eq!(extent(&loc, 513), Some((512, 100)));
        assert_eq!(extent(&loc, 512), None);
        assert_eq!(extent(&loc[..22], 513), None);
        loc[11] = 1;
        assert_eq!(extent(&loc, 513), None);
        loc[11] = 0;
        loc[7] = 2;
        loc.extend(entry);
        assert_eq!(extent(&loc, 513), None);
    }
}
