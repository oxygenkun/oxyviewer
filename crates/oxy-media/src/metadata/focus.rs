//! Normalize camera AF coordinates in the EXIF-oriented display space.
use crate::types::{FocusInfo, FocusRegion};
use oxy_metadata_parser::{Tag, core::TagValue};

pub(super) fn focus_orientation(
    tags: &[Tag],
    width: u32,
    height: u32,
    display_dimensions: Option<(u32, u32)>,
) -> u16 {
    tags.iter()
        .find(|tag| tag.group == "EXIF" && tag.name == "Orientation")
        .and_then(|tag| tag.typed_value.as_ref())
        .and_then(TagValue::to_u32)
        .and_then(|value| u16::try_from(value).ok())
        .filter(|value| (1..=8).contains(value))
        .or_else(|| {
            tags.iter()
                .find(|tag| tag.group == "HEIF" && tag.name == "Rotation")
                .and_then(|tag| tag.value.parse::<u16>().ok())
                .and_then(|rotation| match rotation {
                    0 => Some(1),
                    90 => Some(6),
                    180 => Some(3),
                    270 => Some(8),
                    _ => None,
                })
        })
        .unwrap_or_else(|| {
            display_dimensions
                .filter(|(display_width, display_height)| {
                    (width > height) != (*display_width > *display_height)
                })
                .map_or(1, |_| 6)
        })
}

pub(super) fn orient_focus_info(
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    frame_size: Option<(u32, u32)>,
    orientation: u16,
) -> FocusInfo {
    let (coordinate_width, coordinate_height, center_x, center_y, swap_frame_axes) =
        match orientation {
            2 => (width, height, width.saturating_sub(x), y, false),
            3 => (
                width,
                height,
                width.saturating_sub(x),
                height.saturating_sub(y),
                false,
            ),
            4 => (width, height, x, height.saturating_sub(y), false),
            5 => (height, width, y, x, true),
            6 => (height, width, height.saturating_sub(y), x, true),
            7 => (
                height,
                width,
                height.saturating_sub(y),
                width.saturating_sub(x),
                true,
            ),
            8 => (height, width, y, width.saturating_sub(x), true),
            _ => (width, height, x, y, false),
        };
    let (frame_width, frame_height) = frame_size
        .map(|(frame_width, frame_height)| {
            if swap_frame_axes {
                (frame_height, frame_width)
            } else {
                (frame_width, frame_height)
            }
        })
        .unzip();
    FocusInfo {
        coordinate_width,
        coordinate_height,
        regions: vec![FocusRegion {
            center_x,
            center_y,
            width: frame_width,
            height: frame_height,
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotates_focus_location_and_exact_frame_size() {
        let info = orient_focus_info(7_008, 4_672, 1_204, 2_277, Some((219, 217)), 6);
        assert_eq!(info.coordinate_width, 4_672);
        assert_eq!(info.coordinate_height, 7_008);
        assert_eq!(info.regions[0].center_x, 2_395);
        assert_eq!(info.regions[0].center_y, 1_204);
        assert_eq!(info.regions[0].width, Some(217));
        assert_eq!(info.regions[0].height, Some(219));
    }
}
