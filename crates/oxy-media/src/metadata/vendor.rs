//! Select MakerNote readers from the embedded EXIF make, never an XMP override.
use super::TagLookup;
use crate::types::{CaptureMetadata, FocusInfo};
use oxy_metadata_parser::Tag;

mod canon;
mod panasonic;
mod sony;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CameraVendor {
    Sony,
    Canon,
    Panasonic,
    Other,
}

impl CameraVendor {
    fn from_make(make: Option<&str>) -> Self {
        let name = make
            .unwrap_or_default()
            .split_ascii_whitespace()
            .next()
            .unwrap_or_default();
        if name.eq_ignore_ascii_case("sony") {
            Self::Sony
        } else if name.eq_ignore_ascii_case("canon") {
            Self::Canon
        } else if name.eq_ignore_ascii_case("panasonic") {
            Self::Panasonic
        } else {
            Self::Other
        }
    }
}

pub(super) fn apply_capture(values: &TagLookup<'_>, capture: &mut CaptureMetadata) {
    match CameraVendor::from_make(capture.camera_make.as_deref()) {
        CameraVendor::Sony => sony::apply(values, capture),
        CameraVendor::Canon => canon::apply(values, capture),
        CameraVendor::Panasonic | CameraVendor::Other => {}
    }
}

pub(super) fn focus(tags: &[Tag], display: Option<(u32, u32)>) -> Option<FocusInfo> {
    let make = value(tags, "EXIF", "Make");
    match CameraVendor::from_make(make) {
        CameraVendor::Sony => sony::focus(tags, display),
        CameraVendor::Canon => canon::focus(tags, display),
        CameraVendor::Panasonic => panasonic::focus(tags, display),
        // A standalone Sony MakerNote may lack the parent EXIF directory.
        CameraVendor::Other if make.is_none_or(|name| name.trim().is_empty()) => {
            sony::focus(tags, display)
        }
        CameraVendor::Other => None,
    }
}

fn value<'a>(tags: &'a [Tag], group: &str, name: &str) -> Option<&'a str> {
    TagLookup::new(tags).value(group, name)
}

fn numbers(tags: &[Tag], name: &str) -> Vec<i64> {
    value(tags, "MakerNotes", name)
        .unwrap_or_default()
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter_map(|part| part.parse().ok())
        .collect()
}

fn positive(tags: &[Tag], name: &str) -> Option<u32> {
    u32::try_from(*numbers(tags, name).first()?)
        .ok()
        .filter(|v| *v > 0)
}
