//! Versioned observations of read-only embedded tags and adjacent XMP.
use crate::{
    browse::types::AssetSummary,
    metadata::MetadataDocument,
    resources::embedded_metadata::{self, EmbeddedMetadata},
    storage::Store,
};
use oxy_media::{source::observe_media_file, types::EditableMetadata};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Source {
    revision: String,
    pub canonical_path: PathBuf,
    size_bytes: u64,
    modified_at_ms: u64,
}

impl Source {
    pub(crate) fn read(path: &Path) -> std::io::Result<Self> {
        observe_media_file(path).map(|observed| Self::from_observation(&observed))
    }

    pub(crate) fn from_observation(observed: &oxy_media::source::FileObservation) -> Self {
        Self {
            revision: observed.revision_id(),
            canonical_path: observed.canonical_path.clone(),
            size_bytes: observed.size_bytes,
            modified_at_ms: observed.modified_at_ms,
        }
    }

    pub(crate) fn revision(&self) -> &str {
        &self.revision
    }
}

#[derive(Default)]
pub(crate) struct KeywordObservation {
    pub source_version: Option<String>,
    pub source_size: u64,
    pub source_modified: u64,
    pub keywords: Vec<String>,
    pub hierarchical: Vec<String>,
    pub sidecar_version: Option<String>,
}

#[derive(Default)]
pub(crate) struct ObservationOutcome {
    pub failed: bool,
    pub mirror_pending: bool,
    pub assignments_changed: bool,
}

pub(crate) struct SidecarInput<'a> {
    pub present: bool,
    pub values: &'a EditableMetadata,
    pub version: &'a str,
    pub previous: Option<(String, String)>,
}

#[derive(Clone, Copy)]
pub(crate) enum EmbeddedInput<'a> {
    Deferred,
    Read,
    Observed(&'a Source, Option<&'a EmbeddedMetadata>),
}

pub(crate) struct TagCollector {
    store: Arc<Store>,
    files: Arc<crate::files::FsCatalog>,
    gates: Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>,
}

impl TagCollector {
    pub(crate) fn new(store: Arc<Store>, files: Arc<crate::files::FsCatalog>) -> Self {
        Self {
            store,
            files,
            gates: Mutex::default(),
        }
    }

    // Detail publication passes the native read it already made, bound to the
    // version captured before that read. A scan never overwrites a newer result.
    pub(crate) fn collect(
        &self,
        asset: &AssetSummary,
        embedded_input: EmbeddedInput<'_>,
        snapshot: Option<&crate::metadata::SidecarSnapshot>,
        roots_revision: u64,
        cancelled: impl Fn() -> bool,
    ) -> Result<ObservationOutcome, String> {
        let path = &asset.path;
        let gate = {
            let mut gates = self.gates.lock();
            if gates.len() >= 64 {
                gates.retain(|_, gate| gate.strong_count() > 0);
            }
            gates.get(path).and_then(Weak::upgrade).unwrap_or_else(|| {
                let gate = Arc::new(Mutex::new(()));
                gates.insert(path.clone(), Arc::downgrade(&gate));
                gate
            })
        };
        let _guard = gate.lock();
        let _cutover = self.files.migration_cutover.read();
        if cancelled() {
            return Ok(ObservationOutcome::default());
        }
        let include_sidecar = !matches!(embedded_input, EmbeddedInput::Read);
        let (previous, roots) = {
            let connection = self.store.read();
            (
                load(&connection, path).map_err(|error| error.to_string())?,
                crate::library::repo::list_roots(&connection).map_err(|error| error.to_string())?,
            )
        };
        // Outside a registered root there is no authorized tag work. Avoid
        // probing the photo and sidecar again for a direct file open.
        if !roots.iter().any(|root| path.starts_with(root)) {
            return Ok(ObservationOutcome::default());
        }
        let allows_source = |observed: &Source| {
            roots
                .iter()
                .map(Path::new)
                .any(|root| path.starts_with(root) && observed.canonical_path.starts_with(root))
        };
        let sidecar_path = crate::files::sidecar_path(path);
        let sidecar = include_sidecar
            .then(|| {
                sidecar_source(&sidecar_path).and_then(|sidecar| {
                    if sidecar.as_ref().is_some_and(|proof| !allows_source(proof)) {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "sidecar is outside the registered root",
                        ));
                    }
                    Ok(sidecar)
                })
            })
            .transpose();
        let mut outcome = ObservationOutcome {
            failed: sidecar.is_err(),
            ..Default::default()
        };
        let sidecar = sidecar.ok().flatten();
        let sidecar_version = sidecar.as_ref().map(|present| {
            present
                .as_ref()
                .map_or("missing", |proof| proof.revision.as_str())
        });
        let read_sidecar =
            sidecar_version.is_some() && previous.sidecar_version.as_deref() != sidecar_version;
        if !read_sidecar && matches!(embedded_input, EmbeddedInput::Deferred) {
            return Ok(outcome);
        }
        let source = Source::read(path).map_err(|error| error.to_string())?;
        if matches!(embedded_input, EmbeddedInput::Observed(before, _) if *before != source) {
            return Err("photo changed during metadata read".into());
        }
        if !allows_source(&source) {
            return Ok(ObservationOutcome::default());
        }
        let read_embedded = match embedded_input {
            EmbeddedInput::Deferred => false,
            EmbeddedInput::Observed(..) => true,
            EmbeddedInput::Read => {
                previous.source_version.as_deref() != Some(source.revision())
                    || !embedded_metadata::contains(&self.store.read(), path, source.revision())
                        .map_err(|error| error.to_string())?
            }
        };
        if !read_embedded && !read_sidecar {
            return Ok(outcome);
        }
        let xmp_state = if read_sidecar {
            super::repo::xmp_state(&self.store.read(), &path.to_string_lossy())
                .map_err(|error| error.to_string())?
        } else {
            None
        };
        let xmp = if read_sidecar {
            match sidecar.as_ref().and_then(Option::as_ref) {
                Some(current) => match read_xmp(&sidecar_path, current, snapshot) {
                    Ok(values) => Some((true, values)),
                    Err(_) => {
                        outcome.failed = true;
                        None
                    }
                },
                None => Some((false, EditableMetadata::default())),
            }
        } else {
            None
        };
        let read_result = if read_embedded && matches!(embedded_input, EmbeddedInput::Read) {
            EmbeddedMetadata::read(asset).1.ok()
        } else {
            None
        };
        let embedded = match embedded_input {
            EmbeddedInput::Observed(_, facts) => facts,
            _ => read_result.as_ref(),
        };
        outcome.failed |= read_embedded && embedded.is_none();
        if embedded.is_none() && xmp.is_none() {
            return Ok(outcome);
        }
        if cancelled() {
            return Ok(ObservationOutcome::default());
        }
        if Source::read(path).ok().as_ref() != Some(&source) {
            return Err("photo changed during tag observation".into());
        }
        let xmp = xmp.filter(|_| {
            let unchanged = sidecar_source(&sidecar_path).ok() == sidecar;
            outcome.failed |= !unchanged;
            unchanged
        });
        let mut connection = self.store.write();
        crate::app::workflows::tag_observation::commit(
            &mut connection,
            asset,
            &source,
            roots_revision,
            embedded,
            xmp.as_ref()
                .zip(sidecar_version)
                .map(|((present, values), version)| SidecarInput {
                    present: *present,
                    values,
                    version,
                    previous: xmp_state,
                }),
            outcome,
            cancelled,
        )
        .map_err(|error| error.to_string())
    }

    pub(crate) fn roots_revision(&self) -> Result<u64, String> {
        crate::browse::repo::tag_revisions(&self.store.read())
            .map(|(_, roots)| roots)
            .map_err(|error| error.to_string())
    }

    pub(crate) fn cached_metadata(&self, path: &Path, source: &Source) -> Option<EmbeddedMetadata> {
        embedded_metadata::load(&self.store.read_projection(), path, source.revision())
            .ok()
            .flatten()
    }
}

fn sidecar_source(path: &Path) -> std::io::Result<Option<Source>> {
    match Source::read(path) {
        Ok(source) => Ok(Some(source)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => match path.symlink_metadata()
        {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            _ => Err(error),
        },
        Err(error) => Err(error),
    }
}

fn read_xmp(
    path: &Path,
    source: &Source,
    snapshot: Option<&crate::metadata::SidecarSnapshot>,
) -> Result<EditableMetadata, crate::metadata::MetadataError> {
    let mut document = MetadataDocument::default();
    if let Some(snapshot) = snapshot {
        if snapshot.revision != source.revision() {
            return Err(crate::metadata::MetadataError::Read(
                "sidecar changed during metadata read".into(),
            ));
        }
        document.apply_sidecar(snapshot.text()?)?;
    } else {
        document.apply_sidecar(&std::fs::read_to_string(path)?)?;
    }
    Ok(document.editable)
}

fn load(connection: &Connection, path: &Path) -> rusqlite::Result<KeywordObservation> {
    Ok(connection
        .query_row(
            "SELECT source_version, sidecar_version FROM tag_observations WHERE asset_path=?1",
            [path.to_string_lossy()],
            |row| {
                Ok(KeywordObservation {
                    source_version: row.get("source_version")?,
                    sidecar_version: row.get("sidecar_version")?,
                    ..Default::default()
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

pub(crate) fn store_embedded(
    connection: &Connection,
    asset: &AssetSummary,
    source: &Source,
    editable: &EditableMetadata,
) -> Result<(), super::TagError> {
    let keywords = serde_json::to_string(&editable.keywords)?;
    let hierarchical = serde_json::to_string(&editable.hierarchical_keywords)?;
    connection.execute(
        "INSERT INTO tag_observations(asset_path,source_version,source_size,source_modified,keywords,hierarchical)
         VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT(asset_path) DO UPDATE SET
         source_version=excluded.source_version, source_size=excluded.source_size,
         source_modified=excluded.source_modified, keywords=excluded.keywords, hierarchical=excluded.hierarchical",
        params![asset.path.to_string_lossy(), source.revision, source.size_bytes, source.modified_at_ms, keywords, hierarchical],
    ).map_err(crate::storage::StoreError::from)?;
    Ok(())
}

pub(crate) fn store_sidecar(
    connection: &Connection,
    asset: &AssetSummary,
    version: &str,
) -> rusqlite::Result<()> {
    connection.execute(
        "INSERT INTO tag_observations(asset_path,source_size,source_modified,sidecar_version)
         VALUES (?1,?2,?3,?4) ON CONFLICT(asset_path) DO UPDATE SET sidecar_version=excluded.sidecar_version",
        params![asset.path.to_string_lossy(), asset.size_bytes, asset.modified_at_ms, version],
    )?;
    Ok(())
}

pub(crate) fn browse_observations(
    connection: &Connection,
) -> Result<HashMap<String, KeywordObservation>, super::TagError> {
    let mut statement = connection.prepare(
        "SELECT asset_path,source_size,source_modified,keywords,hierarchical FROM tag_observations
         WHERE keywords != '[]' OR hierarchical != '[]'",
    ).map_err(crate::storage::StoreError::from)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get("asset_path")?,
                row.get("source_size")?,
                row.get("source_modified")?,
                row.get::<_, String>("keywords")?,
                row.get::<_, String>("hierarchical")?,
            ))
        })
        .map_err(crate::storage::StoreError::from)?;
    let mut observations = HashMap::new();
    for row in rows {
        let (path, source_size, source_modified, keywords, hierarchical) =
            row.map_err(crate::storage::StoreError::from)?;
        observations.insert(
            path,
            KeywordObservation {
                source_size,
                source_modified,
                keywords: serde_json::from_str(&keywords)?,
                hierarchical: serde_json::from_str(&hierarchical)?,
                ..Default::default()
            },
        );
    }
    Ok(observations)
}

/// Same per-photo rules as the inspector's embeddedOnlyTagPaths.
pub(crate) fn effective_paths<'a>(
    managed: &[&'a super::types::CustomTag],
    embedded: Option<&'a KeywordObservation>,
) -> Vec<&'a str> {
    let mut paths = managed
        .iter()
        .map(|tag| tag.path.as_str())
        .collect::<Vec<_>>();
    if let Some(embedded) = embedded {
        let leaves = managed
            .iter()
            .map(|tag| tag.name.to_lowercase())
            .collect::<HashSet<_>>();
        let embedded_leaves = embedded
            .hierarchical
            .iter()
            .map(|path| leaf(path).to_lowercase())
            .collect::<HashSet<_>>();
        let mut seen = paths
            .iter()
            .map(|path| path.to_lowercase())
            .collect::<HashSet<_>>();
        paths.extend(
            embedded
                .hierarchical
                .iter()
                .filter_map(|path| seen.insert(path.to_lowercase()).then_some(path.as_str())),
        );
        paths.extend(embedded.keywords.iter().filter_map(|path| {
            let identity = path.to_lowercase();
            (!embedded_leaves.contains(&identity)
                && !leaves.contains(&leaf(path).to_lowercase())
                && seen.insert(identity))
            .then_some(path.as_str())
        }));
    }
    paths
}

fn leaf(path: &str) -> &str {
    path.rsplit('|').next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tags::types::CustomTag;

    #[derive(serde::Deserialize)]
    struct Case {
        assigned: Vec<String>,
        keywords: Vec<String>,
        hierarchical: Vec<String>,
        effective: Vec<String>,
    }

    #[test]
    fn effective_labels_match_shared_inspector_fixtures() {
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../../../../tests/shared/tag-keywords.json"))
                .unwrap();
        for case in cases {
            let managed = case
                .assigned
                .into_iter()
                .enumerate()
                .map(|(index, path)| CustomTag {
                    id: index as i64,
                    parent_id: None,
                    name: leaf(&path).to_owned(),
                    path,
                    sort_order: 0,
                    usage_count: None,
                    last_used_at: None,
                })
                .collect::<Vec<_>>();
            let managed = managed.iter().collect::<Vec<_>>();
            let embedded = KeywordObservation {
                keywords: case.keywords,
                hierarchical: case.hierarchical,
                ..Default::default()
            };
            assert_eq!(effective_paths(&managed, Some(&embedded)), case.effective);
        }
    }
}
