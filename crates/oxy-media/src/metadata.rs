//! Format-neutral metadata reads and normalization, without application state.
use crate::types::CaptureMetadata;
use oxy_metadata_parser::Tag;
use std::path::Path;
use thiserror::Error;

mod capture;
mod engine;
mod focus;
mod vendor;
pub mod xmp;
pub use crate::formats::heif::quirks::sony::is_shif as is_sony_hif;
#[cfg(test)]
pub(crate) use crate::sony_hif_fixture;
pub use engine::{
    MetadataDocument, MetadataReader, NativeMetadataReader, RawMetadataTag,
    editable_from_embedded_xmp, heif_metadata_digest, heif_summary_xmp, read_with_dimensions,
};
use xmp::{
    is_rejected_xmp_rating, normalize_color_label, parse_pick_label, parse_xmp_rating, xmp_value,
};
use xmp::{xmp_array_values, xmp_prefixed_value};

#[derive(Debug, Error)]
pub enum MetadataReadError {
    #[error("metadata read failed: {0}")]
    Read(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl MetadataDocument {
    /// Overlay the explicitly supplied sidecar while retaining embedded capture
    /// fields that its XMP does not contain. The caller owns sidecar discovery.
    pub fn apply_sidecar(&mut self, xml: &str) -> Result<(), MetadataReadError> {
        let tags = oxy_metadata_parser::xmp_tags(xml)
            .map_err(|error| MetadataReadError::Read(error.to_string()))?;
        self.editable = xmp::editable_from_sidecar_xml(xml);
        capture::overlay_xmp(&mut self.capture, &tags);
        Ok(())
    }
}

/// Lightweight capture facts used for chronological grouping. This deliberately
/// avoids the full native reader's HEIF item and chroma inspection.
pub fn read_capture_summary(path: &Path) -> Result<CaptureMetadata, MetadataReadError> {
    let input = crate::media_input::MediaInput::open(path)?;
    Ok(capture::from_tags(input.tags()?, path))
}

pub(crate) fn format_number(value: f64) -> String {
    if (value - value.round()).abs() < 0.005 {
        format!("{value:.0}")
    } else {
        format!("{value:.2}").trim_end_matches('0').to_owned()
    }
}

struct TagLookup<'a> {
    tags: &'a [Tag],
}

impl<'a> TagLookup<'a> {
    fn new(tags: &'a [Tag]) -> Self {
        Self { tags }
    }

    fn value(&self, group: &str, name: &str) -> Option<&'a str> {
        self.tags
            .iter()
            .find(|tag| tag.group == group && tag.name == name)
            .map(|tag| tag.value.as_str())
    }
}
