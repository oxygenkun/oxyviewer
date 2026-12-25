use super::{numbers, positive, value};
use crate::metadata::focus::{focus_orientation, orient_focus_info};
use crate::types::FocusInfo;
use oxy_metadata_parser::Tag;

pub(super) fn focus(tags: &[Tag], display: Option<(u32, u32)>) -> Option<FocusInfo> {
    point(tags, display).or_else(|| faces(tags, display))
}

fn dimensions(tags: &[Tag]) -> Option<(u32, u32)> {
    let exif_edge = |name| {
        value(tags, "EXIF", name)
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|v| *v > 0)
    };
    let width = positive(tags, "PanasonicImageWidth").or_else(|| exif_edge("ExifImageWidth"))?;
    let height = positive(tags, "PanasonicImageHeight").or_else(|| exif_edge("ExifImageHeight"))?;
    Some((width, height))
}

fn point(tags: &[Tag], display: Option<(u32, u32)>) -> Option<FocusInfo> {
    // Tag 0x004d is two unsigned rationals in [0,1], not an integer pixel pair.
    let position = value(tags, "MakerNotes", "AFPointPosition")?;
    let coordinates = position
        .split_whitespace()
        .map(str::parse::<f64>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let [x, y] = coordinates.as_slice() else {
        return None;
    };
    if !x.is_finite() || !y.is_finite() || !(0.0..=1.0).contains(x) || !(0.0..=1.0).contains(y) {
        return None;
    }
    // Prefer camera image dimensions, independent of the current preview size.
    let (width, height) = dimensions(tags)?;
    Some(orient_focus_info(
        width,
        height,
        (x * f64::from(width)).round() as u32,
        (y * f64::from(height)).round() as u32,
        None,
        focus_orientation(tags, width, height, display),
    ))
}

fn faces(tags: &[Tag], display: Option<(u32, u32)>) -> Option<FocusInfo> {
    let count = positive(tags, "NumFacePositions")?.min(5);
    let (width, height) = dimensions(tags)?;
    // FaceDetInfo uses the unrotated image scaled to 320 pixels wide.
    // Do not use the EXIF thumbnail's outer dimensions: a matching camera
    // JPEG may pad its 3:2 thumbnail to 160x120 while RW2 uses 160x106.
    // Both store identical face coordinates, excluding that padding.
    let canvas_width = 320.0;
    let canvas_height = canvas_width * f64::from(height) / f64::from(width);
    let orientation = focus_orientation(tags, width, height, display);
    let mut result = None::<FocusInfo>;
    for index in 1..=count {
        let coords = numbers(tags, &format!("Face{index}Position"));
        let [x, y, w, h] = coords.as_slice() else {
            continue;
        };
        if *x < 0
            || *y < 0
            || *w <= 0
            || *h <= 0
            || *x as f64 > canvas_width
            || *y as f64 > canvas_height
            || *w as f64 > canvas_width
            || *h as f64 > canvas_height
        {
            continue;
        }
        let scale_x = |v: i64| (v as f64 * f64::from(width) / canvas_width).round() as u32;
        let scale_y = |v: i64| (v as f64 * f64::from(height) / canvas_height).round() as u32;
        let point = orient_focus_info(
            width,
            height,
            scale_x(*x),
            scale_y(*y),
            Some((scale_x(*w).max(1), scale_y(*h).max(1))),
            orientation,
        );
        if let Some(result) = &mut result {
            result.regions.extend(point.regions);
        } else {
            result = Some(point);
        }
    }
    result
}
