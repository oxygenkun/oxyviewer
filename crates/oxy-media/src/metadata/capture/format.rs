use super::TagLookup;
use crate::types::{AssetKind, CaptureMetadata};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ImageType {
    Jpeg,
    Heif,
    Raw,
    Tiff,
    Other,
}

impl ImageType {
    pub(super) fn from_path(path: &Path) -> Self {
        match AssetKind::from_path(path) {
            Some(AssetKind::Jpeg) => Self::Jpeg,
            Some(AssetKind::Heif) => Self::Heif,
            Some(AssetKind::Raw) => Self::Raw,
            Some(AssetKind::Tiff) => Self::Tiff,
            // AVIF metadata is readable even though browsing does not admit it.
            None if path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("avif")) =>
            {
                Self::Heif
            }
            _ => Self::Other,
        }
    }
}

pub(super) fn apply(image_type: ImageType, values: &TagLookup<'_>, capture: &mut CaptureMetadata) {
    let value = match image_type {
        ImageType::Jpeg => values
            .value("JPEG", "ChromaSubsampling")
            .or_else(|| values.value("EXIF", "YCbCrSubSampling")),
        ImageType::Heif => values
            .value("HEIF", "ChromaFormat")
            .or_else(|| values.value("EXIF", "YCbCrSubSampling")),
        ImageType::Raw | ImageType::Tiff | ImageType::Other => {
            values.value("EXIF", "YCbCrSubSampling")
        }
    };
    capture.chroma_subsampling = value.and_then(normalize_chroma_subsampling);
}

fn normalize_chroma_subsampling(value: &str) -> Option<String> {
    let compact = value
        .trim()
        .trim_start_matches("YCbCr")
        .replace([',', 'x'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let normalized = match compact.as_str() {
        "4:0:0" | "4:1:0" | "4:1:1" | "4:2:0" | "4:2:2" | "4:4:0" | "4:4:4" => compact.as_str(),
        "1 1" => "4:4:4",
        "1 2" => "4:4:0",
        "2 1" => "4:2:2",
        "2 2" => "4:2:0",
        "4 1" => "4:1:1",
        "4 2" => "4:1:0",
        _ => return None,
    };
    Some(normalized.to_owned())
}
