//! Rebuildable asset and directory index.
//!
//! Derived from the volumes behind the explicit roots in [`crate::library::user::roots`].
//! Deleting every row here only costs a re-scan; no user-owned fact is stored
//! in these tables.

use crate::browse::types::{
    AssetQuery, AssetSummary, DirectorySearchMatch, DirectorySummary, Page,
};
use crate::files::FsError;
use crate::library::repo::index::{
    self as repo, has_completed_directory_index, has_completed_index,
};
use crate::library::{
    DEFAULT_PAGE_SIZE, INDEX_WRITE_BATCH_SIZE, INDEX_WRITE_TIME_SLICE, Library, LibraryError,
    MAX_PAGE_SIZE,
};
use parking_lot::MutexGuard;
use std::{
    cmp::Ordering,
    collections::{BinaryHeap, HashSet, hash_map::Entry},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering as AtomicOrdering},
    },
    time::{Duration, Instant},
};

#[derive(Debug, Eq, PartialEq)]
struct IndexQueueEntry {
    depth: usize,
    sequence: usize,
    path: PathBuf,
}

impl Ord for IndexQueueEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        // BinaryHeap pops the greatest item. A smaller depth represents a
        // higher directory level and therefore a greater indexing priority.
        other
            .depth
            .cmp(&self.depth)
            .then_with(|| other.sequence.cmp(&self.sequence))
            .then_with(|| self.path.cmp(&other.path))
    }
}

impl PartialOrd for IndexQueueEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub(crate) struct DirectoryPriorityQueue {
    root: PathBuf,
    pending: BinaryHeap<IndexQueueEntry>,
    visited: HashSet<PathBuf>,
    next_sequence: usize,
    first_error: Option<LibraryError>,
}

impl DirectoryPriorityQueue {
    fn new(root: PathBuf) -> Self {
        let pending = BinaryHeap::from([IndexQueueEntry {
            depth: 0,
            sequence: 0,
            path: root.clone(),
        }]);
        Self {
            pending,
            visited: HashSet::from([root.clone()]),
            root,
            next_sequence: 1,
            first_error: None,
        }
    }

    fn pop_next(&mut self) -> Option<(PathBuf, usize)> {
        self.pending.pop().map(|entry| (entry.path, entry.depth))
    }

    fn enqueue_children(
        &mut self,
        parent_depth: usize,
        directories: Vec<DirectorySummary>,
        cancelled: &impl Fn() -> bool,
    ) -> Vec<DirectorySummary> {
        let mut safe_directories = directories
            .into_iter()
            .take_while(|_| !cancelled())
            .filter_map(|mut child| {
                let canonical = match child.path.canonicalize() {
                    Ok(path) => path,
                    Err(error) => {
                        self.first_error
                            .get_or_insert(LibraryError::IndexDirectory {
                                path: child.path,
                                source: error.into(),
                            });
                        return None;
                    }
                };
                if !canonical.starts_with(&self.root) || !self.visited.insert(canonical.clone()) {
                    return None;
                }
                child.path = canonical;
                Some(child)
            })
            .collect::<Vec<_>>();
        safe_directories.sort_unstable_by(|left, right| {
            left.name
                .to_ascii_lowercase()
                .cmp(&right.name.to_ascii_lowercase())
                .then_with(|| left.name.cmp(&right.name))
                .then_with(|| left.path.cmp(&right.path))
        });
        for child in &safe_directories {
            self.pending.push(IndexQueueEntry {
                depth: parent_depth.saturating_add(1),
                sequence: self.next_sequence,
                path: child.path.clone(),
            });
            self.next_sequence = self.next_sequence.saturating_add(1);
        }
        safe_directories
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexStats {
    pub asset_count: usize,
    pub directory_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexProgress {
    pub scan_id: i64,
    pub root_path: PathBuf,
    pub current_directory: PathBuf,
    pub pending_directory_count: usize,
    pub asset_count: usize,
    pub directory_count: usize,
    pub stage: IndexStage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexStage {
    Directories,
    Assets,
}

impl Library {
    /// Rebuilds one root in low-cost batches. Old rows survive until their
    /// stage completes, but are hidden from searches on the new generation.
    pub fn index_root(&self, root: &Path) -> Result<Option<IndexStats>, LibraryError> {
        self.index_root_with_progress(root, |_| {})
    }

    /// Returns whether a registered root has no complete index generation.
    /// Normal folder opens reuse a completed generation; explicit refresh
    /// invalidates it and makes this check true again.
    pub fn root_needs_index(&self, root: &Path) -> Result<bool, LibraryError> {
        let root = if self.roots()?.iter().any(|stored| stored == root) {
            root.to_owned()
        } else {
            root.canonicalize().unwrap_or_else(|_| root.to_owned())
        };
        let root = root.to_string_lossy();
        let mut reader = self.read_connection();
        let connection = reader.transaction()?;
        let registered = crate::library::repo::contains_root(&connection, &root)?;
        Ok(registered && repo::completed_index_stats(&connection, &root)?.is_none())
    }

    pub(crate) fn completed_index_stats(
        &self,
        root: &Path,
    ) -> Result<Option<IndexStats>, LibraryError> {
        Ok(repo::completed_index_stats(
            &self.read_connection(),
            &root.to_string_lossy(),
        )?)
    }

    pub fn index_root_with_progress(
        &self,
        root: &Path,
        mut report_progress: impl FnMut(IndexProgress),
    ) -> Result<Option<IndexStats>, LibraryError> {
        self.index_root_with_progress_and_directory_scan(root, &mut report_progress, |directory| {
            crate::files::scan_index_directories_with_checkpoint(directory, || {
                self.foreground.wait_for_background();
            })
        })
    }

    /// Rebuilds an index while allowing the application-owned filesystem
    /// catalog to share immediate-child directory scans with its tree worker.
    pub fn index_root_with_progress_and_directory_scan(
        &self,
        root: &Path,
        report_progress: impl FnMut(IndexProgress),
        scan_directories: impl FnMut(&Path) -> Result<Vec<DirectorySummary>, FsError>,
    ) -> Result<Option<IndexStats>, LibraryError> {
        self.index_root_with_progress_and_directory_scan_cancellable(
            root,
            report_progress,
            scan_directories,
            || false,
        )
    }

    /// The cancellation probe must be lock-free. It also runs while waiting
    /// for foreground work and inside the writer before publishing a stage.
    pub(crate) fn index_root_with_progress_and_directory_scan_cancellable(
        &self,
        root: &Path,
        mut report_progress: impl FnMut(IndexProgress),
        mut scan_directories: impl FnMut(&Path) -> Result<Vec<DirectorySummary>, FsError>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<IndexStats>, LibraryError> {
        if cancelled() || self.foreground.is_stopped() {
            return Ok(None);
        }
        let root = root
            .canonicalize()
            .map_err(|error| LibraryError::IndexDirectory {
                path: root.to_owned(),
                source: error.into(),
            })?;
        let invalidated = Arc::new(AtomicBool::new(false));
        {
            let mut active = self.indexing_roots.lock();
            let Entry::Vacant(entry) = active.entry(root.clone()) else {
                return Ok(None);
            };
            entry.insert(Arc::clone(&invalidated));
        }
        let cancelled = || invalidated.load(AtomicOrdering::Acquire) || cancelled();
        let result = self.index_root_inner(
            &root,
            &mut report_progress,
            &mut scan_directories,
            &cancelled,
        );
        self.indexing_roots.lock().remove(&root);
        result
    }

    pub fn list_assets(
        &self,
        root: &Path,
        directory: &Path,
        query: &AssetQuery,
        offset: usize,
    ) -> Result<Option<Page<AssetSummary>>, LibraryError> {
        // The index stores ratings, colors, and flags but the paged query path
        // here only serves cheap filters; metadata filters fall back to a
        // scanned-and-enriched page.
        if query.needs_metadata_enrichment() || !query.tag_ids.is_empty() {
            return Ok(None);
        }
        let root = root.to_string_lossy();
        let mut reader = self.read_connection();
        let connection = reader.transaction()?;
        if !has_completed_index(&connection, &root)? {
            return Ok(None);
        }
        let page_size = query
            .page_size
            .unwrap_or(DEFAULT_PAGE_SIZE)
            .clamp(1, MAX_PAGE_SIZE);
        let search = query
            .search
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let (total, items) = repo::asset_page(
            &connection,
            repo::AssetPageRequest {
                root: &root,
                directory: &directory.to_string_lossy(),
                search,
                kind: query.kind,
                direction: query.direction,
                sort: query.sort,
                limit: page_size,
                offset,
            },
        )?;
        let end = offset.saturating_add(items.len());
        Ok(Some(Page {
            items,
            next_cursor: (end < total).then_some(end),
            total,
        }))
    }

    pub fn list_directories(
        &self,
        root: &Path,
        parent: &Path,
    ) -> Result<Option<Vec<DirectorySummary>>, LibraryError> {
        let root = root.to_string_lossy();
        let mut reader = self.read_connection();
        let connection = reader.transaction()?;
        if !has_completed_directory_index(&connection, &root)? {
            return Ok(None);
        }
        let directories = repo::list_directories(&connection, &root, parent)?;
        Ok(Some(directories))
    }

    pub fn search_directories(
        &self,
        root: &Path,
        search: &str,
    ) -> Result<Option<Vec<DirectorySearchMatch>>, LibraryError> {
        if search.trim().is_empty() {
            return Ok(Some(Vec::new()));
        }
        self.search_directory_batch(root, search, None)
    }

    /// A scan ID exposes only committed rows of that scan. Without one the
    /// completion check and search must share a single reader snapshot.
    pub(crate) fn search_directory_batch(
        &self,
        root: &Path,
        search: &str,
        scan_id: Option<i64>,
    ) -> Result<Option<Vec<DirectorySearchMatch>>, LibraryError> {
        let root_text = root.to_string_lossy();
        let mut reader = self.read_connection();
        let connection = reader.transaction()?;
        if scan_id.is_none() && !has_completed_directory_index(&connection, &root_text)? {
            return Ok(None);
        }
        let search = search.trim();
        if search.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let directories = repo::search_directories(&connection, &root_text, search, scan_id)?;
        Ok(Some(
            directories
                .into_iter()
                .map(|directory| DirectorySearchMatch {
                    ancestors: directory_ancestors(root, &directory.path),
                    directory,
                })
                .collect(),
        ))
    }

    pub fn invalidate_index(&self, root: &Path) -> Result<(), LibraryError> {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
        let mut connection = self.write();
        // Serialize invalidation with both completion transactions. A worker
        // waiting for the writer must recheck this flag after it acquires it.
        if let Some(invalidated) = self.indexing_roots.lock().get(&root) {
            invalidated.store(true, AtomicOrdering::Release);
        }
        let transaction = connection.transaction()?;
        repo::forget_asset_completion(&transaction, &root)?;
        repo::forget_directory_completion(&transaction, &root)?;
        transaction.commit()?;
        Ok(())
    }

    fn index_root_inner(
        &self,
        root: &Path,
        report_progress: &mut impl FnMut(IndexProgress),
        scan_directories: &mut impl FnMut(&Path) -> Result<Vec<DirectorySummary>, FsError>,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Option<IndexStats>, LibraryError> {
        let stopped = || cancelled() || self.foreground.is_stopped();
        let _gate = loop {
            if stopped() {
                return Ok(None);
            }
            if let Some(guard) = self.index_gate.try_lock_for(Duration::from_millis(30)) {
                break guard;
            }
        };
        let index_started = Instant::now();
        let Some(scan_id) = self.begin_scan(root, &stopped)? else {
            return Ok(None);
        };
        let mut queue = DirectoryPriorityQueue::new(root.to_owned());
        let mut discovered_directories = Vec::new();
        let mut directory_count = 0;

        // Finish the tree before doing any asset work. A failed branch must
        // not hide readable siblings, nor allow cleanup of unvisited rows.
        while let Some((directory, depth)) = queue.pop_next() {
            if stopped() {
                return Ok(None);
            }
            let progress = IndexProgress {
                scan_id,
                root_path: root.to_owned(),
                current_directory: directory.clone(),
                pending_directory_count: queue.pending.len(),
                asset_count: 0,
                directory_count,
                stage: IndexStage::Directories,
            };
            report_progress(progress.clone());
            self.foreground.wait_for_background_or_cancel(cancelled);
            if stopped() || !self.contains_root(root)? {
                return Ok(None);
            }
            let directories = match scan_directories(&directory) {
                Ok(directories) => directories,
                Err(FsError::Cancelled) => return Ok(None),
                Err(source) => {
                    let error = LibraryError::IndexDirectory {
                        path: directory,
                        source,
                    };
                    if depth == 0 {
                        return Err(error);
                    }
                    queue.first_error.get_or_insert(error);
                    continue;
                }
            };
            let children = queue.enqueue_children(depth, directories, &stopped);
            if stopped()
                || !self.write_directory_index_batch(
                    root,
                    &directory,
                    scan_id,
                    &children,
                    &stopped,
                    |committed| {
                        report_progress(IndexProgress {
                            pending_directory_count: queue.pending.len(),
                            directory_count: directory_count + committed,
                            ..progress.clone()
                        });
                    },
                )?
            {
                return Ok(None);
            }
            directory_count += children.len();
            discovered_directories.push(directory);
        }
        if stopped() {
            return Ok(None);
        }
        if let Some(error) = queue.first_error {
            return Err(error);
        }
        drop(queue);
        if !self.finish_directory_index(root, scan_id, directory_count, &stopped)? {
            return Ok(None);
        }

        let mut first_error = None;
        let mut asset_count = 0;
        for (index, directory) in discovered_directories.iter().enumerate() {
            if stopped() {
                return Ok(None);
            }
            let progress = IndexProgress {
                scan_id,
                root_path: root.to_owned(),
                current_directory: directory.clone(),
                pending_directory_count: discovered_directories.len() - index,
                asset_count,
                directory_count,
                stage: IndexStage::Assets,
            };
            report_progress(progress.clone());
            self.foreground.wait_for_background_or_cancel(cancelled);
            // A foreground listing can first appear while the worker yields.
            self.snapshots.wait_for_listing(root, directory, cancelled);
            if stopped() || !self.contains_root(root)? {
                return Ok(None);
            }
            let assets = if let Some(assets) =
                self.snapshots
                    .validated_directory_assets(root, directory, index_started)
            {
                assets
            } else {
                match crate::files::scan_assets_with_progress_and_cancel(
                    directory,
                    |_| self.foreground.wait_for_background_or_cancel(cancelled),
                    stopped,
                ) {
                    Ok(assets) => Arc::new(assets),
                    Err(FsError::Cancelled) => return Ok(None),
                    Err(source) => {
                        let error = LibraryError::IndexDirectory {
                            path: directory.clone(),
                            source,
                        };
                        if directory == root {
                            return Err(error);
                        }
                        first_error.get_or_insert(error);
                        continue;
                    }
                }
            };
            if stopped()
                || !self.write_asset_index_batch(root, directory, scan_id, &assets, &stopped)?
            {
                return Ok(None);
            }
            asset_count += assets.len();
            report_progress(IndexProgress {
                pending_directory_count: progress.pending_directory_count - 1,
                asset_count,
                ..progress
            });
        }
        if stopped() {
            return Ok(None);
        }
        if let Some(error) = first_error {
            return Err(error);
        }
        if !self.finish_index(root, scan_id, asset_count, directory_count, &stopped)? {
            return Ok(None);
        }
        Ok(Some(IndexStats {
            asset_count,
            directory_count,
        }))
    }

    /// Check after taking the writer so refresh cannot race a queued commit.
    /// Check again before committing so cancellation during cleanup rolls back
    /// both the old-row deletions and the completion marker.
    fn write_index_transaction<T>(
        &self,
        root: &Path,
        cancelled: &impl Fn() -> bool,
        write: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<T>,
    ) -> Result<Option<T>, LibraryError> {
        let mut connection = self.write();
        let transaction = connection.transaction()?;
        if cancelled()
            || !crate::library::repo::contains_root(&transaction, &root.to_string_lossy())?
        {
            return Ok(None);
        }
        let result = write(&transaction)?;
        if cancelled() {
            return Ok(None);
        }
        transaction.commit()?;
        // Hand the writer to an existing waiter before starting another batch.
        MutexGuard::unlock_fair(connection);
        Ok(Some(result))
    }

    fn write_directory_index_batch(
        &self,
        root: &Path,
        parent: &Path,
        scan_id: i64,
        directories: &[DirectorySummary],
        cancelled: &impl Fn() -> bool,
        mut committed: impl FnMut(usize),
    ) -> Result<bool, LibraryError> {
        // Correct the optimistic child status from the parent's initial listing.
        let Some(()) = self.write_index_transaction(root, cancelled, |tx| {
            repo::update_directory_status(tx, root, parent, !directories.is_empty(), scan_id)
        })?
        else {
            return Ok(false);
        };
        if directories.is_empty() {
            committed(0);
        }
        let mut offset = 0;
        while offset < directories.len() {
            let batch =
                &directories[offset..directories.len().min(offset + INDEX_WRITE_BATCH_SIZE)];
            let Some(()) = self.write_index_transaction(root, cancelled, |tx| {
                let started = Instant::now();
                let mut statement = repo::directory_insert(tx)?;
                for (processed, directory) in batch.iter().enumerate() {
                    if processed > 0 && started.elapsed() >= INDEX_WRITE_TIME_SLICE {
                        break;
                    }
                    offset += 1;
                    repo::write_directory(&mut statement, root, parent, directory, scan_id)?;
                }
                Ok(())
            })?
            else {
                return Ok(false);
            };
            committed(offset);
        }
        Ok(true)
    }

    pub(crate) fn write_asset_index_batch(
        &self,
        root: &Path,
        parent: &Path,
        scan_id: i64,
        assets: &[AssetSummary],
        cancelled: &impl Fn() -> bool,
    ) -> Result<bool, LibraryError> {
        let mut offset = 0;
        while offset < assets.len() {
            let batch = &assets[offset..assets.len().min(offset + INDEX_WRITE_BATCH_SIZE)];
            let Some(()) = self.write_index_transaction(root, cancelled, |tx| {
                let started = Instant::now();
                let mut statements = repo::AssetStatements::new(tx)?;
                for (processed, asset) in batch.iter().enumerate() {
                    if processed > 0 && started.elapsed() >= INDEX_WRITE_TIME_SLICE {
                        break;
                    }
                    offset += 1;
                    if statements.mark_unchanged(root, parent, scan_id, asset)? {
                        continue;
                    }
                    statements.upsert(root, parent, scan_id, asset)?;
                    statements.insert_search_key(root, asset)?;
                    let search_rowid = statements.search_rowid(root, asset)?;
                    statements.insert_search(root, parent, asset, search_rowid)?;
                }
                Ok(())
            })?
            else {
                return Ok(false);
            };
        }
        Ok(true)
    }

    fn begin_scan(
        &self,
        root: &Path,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Option<i64>, LibraryError> {
        // Batches upsert in place. Clear prior completion markers atomically
        // before any changed row can be mistaken for a completed generation.
        self.write_index_transaction(root, cancelled, |tx| {
            repo::forget_asset_completion(tx, root)?;
            repo::forget_directory_completion(tx, root)?;
            repo::next_scan_id(tx)
        })
    }

    fn finish_directory_index(
        &self,
        root: &Path,
        scan_id: i64,
        directory_count: usize,
        cancelled: &impl Fn() -> bool,
    ) -> Result<bool, LibraryError> {
        let completed = self.write_index_transaction(root, cancelled, |tx| {
            repo::forget_old_directories(tx, root, scan_id)?;
            repo::complete_directory_index(tx, root, directory_count)
        })?;
        Ok(completed.is_some())
    }

    pub(crate) fn finish_index(
        &self,
        root: &Path,
        scan_id: i64,
        asset_count: usize,
        directory_count: usize,
        cancelled: &impl Fn() -> bool,
    ) -> Result<bool, LibraryError> {
        let completed = self.write_index_transaction(root, cancelled, |tx| {
            repo::forget_old_search_rows(tx, root, scan_id)?;
            repo::forget_old_search_keys(tx, root, scan_id)?;
            repo::forget_old_assets(tx, root, scan_id)?;
            repo::complete_asset_index(tx, root, asset_count, directory_count)
        })?;
        Ok(completed.is_some())
    }
}

fn directory_ancestors(root: &Path, directory: &Path) -> Vec<DirectorySummary> {
    let Ok(relative) = directory.strip_prefix(root) else {
        return Vec::new();
    };
    let components = relative.components().collect::<Vec<_>>();
    let mut path = root.to_path_buf();
    components
        .iter()
        .take(components.len().saturating_sub(1))
        .map(|component| {
            path.push(component.as_os_str());
            DirectorySummary {
                path: path.clone(),
                name: component.as_os_str().to_string_lossy().into_owned(),
                has_children: true,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn rebuilding_does_not_reuse_a_listing_from_before_this_generation() {
        let dir = tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let library = Library::in_memory().unwrap();
        library.add_root(&root).unwrap();
        std::fs::write(root.join("before.jpg"), b"photo").unwrap();
        library
            .snapshots
            .browse_directory(&root, &root, |_| {})
            .unwrap();
        std::fs::rename(root.join("before.jpg"), root.join("after.jpg")).unwrap();

        library.index_root(&root).unwrap();
        let page = library
            .list_assets(&root, &root, &AssetQuery::default(), 0)
            .unwrap()
            .unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].name, "after.jpg");
    }

    #[test]
    fn directory_priority_queue_visits_all_siblings_before_descendants() {
        let root = tempdir().unwrap();
        for path in ["beta/deep", "alpha/deep"] {
            std::fs::create_dir_all(root.path().join(path)).unwrap();
        }
        let canonical_root = root.path().canonicalize().unwrap();
        let mut queue = DirectoryPriorityQueue::new(canonical_root.clone());
        let mut order = Vec::new();

        while let Some((directory, depth)) = queue.pop_next() {
            order.push(directory.strip_prefix(&canonical_root).unwrap().to_owned());
            let scan = crate::files::scan_index_directory(&directory).unwrap();
            queue.enqueue_children(depth, scan.directories, &|| false);
        }

        assert_eq!(
            order,
            ["", "alpha", "beta", "alpha/deep", "beta/deep"].map(PathBuf::from)
        );
    }

    #[test]
    fn higher_level_directory_preempts_an_earlier_deep_directory() {
        let root = tempdir().unwrap();
        let shallow = root.path().join("shallow");
        let deep = root.path().join("parent").join("deep");
        std::fs::create_dir_all(&shallow).unwrap();
        std::fs::create_dir_all(&deep).unwrap();
        let canonical_root = root.path().canonicalize().unwrap();
        let mut queue = DirectoryPriorityQueue::new(canonical_root);
        queue.pop_next();

        queue.enqueue_children(
            1,
            vec![DirectorySummary {
                path: deep.canonicalize().unwrap(),
                name: "deep".into(),
                has_children: false,
            }],
            &|| false,
        );
        queue.enqueue_children(
            0,
            vec![DirectorySummary {
                path: shallow.canonicalize().unwrap(),
                name: "shallow".into(),
                has_children: false,
            }],
            &|| false,
        );

        assert_eq!(queue.pop_next(), Some((shallow.canonicalize().unwrap(), 1)));
        assert_eq!(queue.pop_next(), Some((deep.canonicalize().unwrap(), 2)));
    }
}

#[cfg(test)]
mod generation_tests;
