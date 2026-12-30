//! Nikon's CropArea describes the sensor pixels used for the final image.
//! Match sensor margins against the independently probed, display-oriented
//! RAW frame. An asymmetric border requires a confirmed RAW image center.

use super::RawCrop;
use crate::{
    media_input::MediaInput,
    types::{EncodedDimensions, PixelDimensions, PreviewContentRect},
};
use oxy_metadata_parser::Tag;

#[cfg(any(target_os = "macos", windows))]
pub(crate) mod hlg;

pub(crate) fn is_ifd_icon(size: PixelDimensions) -> bool {
    matches!((size.width, size.height), (160, 120) | (120, 160))
}

pub(crate) fn has_padding(icon: PixelDimensions, area: PixelDimensions) -> bool {
    let width = u64::from(icon.width) * u64::from(area.height);
    let height = u64::from(icon.height) * u64::from(area.width);
    // Allow one pixel of rounding on either axis.
    width.abs_diff(height) > u64::from(area.width.max(area.height))
}

pub(crate) fn active_area(input: &MediaInput, canvas: PixelDimensions) -> Option<PixelDimensions> {
    from_tags(input.tags().ok()?, canvas)
}

/// Only the D6 medium grid needs a second look at the input after development.
pub(crate) fn may_retain_margins(developed: PixelDimensions) -> bool {
    matches!(
        (developed.width, developed.height),
        (4786, 3194) | (3194, 4786)
    )
}

/// Remove sensor margins only on the complete CFA grid, never from the camera JPEG.
pub(crate) fn crop(input: &MediaInput, developed: PixelDimensions) -> Option<RawCrop> {
    d6_crop(input.tags().ok()?, developed)
}

fn d6_crop(tags: &[Tag], developed: PixelDimensions) -> Option<RawCrop> {
    let (area, orientation) = verified_area(tags, developed)?;
    if (area.x, area.y, area.width, area.height) != (8, 7, 4770, 3180)
        || !confirmed(tags, "NIKON D6", "2393 1597")
    {
        return None;
    }
    RawCrop::new(area, area, orientation)?.with_sensor(4786, 3194)
}

fn confirmed(tags: &[Tag], model: &str, center: &str) -> bool {
    let matches = |group: &str, name: &str, expected: &str| {
        let mut values = tags.iter().filter(|t| t.group == group && t.name == name);
        values.next().is_some_and(|t| t.value == expected) && values.next().is_none()
    };
    matches("EXIF", "Model", model) && matches("MakerNotes", "RawImageCenter", center)
}

fn from_tags(tags: &[Tag], canvas: PixelDimensions) -> Option<PixelDimensions> {
    let (area, orientation) = verified_area(tags, canvas)?;
    Some(
        EncodedDimensions((area.width, area.height).into())
            .to_display(orientation)
            .0,
    )
}

fn verified_area(tags: &[Tag], canvas: PixelDimensions) -> Option<(PreviewContentRect, u8)> {
    let find = |group: &str, name: &str| {
        tags.iter()
            .find(|tag| tag.group == group && tag.name == name)
    };
    if !matches!(
        find("EXIF", "Make")?.value.as_str(),
        "NIKON CORPORATION" | "NIKON"
    ) {
        return None;
    }
    let orientation = find("EXIF", "Orientation")?
        .typed_value
        .as_ref()?
        .to_u32()?;
    let mut fields = find("MakerNotes", "CropArea")?
        .value
        .split_ascii_whitespace();
    let mut number = || fields.next()?.parse::<u32>().ok();
    let (x, y, width, height) = (number()?, number()?, number()?, number()?);
    if fields.next().is_some() || (x == 0 && y == 0) {
        return None;
    }
    let (sensor_width, sensor_height) = match orientation {
        1..=4 => (canvas.width, canvas.height),
        5..=8 => (canvas.height, canvas.width),
        _ => return None,
    };
    // A deliberate crop mode or a reduced preview cannot prove sensor detail.
    let fits = |extent: u32, margin: u32, sensor: u32| {
        extent > 0 && margin <= sensor / 200 && extent.checked_add(2 * margin) == Some(sensor)
    };
    if !fits(width, x, sensor_width) {
        return None;
    }
    // D850 medium NEF retains five rows above the active frame and
    // seven below. RawImageCenter independently locates the crop one
    // row above the center of this specific sensor grid.
    if !fits(height, y, sensor_height)
        && ((sensor_width, sensor_height) != (7104, 4728)
            || (x, y, width, height) != (15, 5, 7074, 4716)
            || !confirmed(tags, "NIKON D850", "3552 2363"))
    {
        return None;
    }
    Some((
        PreviewContentRect {
            x,
            y,
            width,
            height,
        },
        orientation as u8,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxy_metadata_parser::core::TagValue;

    fn tags(orientation: u16, area: &str) -> [Tag; 3] {
        [
            Tag::new("EXIF", "Make", "NIKON CORPORATION"),
            Tag::with_typed("EXIF", "Orientation", "", TagValue::U16(orientation)),
            Tag::new("MakerNotes", "CropArea", area),
        ]
    }

    #[test]
    fn padded_icons_are_distinct_from_ordinary_camera_previews() {
        assert!(is_ifd_icon((160, 120).into()));
        assert!(is_ifd_icon((120, 160).into()));
        assert!(!is_ifd_icon((640, 480).into()));
        assert!(has_padding((160, 120).into(), (8256, 5504).into()));
        assert!(has_padding((120, 160).into(), (5504, 8256).into()));
        assert!(!has_padding((160, 120).into(), (4000, 3000).into()));
        assert!(!has_padding((120, 160).into(), (3001, 4000).into()));
    }

    #[test]
    fn native_frame_uses_oriented_crop_coordinates() {
        let area = "12 8 8256 5504";
        for orientation in 1..=8 {
            let (canvas, expected) = if orientation >= 5 {
                ((5520, 8280), (5504, 8256))
            } else {
                ((8280, 5520), (8256, 5504))
            };
            assert_eq!(
                from_tags(&tags(orientation, area), canvas.into()),
                Some(expected.into())
            );
        }
    }

    #[test]
    fn d6_medium_crops_only_the_complete_developer_grid() {
        for orientation in 1..=8 {
            let mut metadata = tags(orientation, "8 7 4770 3180").to_vec();
            metadata.push(Tag::new("EXIF", "Model", "NIKON D6"));
            metadata.push(Tag::new("MakerNotes", "RawImageCenter", "2393 1597"));
            let (canvas, expected) = if orientation >= 5 {
                ((3194, 4786), (7, 8, 3180, 4770))
            } else {
                ((4786, 3194), (8, 7, 4770, 3180))
            };
            let canvas = canvas.into();
            let active = d6_crop(&metadata, canvas).unwrap();
            let rect = active.geometry(canvas, Some(canvas)).unwrap().content_rect;
            assert_eq!((rect.x, rect.y, rect.width, rect.height), expected);
            assert_eq!(
                from_tags(&metadata, canvas),
                Some((expected.2, expected.3).into())
            );
            assert!(active.geometry(canvas, None).is_none());
            assert!(d6_crop(&metadata, (expected.2, expected.3).into()).is_none());
            assert!(d6_crop(&metadata, (canvas.height, canvas.width).into()).is_none());
            metadata[4].value = "2393 1598".into();
            assert!(d6_crop(&metadata, canvas).is_none());
        }
    }

    #[test]
    fn d850_medium_needs_the_independent_center_and_the_complete_grid() {
        for orientation in 1..=8 {
            let (canvas, expected) = if orientation >= 5 {
                ((4728, 7104), (4716, 7074))
            } else {
                ((7104, 4728), (7074, 4716))
            };
            let mut metadata = tags(orientation, "15 5 7074 4716").to_vec();
            metadata.push(Tag::new("EXIF", "Model", "NIKON D850"));
            assert_eq!(from_tags(&metadata, canvas.into()), None);
            metadata.push(Tag::new("MakerNotes", "RawImageCenter", "3552 2363"));
            assert_eq!(from_tags(&metadata, canvas.into()), Some(expected.into()));
            assert_eq!(from_tags(&metadata, (canvas.1, canvas.0).into()), None);
            assert_eq!(from_tags(&metadata, (canvas.0 - 1, canvas.1).into()), None);
            for (index, value) in [
                (2, "15 4 7074 4716"),
                (2, "15 5 7074 4714"),
                (3, "NIKON Z 7"),
                (4, "3552 2364"),
            ] {
                let mut changed = metadata.clone();
                changed[index].value = value.into();
                assert_eq!(from_tags(&changed, canvas.into()), None);
            }
        }
    }

    #[test]
    fn unrelated_tags_offsets_larger_crops_and_invalid_fields_do_not_prove_detail() {
        let canvas = (8280, 5520).into();
        for area in [
            "0 0 8256 5504",
            "12 7 8256 5504",
            "12 8 8255 5504",
            "12 8 8256",
            "12 8 8256 5504 0",
            "60 40 8160 5440",
            "4294967295 0 1 5520",
            "1 0 4294967295 5520",
        ] {
            assert_eq!(from_tags(&tags(1, area), canvas), None, "{area}");
        }
        let mut invalid = tags(1, "12 8 8256 5504");
        invalid[0].value = "SONY".into();
        assert_eq!(from_tags(&invalid, canvas), None);
        let mut invalid = tags(1, "12 8 8256 5504");
        invalid[2].group = "XMP";
        assert_eq!(from_tags(&invalid, canvas), None);
    }
}
