//! Restart-safe metadata facts from a native read, before applying any sidecar.
use crate::{
    browse::types::AssetSummary,
    metadata::{MetadataDocument, MetadataReader, NativeMetadataReader},
    storage::{Connection, StoreError},
};
use oxy_media::{
    metadata::MetadataReadError,
    types::{CaptureMetadata, EditableMetadata, FocusInfo},
};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Serialize, Deserialize)]
pub(crate) struct EmbeddedMetadata {
    pub(crate) editable: EditableMetadata,
    capture: CaptureMetadata,
    focus: Option<FocusInfo>,
    dimensions: Option<(u32, u32)>,
}

impl EmbeddedMetadata {
    pub(crate) fn read(
        asset: &AssetSummary,
    ) -> (Option<(u32, u32)>, Result<Self, MetadataReadError>) {
        let dimensions = oxy_media::dimensions(&asset.path, asset.kind)
            .ok()
            .map(|value| (value.width, value.height));
        let facts = NativeMetadataReader
            .read(&asset.path, dimensions)
            .map(|document| Self {
                editable: document.embedded_editable,
                capture: document.capture,
                focus: document.focus,
                dimensions,
            });
        (dimensions, facts)
    }

    pub(crate) fn dimensions(&self) -> Option<(u32, u32)> {
        self.dimensions
    }

    pub(crate) fn document(&self) -> MetadataDocument {
        MetadataDocument {
            editable: self.editable.clone(),
            embedded_editable: self.editable.clone(),
            capture: self.capture.clone(),
            focus: self.focus.clone(),
            ..Default::default()
        }
    }
}

// Increment when native interpretation changes enough to require a reread.
fn cache_revision(source_revision: &str) -> String {
    format!("1:{source_revision}")
}

pub(crate) fn contains(
    connection: &Connection,
    path: &Path,
    source_revision: &str,
) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM embedded_metadata_cache WHERE path=?1 AND source_revision=?2) AS cached",
        params![path.to_string_lossy(), cache_revision(source_revision)],
        |row| row.get("cached"),
    )
}

pub(crate) fn load(
    connection: &Connection,
    path: &Path,
    source_revision: &str,
) -> rusqlite::Result<Option<EmbeddedMetadata>> {
    let json: Option<String> = connection
        .query_row(
            "SELECT facts FROM embedded_metadata_cache WHERE path=?1 AND source_revision=?2",
            params![path.to_string_lossy(), cache_revision(source_revision)],
            |row| row.get("facts"),
        )
        .optional()?;
    Ok(json.and_then(|json| serde_json::from_str(&json).ok()))
}

pub(crate) fn store(
    connection: &Connection,
    path: &Path,
    source_revision: &str,
    facts: &EmbeddedMetadata,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO embedded_metadata_cache(path, source_revision, facts) VALUES (?1, ?2, ?3)
         ON CONFLICT(path) DO UPDATE SET source_revision=excluded.source_revision, facts=excluded.facts",
        params![path.to_string_lossy(), cache_revision(source_revision), serde_json::to_string(facts)?],
    )?;
    Ok(())
}
