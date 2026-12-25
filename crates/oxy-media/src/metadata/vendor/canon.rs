use super::{numbers, positive, value};
use crate::metadata::{
    TagLookup,
    focus::{focus_orientation, orient_focus_info},
};
use crate::types::{CaptureMetadata, FocusInfo};
use oxy_metadata_parser::Tag;

pub(super) fn apply(values: &TagLookup<'_>, capture: &mut CaptureMetadata) {
    capture.color_temperature = values
        .value("MakerNotes", "ColorTemperature")
        .and_then(normalize_color_temperature);
    capture.tint = values
        .value("MakerNotes", "WBShiftGM")
        .and_then(normalize_tint);
    capture.dynamic_range_optimizer = values
        .value("MakerNotes", "AutoLightingOptimizer")
        .and_then(normalize_auto_lighting_optimizer);
}

/// Canon CameraSettings ColorTemperature is a plain Kelvin value; 0 or
/// negative means the camera did not record one.
fn normalize_color_temperature(value: &str) -> Option<String> {
    let value = value.trim();
    match value.parse::<i32>() {
        Ok(kelvin) if kelvin > 0 => Some(format!("{kelvin} K")),
        _ => None,
    }
}

/// Canon WBShiftGM: positive shifts toward yellow/green, negative toward
/// magenta (opposite sign convention to Sony's ColorCompensationFilter).
fn normalize_tint(value: &str) -> Option<String> {
    let tint = value.trim().parse::<i32>().ok()?;
    Some(match tint.cmp(&0) {
        std::cmp::Ordering::Less => format!("{tint} (M)"),
        std::cmp::Ordering::Equal => "0".to_owned(),
        std::cmp::Ordering::Greater => format!("+{tint} (G)"),
    })
}

/// Canon's DRO equivalent is Auto Lighting Optimizer; the parser already
/// prints human-readable levels (Standard/Low/Strong/Off).
fn normalize_auto_lighting_optimizer(value: &str) -> Option<String> {
    let value = value.trim();
    if value.is_empty() || value.starts_with("Unknown") {
        return None;
    }
    Some(value.to_owned())
}

pub(super) fn focus(tags: &[Tag], display: Option<(u32, u32)>) -> Option<FocusInfo> {
    // https://exiftool.org/TagNames/Canon.html#AFInfo2
    // EOS uses a centered, upward-positive Y axis; PowerShot uses downward Y.
    let width = positive(tags, "AFImageWidth")?;
    let height = positive(tags, "AFImageHeight")?;
    let valid = positive(tags, "ValidAFPoints")? as usize;
    let xs = numbers(tags, "AFAreaXPositions");
    let ys = numbers(tags, "AFAreaYPositions");
    let widths = numbers(tags, "AFAreaWidths");
    let heights = numbers(tags, "AFAreaHeights");
    let indices = numbers(tags, "AFPointsInFocus");
    // A selected point does not prove focus lock. Never draw every candidate
    // when the in-focus mask is empty (including manual-focus shots).
    let orientation = focus_orientation(tags, width, height, display);
    let eos = value(tags, "EXIF", "Model").is_some_and(|model| model.contains("EOS"));
    let mut result = None::<FocusInfo>;
    for index in indices {
        let Ok(index) = usize::try_from(index) else {
            continue;
        };
        if index >= valid || index >= xs.len() || index >= ys.len() {
            continue;
        }
        let x = i64::from(width) / 2 + xs[index];
        let y = i64::from(height) / 2 + if eos { -ys[index] } else { ys[index] };
        if !(0..=i64::from(width)).contains(&x) || !(0..=i64::from(height)).contains(&y) {
            continue;
        }
        let frame_edge = |values: &[i64], fallback| {
            values
                .get(index)
                .and_then(|v| u32::try_from(*v).ok())
                .filter(|v| *v > 0)
                .or_else(|| positive(tags, fallback))
        };
        let frame = frame_edge(&widths, "AFAreaWidth").zip(frame_edge(&heights, "AFAreaHeight"));
        let point = orient_focus_info(width, height, x as u32, y as u32, frame, orientation);
        if let Some(result) = &mut result {
            for region in point.regions {
                if !result.regions.contains(&region) {
                    result.regions.push(region);
                }
            }
        } else {
            result = Some(point);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::capture::from_tags;
    use std::path::Path;

    #[test]
    fn maps_canon_maker_notes_to_capture_fields() {
        let tags = [
            Tag::new("EXIF", "Make", "Canon"),
            Tag::new("MakerNotes", "ColorTemperature", "4500"),
            Tag::new("MakerNotes", "WBShiftGM", "2"),
            Tag::new("MakerNotes", "AutoLightingOptimizer", "Standard"),
        ];
        let capture = from_tags(&tags, Path::new("photo.cr3"));
        assert_eq!(capture.color_temperature.as_deref(), Some("4500 K"));
        assert_eq!(capture.tint.as_deref(), Some("+2 (G)"));
        assert_eq!(capture.dynamic_range_optimizer.as_deref(), Some("Standard"));
    }

    #[test]
    fn rejects_missing_canon_color_temperature() {
        for value in ["0", "-1", ""] {
            assert_eq!(normalize_color_temperature(value), None);
        }
    }

    #[test]
    fn canon_tint_signs_toward_green_and_magenta() {
        assert_eq!(normalize_tint("-3").as_deref(), Some("-3 (M)"));
        assert_eq!(normalize_tint("0").as_deref(), Some("0"));
        assert_eq!(normalize_tint("2").as_deref(), Some("+2 (G)"));
    }

    #[test]
    fn drops_unknown_auto_lighting_optimizer() {
        assert_eq!(normalize_auto_lighting_optimizer("Unknown (7)"), None);
        assert_eq!(normalize_auto_lighting_optimizer(""), None);
        assert_eq!(
            normalize_auto_lighting_optimizer("Off").as_deref(),
            Some("Off")
        );
    }
}
