//! User tag vocabulary, independent assignment sources and durable XMP mirrors.
//! Schema and statements live beside these rules. Cross-feature asset changes
//! and person contributions use named application workflows in one transaction.

pub(crate) mod observations;
pub(crate) mod repo;
pub mod scan;
pub(crate) mod schema;
pub mod types;
pub mod xmp_sync;

use crate::browse::types::{AssetQuery, AssetSummary, TagMatchMode, TagPresence};
use crate::storage::{Store, StoreError};
use crate::tags::types::{
    AssetTagAssignment, AssetTagAssignmentsByPath, CustomTag, CustomTagId, TagDeleteImpact,
    TagSyncStatus,
};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum TagError {
    #[error("Videos are read-only. Select photos only for this operation.")]
    VideoReadOnly,
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("tag name must not be empty or contain '|'")]
    InvalidTagName,
    #[error("tag parent does not exist")]
    MissingTagParent,
    #[error("a tag cannot be moved below itself")]
    TagHierarchyCycle,
    #[error("a tag with this name already exists at this level")]
    DuplicateTagName,
    #[error("This photo path was retired by a folder move. Select the photo at its new location.")]
    RetiredMigrationPath,
}

/// The tag vocabulary and the assignments over one store.
///
/// The store is shared with the crates that own the other domains, so the
/// application builds each of them over the same file rather than one wrapping
/// the others.
pub struct Tags {
    store: Arc<Store>,
    summary_vocabulary: Mutex<Option<CachedVocabulary>>,
}

struct CachedVocabulary {
    revision: i64,
    vocabulary: Weak<TagVocabulary>,
    // Only a single assignment transaction starting at this revision can
    // prove that the tree and every other tag's statistics still match.
    usage_change: Option<(i64, CustomTagId)>,
}

/// Picker order and lookup by ID always describe the same snapshot.
#[derive(Clone, Default)]
pub struct TagVocabulary {
    ordered: Vec<CustomTag>,
    positions: HashMap<CustomTagId, usize>,
}

impl From<Vec<CustomTag>> for TagVocabulary {
    fn from(ordered: Vec<CustomTag>) -> Self {
        let positions = ordered.iter().enumerate().map(|(i, t)| (t.id, i)).collect();
        Self { ordered, positions }
    }
}

impl std::ops::Deref for TagVocabulary {
    type Target = [CustomTag];

    fn deref(&self) -> &Self::Target {
        &self.ordered
    }
}

impl TagVocabulary {
    pub fn by_id(&self, id: CustomTagId) -> Option<&CustomTag> {
        self.ordered.get(*self.positions.get(&id)?)
    }
}

/// Native grid summaries share one vocabulary, including global picker statistics.
pub struct TagSummaries {
    pub vocabulary: Arc<TagVocabulary>,
    pub assets: Vec<AssetTagSummary>,
}

pub struct AssetTagSummary {
    pub path: PathBuf,
    pub ids: Vec<CustomTagId>,
    pub embedded_version: Option<(u64, u64)>,
}

impl Tags {
    pub(crate) fn new(store: Arc<Store>) -> Self {
        Self {
            store,
            summary_vocabulary: Mutex::default(),
        }
    }

    pub fn asset_tag_source_kinds(
        &self,
        path: &Path,
        tag_id: CustomTagId,
    ) -> Result<Vec<String>, TagError> {
        Ok(crate::tags::repo::source_kinds(
            &self.store.read(),
            &path.to_string_lossy(),
            tag_id,
        )?)
    }

    /// Match embedded observations to the listing by size and modification time.
    pub fn embedded_tag_versions(
        &self,
        paths: &[PathBuf],
    ) -> Result<HashMap<PathBuf, (u64, u64)>, TagError> {
        Ok(repo::embedded_tag_versions(
            &self.store.read(),
            &serde_json::to_string(paths)?,
        )?)
    }

    // Use the same snapshot as the per-photo rows. Indexing and embedded
    // observations change the browse view without changing picker statistics.
    fn vocabulary_for_snapshot(
        &self,
        snapshot: &rusqlite::Transaction<'_>,
    ) -> Result<Arc<TagVocabulary>, StoreError> {
        let revision = repo::vocabulary_revision(snapshot)?;
        let refresh = {
            let cache = self.summary_vocabulary.lock();
            if let Some(cached) = cache.as_ref()
                && let Some(vocabulary) = cached.vocabulary.upgrade()
            {
                if cached.revision == revision {
                    return Ok(vocabulary);
                }
                cached
                    .usage_change
                    .filter(|&(after, _)| after == revision)
                    .map(|(_, id)| (vocabulary, id))
            } else {
                None
            }
        };
        let vocabulary = if let Some((mut vocabulary, id)) = refresh
            && let Some(&index) = vocabulary.positions.get(&id)
        {
            let (count, last_used) = repo::tag_usage(snapshot, id)?;
            let tag = &mut Arc::make_mut(&mut vocabulary).ordered[index];
            tag.usage_count = Some(count);
            tag.last_used_at = last_used;
            vocabulary
        } else {
            Arc::new(TagVocabulary::from(repo::list_tags(snapshot)?))
        };
        *self.summary_vocabulary.lock() = Some(CachedVocabulary {
            revision,
            vocabulary: Arc::downgrade(&vocabulary),
            usage_change: None,
        });
        Ok(vocabulary)
    }

    /// Read a visible batch from one snapshot. Return even untagged paths so
    /// an earlier assignment or embedded observation can be cleared.
    pub fn summaries(&self, paths: Vec<PathBuf>) -> Result<TagSummaries, TagError> {
        let paths_json = serde_json::to_string(&paths)?;
        let keys = selection_paths(&paths);
        let (assignments, embedded, vocabulary) = {
            let mut reader = self.store.read();
            let snapshot = reader.transaction().map_err(StoreError::from)?;
            (
                repo::assigned_tag_ids(&snapshot, &keys)?,
                repo::embedded_tag_versions(&snapshot, &paths_json)?,
                self.vocabulary_for_snapshot(&snapshot)?,
            )
        };
        // Keep picker order without scanning the vocabulary for every photo.
        let mut by_path = HashMap::<String, Vec<usize>>::new();
        if !assignments.is_empty() {
            for (path, id) in assignments {
                if let Some(&index) = vocabulary.positions.get(&id) {
                    by_path.entry(path).or_default().push(index);
                }
            }
            for ids in by_path.values_mut() {
                ids.sort_unstable();
                ids.dedup();
            }
        }
        let assets = paths
            .into_iter()
            .zip(keys)
            .map(|(path, key)| AssetTagSummary {
                ids: by_path
                    .get(&key)
                    .into_iter()
                    .flatten()
                    .map(|&i| vocabulary[i].id)
                    .collect(),
                embedded_version: embedded.get(&path).copied(),
                path,
            })
            .collect();
        Ok(TagSummaries { vocabulary, assets })
    }

    /// Match selected subtrees or filter by the presence of any known tag.
    /// Only the supplied directory snapshot participates; no index or metadata
    /// is needed.
    pub fn filter_assets_by_tags(
        &self,
        assets: &[AssetSummary],
        query: &AssetQuery,
    ) -> Result<Vec<AssetSummary>, TagError> {
        if query.tag_presence == TagPresence::Untagged && !query.tag_ids.is_empty() {
            return Ok(Vec::new());
        }
        if !query.filters_tags() {
            return Ok(assets.to_vec());
        }
        let paths =
            serde_json::to_string(&assets.iter().map(|asset| &asset.path).collect::<Vec<_>>())?;
        // Matching a specific tag already implies that the asset is tagged.
        if query.tag_ids.is_empty() {
            let want_tagged = query.tag_presence == TagPresence::Tagged;
            let (tagged, embedded) = {
                let mut connection = self.store.read();
                let tx = connection.transaction().map_err(StoreError::from)?;
                (
                    repo::tagged_paths(&tx, &paths)?,
                    repo::embedded_tag_versions(&tx, &paths)?,
                )
            };
            return Ok(assets
                .iter()
                .filter(|asset| {
                    let has_tag = tagged.contains(asset.path.to_string_lossy().as_ref())
                        || embedded.get(&asset.path)
                            == Some(&(asset.size_bytes, asset.modified_at_ms));
                    has_tag == want_tagged
                })
                .cloned()
                .collect());
        }
        let selected = serde_json::to_string(&query.tag_ids)?;
        let matches = crate::tags::repo::assets_matching_tags(
            &self.store.read(),
            &selected,
            &paths,
            query.tag_match == TagMatchMode::Any,
        )?;
        Ok(assets
            .iter()
            .filter(|asset| matches.contains(asset.path.to_string_lossy().as_ref()))
            .cloned()
            .collect())
    }

    pub fn custom_tags(&self) -> Result<Vec<CustomTag>, TagError> {
        Ok(crate::tags::repo::list_tags(&self.store.read())?)
    }

    pub fn create_custom_tag(
        &self,
        parent_id: Option<CustomTagId>,
        name: &str,
    ) -> Result<CustomTag, TagError> {
        let (name, name_key) = normalize_name(name)?;
        let mut connection = self.store.write();
        let transaction = connection.transaction().map_err(StoreError::from)?;
        if let Some(parent_id) = parent_id
            && !crate::tags::repo::tag_exists(&transaction, parent_id)?
        {
            return Err(TagError::MissingTagParent);
        }
        let sort_order = crate::tags::repo::next_sort_order(&transaction, parent_id)?;
        let id =
            crate::tags::repo::insert_tag(&transaction, parent_id, &name, &name_key, sort_order)
                .map_err(map_constraint)?;
        transaction.commit().map_err(StoreError::from)?;
        drop(connection);
        self.custom_tags()?
            .into_iter()
            .find(|tag| tag.id == id)
            .ok_or(TagError::MissingTagParent)
    }

    pub fn update_custom_tag(
        &self,
        id: CustomTagId,
        parent_id: Option<CustomTagId>,
        name: &str,
    ) -> Result<CustomTag, TagError> {
        let (name, name_key) = normalize_name(name)?;
        let mut connection = self.store.write();
        let transaction = connection.transaction().map_err(StoreError::from)?;
        let (current_parent_id, current_sort_order) =
            crate::tags::repo::tag_position(&transaction, id)?.ok_or(TagError::MissingTagParent)?;
        if let Some(parent_id) = parent_id {
            if !crate::tags::repo::tag_exists(&transaction, parent_id)? {
                return Err(TagError::MissingTagParent);
            }
            if crate::tags::repo::subtree_contains(&transaction, id, parent_id)? {
                return Err(TagError::TagHierarchyCycle);
            }
        }
        let affected = crate::tags::repo::descendant_asset_paths(&transaction, id)?;
        let sort_order = if current_parent_id == parent_id {
            current_sort_order
        } else {
            crate::tags::repo::next_sort_order_excluding(&transaction, parent_id, id)?
        };
        crate::tags::repo::update_tag(&transaction, id, parent_id, &name, &name_key, sort_order)
            .map_err(map_constraint)?;
        crate::tags::repo::enqueue_sync(&transaction, &affected)?;
        transaction.commit().map_err(StoreError::from)?;
        drop(connection);
        self.custom_tags()?
            .into_iter()
            .find(|tag| tag.id == id)
            .ok_or(TagError::MissingTagParent)
    }

    pub fn custom_tag_delete_impact(&self, id: CustomTagId) -> Result<TagDeleteImpact, TagError> {
        let (tag_count, asset_count) = crate::tags::repo::delete_impact(&self.store.read(), id)?;
        Ok(TagDeleteImpact {
            tag_count,
            asset_count,
        })
    }

    pub fn delete_custom_tag(&self, id: CustomTagId) -> Result<TagDeleteImpact, TagError> {
        let impact = self.custom_tag_delete_impact(id)?;
        let mut connection = self.store.write();
        let transaction = connection.transaction().map_err(StoreError::from)?;
        let affected = crate::tags::repo::descendant_asset_paths(&transaction, id)?;
        crate::tags::repo::delete_tag(&transaction, id)?;
        crate::tags::repo::enqueue_sync(&transaction, &affected)?;
        transaction.commit().map_err(StoreError::from)?;
        Ok(impact)
    }

    pub fn asset_tag_assignments(
        &self,
        paths: &[PathBuf],
    ) -> Result<Vec<AssetTagAssignment>, TagError> {
        let tags = self.custom_tags()?;
        let path_strings = selection_paths(paths);
        let mut assigned = HashMap::<CustomTagId, usize>::new();
        for (_, tag_id) in crate::tags::repo::assigned_tag_ids(&self.store.read(), &path_strings)? {
            *assigned.entry(tag_id).or_default() += 1;
        }
        Ok(tags
            .into_iter()
            .map(|tag| AssetTagAssignment {
                assigned_count: assigned.get(&tag.id).copied().unwrap_or_default(),
                asset_count: paths.len(),
                tag,
            })
            .collect())
    }

    /// Read the tag tree once and batch visible paths without changing the
    /// aggregate assignment contract used by the tag editor.
    pub fn asset_tag_assignments_by_path(
        &self,
        paths: &[PathBuf],
    ) -> Result<Vec<AssetTagAssignmentsByPath>, TagError> {
        let tags = self.custom_tags()?;
        let mut assigned = HashMap::<String, std::collections::HashSet<CustomTagId>>::new();
        for (path, tag_id) in
            crate::tags::repo::assigned_tag_ids(&self.store.read(), &selection_paths(paths))?
        {
            assigned.entry(path).or_default().insert(tag_id);
        }
        Ok(paths
            .iter()
            .map(|path| {
                let ids = assigned.get(path.to_string_lossy().as_ref());
                AssetTagAssignmentsByPath {
                    path: path.clone(),
                    assignments: tags
                        .iter()
                        .filter(|tag| ids.is_some_and(|ids| ids.contains(&tag.id)))
                        .cloned()
                        .map(|tag| AssetTagAssignment {
                            tag,
                            assigned_count: 1,
                            asset_count: 1,
                        })
                        .collect(),
                }
            })
            .collect())
    }

    pub fn set_asset_tag(
        &self,
        paths: &[PathBuf],
        tag_id: CustomTagId,
        assigned: bool,
    ) -> Result<(), TagError> {
        if paths
            .iter()
            .any(|p| oxy_media::video::is_video_candidate(p))
        {
            return Err(TagError::VideoReadOnly);
        }
        let mut connection = self.store.write();
        let transaction = connection.transaction().map_err(StoreError::from)?;
        if !crate::tags::repo::tag_exists(&transaction, tag_id)? {
            return Err(TagError::MissingTagParent);
        }
        if crate::files::repo::retired_migration_path(&transaction, paths)? {
            return Err(TagError::RetiredMigrationPath);
        }
        // This transaction can only change effective assignments for tag_id.
        // Skip both marker reads when no summary consumer retains the tree.
        let tracking = self
            .summary_vocabulary
            .lock()
            .as_ref()
            .is_some_and(|cached| cached.vocabulary.strong_count() != 0);
        let revision = || repo::vocabulary_revision(&transaction);
        let before = tracking.then(revision).transpose()?;
        let path_strings = selection_paths(paths);
        for path in &path_strings {
            if assigned {
                crate::tags::repo::insert_source(&transaction, path, tag_id, "manual", "")?;
            } else {
                // Explicit removal also withdraws imported keywords. Person
                // contributions remain owned by the person review workflow.
                crate::tags::repo::delete_sources_of_kinds(
                    &transaction,
                    path,
                    tag_id,
                    &["manual", "sidecar"],
                )?;
            }
            crate::tags::repo::reconcile_effective(&transaction, path, tag_id)?;
        }
        crate::tags::repo::enqueue_sync(&transaction, &path_strings)?;
        let after = tracking.then(revision).transpose()?;
        transaction.commit().map_err(StoreError::from)?;
        if let (Some(before), Some(after)) = (before, after)
            && before != after
            && let Some(cached) = self.summary_vocabulary.lock().as_mut()
            && cached.revision == before
        {
            cached.usage_change = Some((after, tag_id));
        }
        Ok(())
    }

    pub fn pending_tag_sync_paths(&self) -> Result<Vec<PathBuf>, TagError> {
        Ok(crate::tags::repo::pending_sync_paths(&self.store.read())?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    pub fn tag_xmp_payload(&self, path: &Path) -> Result<TagXmpPayload, TagError> {
        let mut reader = self.store.read();
        let snapshot = reader.transaction().map_err(StoreError::from)?;
        Self::read_payload(&snapshot, path)
    }

    fn pending_payload(&self, path: &Path) -> Result<Option<TagXmpPayload>, TagError> {
        let mut reader = self.store.read();
        let snapshot = reader.transaction().map_err(StoreError::from)?;
        // A second host may have finished this entry while we waited for the XMP.
        if !repo::has_pending_sync(&snapshot, &path.to_string_lossy())? {
            return Ok(None);
        }
        Self::read_payload(&snapshot, path).map(Some)
    }

    fn read_payload(
        connection: &crate::storage::Transaction<'_>,
        path: &Path,
    ) -> Result<TagXmpPayload, TagError> {
        let asset_path = path.to_string_lossy();
        let tags = crate::tags::repo::assigned_tag_paths(connection, &asset_path)?;
        let subjects = tags
            .iter()
            .filter_map(|value| value.rsplit('|').next().map(str::to_owned))
            .collect::<Vec<_>>();
        let (previous_subjects, previous_hierarchical) =
            crate::tags::repo::xmp_state(connection, &asset_path)?.map_or_else(
                || Ok((Vec::new(), Vec::new())),
                |(subjects, hierarchical)| {
                    Ok::<_, serde_json::Error>((
                        serde_json::from_str(&subjects)?,
                        serde_json::from_str(&hierarchical)?,
                    ))
                },
            )?;
        Ok(TagXmpPayload {
            subjects,
            hierarchical: tags,
            previous_subjects,
            previous_hierarchical,
        })
    }

    pub fn complete_tag_xmp_sync(
        &self,
        path: &Path,
        subjects: &[String],
        hierarchical: &[String],
    ) -> Result<(), TagError> {
        let mut writer = self.store.write();
        let connection = writer.transaction().map_err(StoreError::from)?;
        let asset_path = path.to_string_lossy();
        crate::tags::repo::put_xmp_state(
            &connection,
            &asset_path,
            &serde_json::to_string(subjects)?,
            &serde_json::to_string(hierarchical)?,
        )?;
        let current_hierarchical = crate::tags::repo::assigned_tag_paths(&connection, &asset_path)?;
        let current_subjects = current_hierarchical
            .iter()
            .filter_map(|value| value.rsplit('|').next().map(str::to_owned))
            .collect::<Vec<_>>();
        if subjects == current_subjects && hierarchical == current_hierarchical {
            crate::tags::repo::delete_sync_entry(&connection, &asset_path)?;
        }
        connection.commit().map_err(StoreError::from)?;
        Ok(())
    }

    pub fn fail_tag_xmp_sync(&self, path: &Path, error: &str) -> Result<(), TagError> {
        crate::tags::repo::record_sync_failure(
            &self.store.write(),
            &path.to_string_lossy(),
            error,
        )?;
        Ok(())
    }

    pub fn tag_sync_status(&self) -> Result<TagSyncStatus, TagError> {
        let (pending_count, failed_count, last_error) =
            crate::tags::repo::sync_status(&self.store.read())?;
        Ok(TagSyncStatus {
            pending_count,
            failed_count,
            last_error,
        })
    }

    /// Applies the keywords a sidecar already carries.
    ///
    /// The sidecar is the other machine's copy of the user's words, so it may
    /// introduce tags the vocabulary does not have yet. A pending mirror write
    /// for this asset wins: the database is the newer statement, and importing
    /// over it would undo an edit the user just made.
    /// Returns whether the asset's sidecar assignment sources changed.
    pub fn import_sidecar_tags(
        &self,
        path: &Path,
        subjects: &[String],
        hierarchical: &[String],
    ) -> Result<bool, TagError> {
        let mut connection = self.store.write();
        let transaction = connection.transaction().map_err(StoreError::from)?;
        if crate::files::repo::retired_migration_path(&transaction, &[path.to_owned()])? {
            return Ok(false);
        }
        let result = reconcile_sidecar(&transaction, path, subjects, hierarchical, true)?;
        transaction.commit().map_err(StoreError::from)?;
        Ok(result.is_some_and(|result| result.changed))
    }
}

pub(crate) struct SidecarReconciliation {
    pub changed: bool,
    pub mirror_pending: bool,
}

/// None means a pending human edit has priority and the observation should be retried.
pub(crate) fn reconcile_sidecar(
    transaction: &crate::storage::Transaction<'_>,
    path: &Path,
    subjects: &[String],
    hierarchical: &[String],
    present: bool,
) -> Result<Option<SidecarReconciliation>, TagError> {
    use crate::tags::repo;
    use std::collections::HashSet;

    let asset_path = path.to_string_lossy();
    if repo::has_pending_sync(transaction, &asset_path)? {
        return Ok(None);
    }

    let previous = repo::source_tag_ids_for_kind(transaction, &asset_path, "sidecar")?
        .into_iter()
        .collect::<HashSet<_>>();
    if !present && previous.is_empty() {
        return Ok(Some(SidecarReconciliation {
            changed: false,
            mirror_pending: false,
        }));
    }

    let resolve = |parent, value: &str| -> Result<_, TagError> {
        let (name, key) = normalize_name(value)?;
        if let Some(id) = repo::tag_id_at(transaction, parent, &key)? {
            return Ok(id);
        }
        let order = repo::next_sort_order(transaction, parent)?;
        Ok(repo::insert_tag(transaction, parent, &name, &key, order)?)
    };
    let mut desired = HashSet::new();
    for value in hierarchical {
        let mut parent = None;
        for segment in value.split('|') {
            parent = Some(resolve(parent, segment)?);
        }
        desired.extend(parent);
    }
    let hierarchical_leaves = hierarchical
        .iter()
        .filter_map(|path| path.rsplit('|').next())
        .map(str::to_lowercase)
        .collect::<HashSet<_>>();
    for subject in subjects {
        if !hierarchical_leaves.contains(&subject.to_lowercase()) {
            desired.insert(resolve(None, subject)?);
        }
    }

    for &id in previous.difference(&desired) {
        repo::delete_source_of_kind(transaction, &asset_path, id, "sidecar")?;
        repo::reconcile_effective(transaction, &asset_path, id)?;
    }
    for &id in desired.difference(&previous) {
        repo::insert_source(transaction, &asset_path, id, "sidecar", "")?;
        repo::reconcile_effective(transaction, &asset_path, id)?;
    }
    let mirror_pending = repo::effective_tag_ids(transaction, &asset_path)? != desired;
    if mirror_pending {
        repo::enqueue_sync(transaction, &[asset_path.to_string()])?;
    }
    repo::put_xmp_state(
        transaction,
        &asset_path,
        &serde_json::to_string(subjects)?,
        &serde_json::to_string(hierarchical)?,
    )?;
    Ok(Some(SidecarReconciliation {
        changed: previous != desired,
        mirror_pending,
    }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagXmpPayload {
    pub subjects: Vec<String>,
    pub hierarchical: Vec<String>,
    pub previous_subjects: Vec<String>,
    pub previous_hierarchical: Vec<String>,
}

fn normalize_name(name: &str) -> Result<(String, String), TagError> {
    let name = name.trim();
    if name.is_empty() || name.contains('|') || name.chars().any(char::is_control) {
        return Err(TagError::InvalidTagName);
    }
    Ok((name.to_owned(), name.to_lowercase()))
}

/// Turns a rejected sibling-name constraint into the domain error it means.
///
/// The unique index on `(parent, name_key)` is the only constraint a tag write
/// can legitimately hit; anything else is a real storage failure. Asking the
/// error rather than matching the engine keeps SQLite details in the repository.
fn map_constraint(error: StoreError) -> TagError {
    if error.is_constraint_violation() {
        return TagError::DuplicateTagName;
    }
    TagError::Store(error)
}

/// The paths of a selection, in the form the assignment tables store.
fn selection_paths(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    fn relocate_state(tags: &Tags, source: &Path, destination: &Path) -> Result<(), StoreError> {
        let mut connection = tags.store.write();
        let transaction = connection.transaction()?;
        crate::app::workflows::asset_move::relocate_asset(
            &transaction,
            &source.to_string_lossy(),
            &destination.to_string_lossy(),
            source.parent() == destination.parent(),
        )?;
        transaction.commit()?;
        Ok(())
    }

    use super::*;
    use oxy_media::types::{AssetKind, PickLabel};

    #[test]
    fn vocabulary_usage_counts_images_and_preserves_assignment_times() {
        let (tags, store) = in_memory_with_store();
        let used = tags.create_custom_tag(None, "Used").unwrap();
        let unused = tags.create_custom_tag(None, "Unused").unwrap();
        let paths = [PathBuf::from("/a.jpg"), PathBuf::from("/b.jpg")];
        tags.set_asset_tag(&paths, used.id, true).unwrap();
        store.write().execute(
            "UPDATE asset_tags SET assigned_at = CASE asset_path WHEN '/a.jpg' THEN 100 ELSE 200 END",
            [],
        ).unwrap();
        tags.set_asset_tag(&paths, used.id, true).unwrap();
        let vocabulary = tags.custom_tags().unwrap();
        let stats = vocabulary.iter().find(|tag| tag.id == used.id).unwrap();
        assert_eq!(stats.usage_count, Some(2));
        assert_eq!(stats.last_used_at, Some(200));
        let stats = vocabulary.iter().find(|tag| tag.id == unused.id).unwrap();
        assert_eq!(stats.usage_count, Some(0));
        assert_eq!(stats.last_used_at, None);
        tags.set_asset_tag(&paths[1..], used.id, false).unwrap();
        let vocabulary = tags.custom_tags().unwrap();
        let stats = vocabulary.iter().find(|tag| tag.id == used.id).unwrap();
        assert_eq!(stats.usage_count, Some(1));
        assert_eq!(stats.last_used_at, Some(100));
    }

    /// A vocabulary over a store nobody else keeps. The cases that drive a
    /// person identity, or that simulate a file written by an earlier build,
    /// reach for [`in_memory_with_store`] instead.
    fn tags() -> Tags {
        Tags::new(Arc::new(Store::in_memory().unwrap()))
    }

    /// The store as well as the vocabulary, so a case can set up a row that no
    /// public API creates.
    fn in_memory_with_store() -> (Tags, Arc<Store>) {
        let store = Arc::new(Store::in_memory().unwrap());
        (Tags::new(Arc::clone(&store)), store)
    }

    #[test]
    fn filters_snapshot_by_subtrees_and_groups_before_paging() {
        use crate::browse::types::{AssetQuery, AssetSummary, TagMatchMode};
        let tags = tags();
        let parent = tags.create_custom_tag(None, "People").unwrap();
        let child = tags.create_custom_tag(Some(parent.id), "Family").unwrap();
        let other = tags.create_custom_tag(None, "Trips").unwrap();
        let same_name = tags.create_custom_tag(Some(other.id), "Family").unwrap();
        let paths = [
            PathBuf::from("/photos/a.jpg"),
            PathBuf::from("/photos/b.jpg"),
            PathBuf::from("/elsewhere/c.jpg"),
        ];
        tags.set_asset_tag(&paths[..1], child.id, true).unwrap();
        tags.set_asset_tag(&paths, other.id, true).unwrap();
        tags.set_asset_tag(&paths[1..2], same_name.id, true)
            .unwrap();
        let assets = paths[..2]
            .iter()
            .enumerate()
            .map(|(index, path)| AssetSummary {
                id: index.to_string(),
                path: path.clone(),
                name: format!("{index}.jpg"),
                extension: "jpg".into(),
                kind: AssetKind::Jpeg,
                size_bytes: 1,
                modified_at_ms: 0,
                has_sidecar: false,
                rating: Some(4),
                color_label: Some("Red".into()),
                pick_label: Some(PickLabel::Accepted),
            })
            .collect::<Vec<_>>();
        let mut query = AssetQuery {
            tag_ids: vec![parent.id],
            ..Default::default()
        };
        assert!(!query.needs_metadata_enrichment());
        assert_eq!(
            tags.filter_assets_by_tags(&assets, &query).unwrap().len(),
            1
        );
        query.tag_ids.push(other.id);
        assert_eq!(
            tags.filter_assets_by_tags(&assets, &query).unwrap().len(),
            1
        );
        query.tag_match = TagMatchMode::Any;
        query.minimum_rating = Some(4);
        query.color_labels = vec!["Red".into()];
        query.pick_labels = vec!["accepted".into()];
        query.page_size = Some(1);
        let matched = tags.filter_assets_by_tags(&assets, &query).unwrap();
        let page = crate::files::page_assets(&matched, &query, 0);
        assert_eq!(page.total, 2);
        assert_eq!(page.items.len(), 1);
        assert_eq!(
            crate::files::page_assets(&matched, &query, 1).items.len(),
            1
        );
        query.tag_ids = vec![child.id];
        tags.update_custom_tag(child.id, Some(other.id), "Renamed")
            .unwrap();
        assert_eq!(
            tags.filter_assets_by_tags(&assets, &query).unwrap().len(),
            1
        );
        query.tag_ids = vec![parent.id];
        assert!(
            tags.filter_assets_by_tags(&assets, &query)
                .unwrap()
                .is_empty()
        );
        query.tag_ids = vec![child.id];
        tags.delete_custom_tag(child.id).unwrap();
        assert!(
            tags.filter_assets_by_tags(&assets, &query)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn manages_hierarchy_assignments_and_subtree_deletion() {
        let tags = tags();
        let people = tags.create_custom_tag(None, "People").unwrap();
        let family = tags.create_custom_tag(Some(people.id), "Family").unwrap();
        assert_eq!(people.name, "People");
        assert_eq!(family.name, "Family");
        assert_eq!(family.path, "People|Family");
        assert!(matches!(
            tags.create_custom_tag(None, "people"),
            Err(TagError::DuplicateTagName)
        ));
        assert!(matches!(
            tags.create_custom_tag(Some(people.id), "family"),
            Err(TagError::DuplicateTagName)
        ));
        let asset = PathBuf::from("/photos/a.jpg");
        tags.set_asset_tag(std::slice::from_ref(&asset), family.id, true)
            .unwrap();
        let assignment = tags
            .asset_tag_assignments(std::slice::from_ref(&asset))
            .unwrap();
        assert_eq!(
            assignment
                .iter()
                .find(|item| item.tag.id == family.id)
                .unwrap()
                .assigned_count,
            1
        );
        let impact = tags.delete_custom_tag(people.id).unwrap();
        assert_eq!(
            impact,
            TagDeleteImpact {
                tag_count: 2,
                asset_count: 1
            }
        );
        assert!(tags.custom_tags().unwrap().is_empty());
    }

    #[test]
    fn rejects_hierarchy_cycles_and_moves_asset_state() {
        let tags = tags();
        let root = tags.create_custom_tag(None, "Root").unwrap();
        let child = tags.create_custom_tag(Some(root.id), "Child").unwrap();
        assert!(matches!(
            tags.update_custom_tag(root.id, Some(child.id), "Root"),
            Err(TagError::TagHierarchyCycle)
        ));
        let source = PathBuf::from("/photos/a.jpg");
        let destination = PathBuf::from("/photos/b.jpg");
        tags.set_asset_tag(std::slice::from_ref(&source), child.id, true)
            .unwrap();
        relocate_state(&tags, &source, &destination).unwrap();
        let assignment = tags.asset_tag_assignments(&[source, destination]).unwrap();
        assert_eq!(
            assignment
                .iter()
                .find(|item| item.tag.id == child.id)
                .unwrap()
                .assigned_count,
            1
        );
    }

    #[test]
    fn stale_sync_completion_preserves_a_newer_delete_request() {
        let tags = tags();
        let tag = tags.create_custom_tag(None, "Temporary").unwrap();
        let asset = PathBuf::from("/photos/a.jpg");
        tags.set_asset_tag(std::slice::from_ref(&asset), tag.id, true)
            .unwrap();
        let stale = tags.tag_xmp_payload(&asset).unwrap();

        tags.delete_custom_tag(tag.id).unwrap();
        tags.complete_tag_xmp_sync(&asset, &stale.subjects, &stale.hierarchical)
            .unwrap();

        let pending = tags.pending_tag_sync_paths().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0], asset);
        let delete = tags.tag_xmp_payload(&asset).unwrap();
        assert!(delete.subjects.is_empty());
        assert!(delete.hierarchical.is_empty());
        assert_eq!(delete.previous_subjects, ["Temporary"]);
        assert_eq!(delete.previous_hierarchical, ["Temporary"]);

        tags.complete_tag_xmp_sync(&asset, &delete.subjects, &delete.hierarchical)
            .unwrap();
        assert!(tags.pending_tag_sync_paths().unwrap().is_empty());
    }

    #[test]
    fn imports_sidecar_tags_without_duplicating_hierarchical_leaves() {
        let tags = tags();
        let asset = PathBuf::from("/photos/a.jpg");
        tags.import_sidecar_tags(
            &asset,
            &["Family".into(), "Standalone".into()],
            &["People|Family".into()],
        )
        .unwrap();

        let mut assigned = tags
            .asset_tag_assignments(std::slice::from_ref(&asset))
            .unwrap()
            .into_iter()
            .filter(|assignment| assignment.assigned_count > 0)
            .map(|assignment| assignment.tag.path)
            .collect::<Vec<_>>();
        assigned.sort();
        assert_eq!(assigned, ["People|Family", "Standalone"]);
        let state = tags.tag_xmp_payload(&asset).unwrap();
        assert_eq!(state.previous_subjects, ["Family", "Standalone"]);
        assert_eq!(state.previous_hierarchical, ["People|Family"]);

        tags.import_sidecar_tags(&asset, &[], &[]).unwrap();
        assert!(
            tags.asset_tag_assignments(std::slice::from_ref(&asset))
                .unwrap()
                .into_iter()
                .all(|assignment| assignment.assigned_count == 0)
        );
    }

    #[test]
    fn sidecar_import_does_not_override_a_pending_database_write() {
        let tags = tags();
        let asset = PathBuf::from("/photos/a.jpg");
        let tag = tags.create_custom_tag(None, "Keep").unwrap();
        tags.set_asset_tag(std::slice::from_ref(&asset), tag.id, true)
            .unwrap();

        tags.import_sidecar_tags(&asset, &[], &[]).unwrap();

        let assignment = tags
            .asset_tag_assignments(&[asset])
            .unwrap()
            .into_iter()
            .find(|assignment| assignment.tag.id == tag.id)
            .unwrap();
        assert_eq!(assignment.assigned_count, 1);
    }

    #[test]
    fn summary_vocabulary_tracks_commits_without_retaining_a_closed_view() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("tags.sqlite");
        let store = Arc::new(Store::open(&db).unwrap());
        let tags = Tags::new(Arc::clone(&store));
        let first = tags.create_custom_tag(None, "First").unwrap();
        let second = tags.create_custom_tag(None, "Second").unwrap();
        let a = PathBuf::from("a.jpg");
        let b = PathBuf::from("b.jpg");
        tags.set_asset_tag(std::slice::from_ref(&a), first.id, true)
            .unwrap();
        let one = tags.summaries(vec![a.clone()]).unwrap();
        let two = tags.summaries(vec![b.clone(), a.clone()]).unwrap();
        assert!(Arc::ptr_eq(&one.vocabulary, &two.vocabulary));
        assert!(two.assets[0].ids.is_empty());
        assert_eq!(two.assets[1].ids, [first.id]);

        // A separate writer can change usage and order without changing
        // the browse revision. Neither change may be missed by the picker.
        let other = rusqlite::Connection::open(&db).unwrap();
        {
            let mut reader = store.read();
            let snapshot = reader.transaction().unwrap();
            let assignments = repo::assigned_tag_ids(&snapshot, &["a.jpg".into()]).unwrap();
            assert_eq!(assignments.len(), 1);
            other
                .execute("UPDATE asset_tags SET assigned_at=5", [])
                .unwrap();
            let pinned = tags.vocabulary_for_snapshot(&snapshot).unwrap();
            assert!(Arc::ptr_eq(&one.vocabulary, &pinned));
        }
        let timed = tags.summaries(Vec::new()).unwrap();
        assert_eq!(
            timed.vocabulary.by_id(first.id).unwrap().last_used_at,
            Some(5)
        );
        other
            .execute(
                "UPDATE custom_tags SET sort_order=-1 WHERE id=?1",
                [second.id],
            )
            .unwrap();
        let sorted = tags.summaries(vec![a.clone()]).unwrap();
        assert_eq!(sorted.vocabulary[0].id, second.id);
        assert_eq!(sorted.assets[0].ids, [first.id]);
        tags.set_asset_tag(&[a.clone(), b], second.id, true)
            .unwrap();
        let updated = tags.summaries(vec![a]).unwrap();
        assert_eq!(updated.assets[0].ids, [second.id, first.id]);
        assert_eq!(updated.vocabulary[0].usage_count, Some(2));
        assert_eq!(one.vocabulary[0].id, first.id);
        assert_eq!(one.vocabulary[1].usage_count, Some(0));
        let weak = Arc::downgrade(&updated.vocabulary);
        drop(updated);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn summary_vocabulary_survives_scans_but_observations_stay_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("tags.sqlite");
        let store = Arc::new(Store::open(&db).unwrap());
        let tags = Tags::new(Arc::clone(&store));
        let tag = tags.create_custom_tag(None, "First").unwrap();
        let photo = PathBuf::from("a.jpg");
        let one = tags.summaries(vec![photo.clone()]).unwrap();
        let other = rusqlite::Connection::open(&db).unwrap();
        other
            .execute_batch(
                "INSERT INTO tag_observations(asset_path,source_size,source_modified,keywords)
                 VALUES('a.jpg',42,1,'[\"camera\"]');
                 BEGIN;
                 INSERT INTO asset_tags(asset_path,tag_id) SELECT 'a.jpg',id FROM custom_tags;
                 ROLLBACK;",
            )
            .unwrap();
        let two = tags.summaries(vec![photo.clone()]).unwrap();
        assert!(Arc::ptr_eq(&one.vocabulary, &two.vocabulary));
        assert_eq!(one.assets[0].embedded_version, None);
        assert_eq!(two.assets[0].embedded_version, Some((42, 1)));
        assert!(two.assets[0].ids.is_empty());

        tags.set_asset_tag(std::slice::from_ref(&photo), tag.id, true)
            .unwrap();
        let assigned = tags.summaries(vec![photo.clone()]).unwrap();
        assert_eq!(assigned.vocabulary[0].usage_count, Some(1));
        assert_eq!(assigned.assets[0].ids, [tag.id]);
        store.clear_rebuildable_cache().unwrap();
        let cleared = tags.summaries(vec![photo.clone()]).unwrap();
        assert!(Arc::ptr_eq(&assigned.vocabulary, &cleared.vocabulary));
        assert_eq!(cleared.assets[0].embedded_version, None);
        assert_eq!(cleared.assets[0].ids, [tag.id]);

        tags.set_asset_tag(std::slice::from_ref(&photo), tag.id, false)
            .unwrap();
        let unassigned = tags.summaries(vec![photo.clone()]).unwrap();
        assert_eq!(unassigned.vocabulary[0].usage_count, Some(0));
        assert_eq!(unassigned.vocabulary[0].last_used_at, None);
        assert!(unassigned.assets[0].ids.is_empty());
        other.execute("DELETE FROM custom_tags", []).unwrap();
        assert!(tags.summaries(vec![photo]).unwrap().vocabulary.is_empty());
    }

    #[test]
    fn summary_vocabulary_rechecks_assignment_edits_across_wal_commits() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("tags.sqlite");
        let tags = Tags::new(Arc::new(Store::open(&db).unwrap()));
        let mut other = rusqlite::Connection::open(&db).unwrap();
        let first = tags.create_custom_tag(None, "First").unwrap().id;
        let second = tags.create_custom_tag(None, "Second").unwrap().id;
        let paths = [PathBuf::from("a.jpg"), PathBuf::from("b.jpg")];
        let read = || {
            let rows = tags.summaries(paths.to_vec()).unwrap();
            let expected = tags.custom_tags().unwrap();
            assert_eq!(&rows.vocabulary[..], expected);
            for tag in &expected {
                assert_eq!(rows.vocabulary.by_id(tag.id), Some(tag));
            }
            rows
        };
        tags.set_asset_tag(&paths[..1], first, true).unwrap();
        other
            .execute("UPDATE asset_tags SET assigned_at=5", [])
            .unwrap();
        let one = read();
        {
            let snapshot = other.transaction().unwrap();
            let pinned = tags.vocabulary_for_snapshot(&snapshot).unwrap();
            tags.set_asset_tag(&paths[1..], first, true).unwrap();
            let still_pinned = tags.vocabulary_for_snapshot(&snapshot).unwrap();
            assert_eq!(&still_pinned[..], &pinned[..]);
        }
        let added = read();
        assert_eq!(added.vocabulary[0].usage_count, Some(2));
        assert_eq!(one.vocabulary[0].usage_count, Some(1));
        assert_eq!(one.vocabulary[0].last_used_at, Some(5));
        tags.set_asset_tag(&paths, first, true).unwrap();
        assert!(matches!(
            tags.set_asset_tag(&paths, -1, true),
            Err(TagError::MissingTagParent)
        ));
        let unchanged = read();
        assert!(Arc::ptr_eq(&added.vocabulary, &unchanged.vocabulary));
        tags.set_asset_tag(&paths[1..], first, false).unwrap();
        let removed = read();
        assert_eq!(removed.vocabulary[0].last_used_at, Some(5));

        // Two different assignments can commit between consecutive draws.
        tags.set_asset_tag(&paths[..1], first, false).unwrap();
        tags.set_asset_tag(&paths[1..], second, true).unwrap();
        let both = read();
        assert_eq!(both.vocabulary[0].last_used_at, None);
        assert!(both.assets[0].ids.is_empty());
        assert_eq!(both.assets[1].ids, [second]);

        // A second writer can change a different tag on either side of an edit.
        other
            .execute("UPDATE custom_tags SET sort_order=-1 WHERE id=?1", [second])
            .unwrap();
        tags.set_asset_tag(&paths, first, true).unwrap();
        let reordered = read();
        assert_eq!(reordered.assets[1].ids, [second, first]);
        tags.set_asset_tag(&paths, first, false).unwrap();
        other
            .execute(
                "UPDATE asset_tags SET assigned_at=7 WHERE tag_id=?1",
                [second],
            )
            .unwrap();
        let latest = read();
        assert_eq!(latest.vocabulary[0].last_used_at, Some(7));
        assert_eq!(latest.vocabulary[1].usage_count, Some(0));
    }

    #[test]
    #[ignore = "measures repeated grid batches over 100,000 synthetic tag assignments"]
    fn summary_vocabulary_cost() {
        use std::time::Instant;

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("tags.sqlite")).unwrap());
        let tags = Tags::new(Arc::clone(&store));
        let seed = Instant::now();
        store
            .write()
            .execute_batch(
                "BEGIN;
             WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<1000)
             INSERT INTO custom_tags(id,name,name_key,sort_order)
             SELECT i, 'tag-'||i, 'tag-'||i, i FROM ids;
             WITH RECURSIVE ids(i) AS (VALUES(0) UNION ALL SELECT i+1 FROM ids WHERE i<99999)
             INSERT INTO asset_tags(asset_path,tag_id)
             SELECT 'photo-'||i||'.jpg', 1+i%1000 FROM ids;
             COMMIT;",
            )
            .unwrap();
        let seed = seed.elapsed().as_micros();
        let batch = |start| {
            let paths = (start..start + 32)
                .map(|i| PathBuf::from(format!("photo-{i}.jpg")))
                .collect();
            let now = Instant::now();
            let rows = tags.summaries(paths).unwrap();
            let us = now.elapsed().as_micros();
            assert_eq!(rows.vocabulary.len(), 1000);
            assert_eq!(rows.assets.len(), 32);
            for (i, row) in rows.assets.iter().enumerate() {
                assert_eq!(row.ids, [1 + (start + i as i64) % 1000]);
            }
            (rows.vocabulary, us)
        };
        let (mut visible, first) = batch(0);
        let mut warm = Vec::new();
        for i in 1..=32 {
            let (next, us) = batch(i * 32);
            warm.push(us);
            visible = next;
        }
        assert_eq!(visible[0].usage_count, Some(100));
        let mut scanning = Vec::new();
        for i in 33..=64 {
            store
                .write()
                .execute(
                    "INSERT INTO tag_observations(asset_path,source_size,source_modified,keywords)
                     VALUES('photo-'||?1||'.jpg',42,1,'[\"camera\"]')",
                    [i * 32],
                )
                .unwrap();
            let (next, us) = batch(i * 32);
            scanning.push(us);
            visible = next;
        }
        assert_eq!(visible[0].usage_count, Some(100));
        store
            .write()
            .execute("UPDATE asset_tags SET assigned_at=1 WHERE tag_id=1", [])
            .unwrap();
        let (updated, after_write) = batch(0);
        assert_eq!(updated[0].last_used_at, Some(1));
        eprintln!(
            "summary vocabulary us seed={seed} first={first} warm={warm:?} scanning={scanning:?} after_write={after_write}"
        );

        // Reuse the same connection and 32 paths. Only the second read
        // discards the picker cache, after the write and outside both timers.
        let paths: Vec<_> = (0..32)
            .map(|i| PathBuf::from(format!("photo-{i}.jpg")))
            .collect();
        let measure = || {
            let paths = paths.clone();
            let now = Instant::now();
            let rows = tags.summaries(paths).unwrap();
            (rows, now.elapsed().as_micros())
        };
        let mut edited = Vec::new();
        let mut full = Vec::new();
        visible = updated;
        for i in 0..12 {
            let add = i % 2 == 0;
            // photo-1.jpg already has tag 2. Alternate tag 1's newest use.
            tags.set_asset_tag(&paths[1..2], 1, add).unwrap();
            let (next, us) = measure();
            edited.push(us);
            *tags.summary_vocabulary.lock() = None;
            let (control, us) = measure();
            full.push(us);
            assert_eq!(&next.vocabulary[..], &control.vocabulary[..]);
            assert_eq!(next.assets.len(), paths.len());
            assert_eq!(control.assets.len(), paths.len());
            for (a, b) in next.assets.iter().zip(&control.assets) {
                assert_eq!(a.path, b.path);
                assert_eq!(a.ids, b.ids);
                assert_eq!(a.embedded_version, b.embedded_version);
            }
            assert_eq!(visible[0].usage_count, Some(if add { 100 } else { 101 }));
            assert_eq!(
                next.vocabulary[0].usage_count,
                Some(if add { 101 } else { 100 })
            );
            if add {
                assert_eq!(next.assets[1].ids, [1, 2]);
            } else {
                assert_eq!(next.assets[1].ids, [2]);
                assert_eq!(next.vocabulary[0].last_used_at, Some(1));
            }
            visible = control.vocabulary;
        }
        eprintln!(
            "summary vocabulary edits us edited={edited:?} full={full:?} edited_total={} full_total={}",
            edited.iter().sum::<u128>(),
            full.iter().sum::<u128>()
        );
    }

    #[test]
    fn summaries_preserve_vocabulary_order_versions_and_empty_rows() {
        let (tags, store) = in_memory_with_store();
        let parent = tags.create_custom_tag(None, "Parent").unwrap();
        let child = tags.create_custom_tag(Some(parent.id), "Child").unwrap();
        let other = tags.create_custom_tag(None, "Other").unwrap();
        let a = PathBuf::from("/a.jpg");
        let b = PathBuf::from("/b.jpg");
        let paths = vec![a.clone(), b, a.clone()];
        tags.set_asset_tag(&paths[..1], child.id, true).unwrap();
        tags.set_asset_tag(&[a, "/outside.jpg".into()], other.id, true)
            .unwrap();
        store
            .write()
            .execute(
                "INSERT INTO tag_observations(asset_path,source_size,source_modified,keywords)
                 VALUES ('/a.jpg',10,20,'[\"keyword\"]'),('/b.jpg',30,40,'[]')",
                [],
            )
            .unwrap();
        let expected = tags.asset_tag_assignments_by_path(&paths).unwrap();
        let batch = tags.summaries(paths.clone()).unwrap();
        assert_eq!(&batch.vocabulary[..], tags.custom_tags().unwrap());
        assert_eq!(batch.assets.len(), paths.len());
        for (row, old) in batch.assets.iter().zip(expected) {
            assert_eq!(row.path, old.path);
            assert_eq!(
                row.ids,
                old.assignments.iter().map(|a| a.tag.id).collect::<Vec<_>>()
            );
        }
        assert_eq!(batch.assets[0].ids, [other.id, child.id]);
        assert_eq!(batch.assets[0].embedded_version, Some((10, 20)));
        assert_eq!(batch.assets[1].embedded_version, None);
        tags.set_asset_tag(&paths[..1], child.id, false).unwrap();
        let next = tags.summaries(paths).unwrap();
        assert_eq!(next.assets[0].ids, [other.id]);
        assert_eq!(&next.vocabulary[..], tags.custom_tags().unwrap());
        let empty = tags.summaries(Vec::new()).unwrap();
        assert!(empty.assets.is_empty());
        assert_eq!(empty.vocabulary[..], next.vocabulary[..]);
    }

    #[test]
    fn batch_assignments_preserve_paths_and_follow_tag_changes() {
        let tags = tags();
        let paths = [PathBuf::from("/a.jpg"), PathBuf::from("/b.jpg")];
        let tag = tags.create_custom_tag(None, "Before").unwrap();
        tags.set_asset_tag(&paths[..1], tag.id, true).unwrap();
        let rows = tags.asset_tag_assignments_by_path(&paths).unwrap();
        assert_eq!(rows[0].path, paths[0]);
        assert_eq!(rows[0].assignments[0].assigned_count, 1);
        assert!(rows[1].assignments.is_empty());
        tags.update_custom_tag(tag.id, None, "After").unwrap();
        assert_eq!(
            tags.asset_tag_assignments_by_path(&paths).unwrap()[0].assignments[0]
                .tag
                .name,
            "After"
        );
        tags.set_asset_tag(&paths[..1], tag.id, false).unwrap();
        assert!(
            tags.asset_tag_assignments_by_path(&paths)
                .unwrap()
                .iter()
                .all(|row| row.assignments.is_empty())
        );
        assert!(tags.asset_tag_assignments_by_path(&[]).unwrap().is_empty());
    }

    #[test]
    fn explicit_removal_withdraws_sidecar_and_manual_sources_but_keeps_person() {
        for manual in [false, true] {
            for person in [false, true] {
                let (tags, store) = in_memory_with_store();
                let asset = PathBuf::from("/photos/a.jpg");
                tags.import_sidecar_tags(&asset, &["Family".into()], &["People|Family".into()])
                    .unwrap();
                let tag = tags
                    .custom_tags()
                    .unwrap()
                    .into_iter()
                    .find(|tag| tag.path == "People|Family")
                    .unwrap();
                let other = PathBuf::from("/photos/other.jpg");
                tags.set_asset_tag(std::slice::from_ref(&other), tag.id, true)
                    .unwrap();
                if manual {
                    tags.set_asset_tag(std::slice::from_ref(&asset), tag.id, true)
                        .unwrap();
                }
                if person {
                    repo::insert_source(
                        &store.write(),
                        &asset.to_string_lossy(),
                        tag.id,
                        "person",
                        "person-1",
                    )
                    .unwrap();
                }
                tags.set_asset_tag(std::slice::from_ref(&asset), tag.id, false)
                    .unwrap();
                assert_eq!(
                    tags.asset_tag_source_kinds(&asset, tag.id).unwrap(),
                    if person { vec!["person"] } else { vec![] }
                );
                assert!(
                    tags.custom_tags()
                        .unwrap()
                        .iter()
                        .any(|item| item.id == tag.id)
                );
                assert!(
                    repo::effective_assignment_present(
                        &store.read(),
                        &other.to_string_lossy(),
                        tag.id
                    )
                    .unwrap()
                );
                let payload = tags.tag_xmp_payload(&asset).unwrap();
                assert_eq!(payload.previous_hierarchical, ["People|Family"]);
                assert_eq!(
                    payload.hierarchical,
                    if person {
                        vec!["People|Family"]
                    } else {
                        vec![]
                    }
                );
                assert!(tags.pending_tag_sync_paths().unwrap().contains(&asset));
                // Stale metadata cannot restore the removed assignment while XMP is pending.
                assert!(
                    !tags
                        .import_sidecar_tags(&asset, &["Family".into()], &["People|Family".into()])
                        .unwrap()
                );
                if !person {
                    tags.complete_tag_xmp_sync(&asset, &[], &[]).unwrap();
                    tags.import_sidecar_tags(&asset, &[], &[]).unwrap();
                    assert!(
                        tags.asset_tag_source_kinds(&asset, tag.id)
                            .unwrap()
                            .is_empty()
                    );
                }
            }
        }
    }

    #[test]
    fn sidecar_reconciliation_preserves_manual_source_and_requeues_xmp() {
        let (tags, store) = in_memory_with_store();
        let asset = PathBuf::from("/photos/a.jpg");
        let tag = tags.create_custom_tag(None, "Keeper").unwrap();
        tags.set_asset_tag(std::slice::from_ref(&asset), tag.id, true)
            .unwrap();
        let payload = tags.tag_xmp_payload(&asset).unwrap();
        tags.complete_tag_xmp_sync(&asset, &payload.subjects, &payload.hierarchical)
            .unwrap();
        assert!(tags.pending_tag_sync_paths().unwrap().is_empty());

        tags.import_sidecar_tags(&asset, &[], &[]).unwrap();
        let assignments = tags
            .asset_tag_assignments(std::slice::from_ref(&asset))
            .unwrap();
        assert_eq!(
            assignments
                .iter()
                .find(|row| row.tag.id == tag.id)
                .unwrap()
                .assigned_count,
            1
        );
        assert_eq!(tags.pending_tag_sync_paths().unwrap(), vec![asset.clone()]);
        let sources =
            crate::tags::repo::source_kinds(&store.read(), &asset.to_string_lossy(), tag.id)
                .unwrap();
        assert_eq!(sources, ["manual"]);
    }
}
