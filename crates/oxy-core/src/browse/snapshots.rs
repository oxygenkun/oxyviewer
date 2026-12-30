//! Browse-owned snapshots, validation and persistence lifetime.
use crate::storage::Store;

pub(crate) struct BrowseSnapshots {
    store: Arc<Store>,
    directory_snapshots: DirectorySnapshots,
    foreground: Arc<crate::jobs::ForegroundGate>,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum BrowseError {
    #[error("directory snapshot changed; reload the first page")]
    StaleDirectorySnapshot,
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Store(#[from] crate::storage::StoreError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Filesystem(#[from] crate::files::FsError),
}

use crate::browse::{
    repo,
    types::{AssetQuery, AssetSummary, Page},
};
use crate::files::{AssetOrder, FsCatalog, FsError, NameListing, ScanContext, TagDirectoryEntries};
use parking_lot::Mutex;
use rusqlite::Connection;
use std::{
    collections::HashMap,
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};

type DirectoryKey = (PathBuf, PathBuf);

const SNAPSHOT_PERSIST_QUEUE_CAPACITY: usize = 64;

pub(crate) struct DirectorySnapshots {
    slots: Mutex<HashMap<DirectoryKey, Arc<Slot>>>,
    pub background_scan: Mutex<()>,
    // A scan already using background_scan may be ahead of the directory
    // needed by the index. Only that in-flight scan may share its admission.
    index_waiting: AtomicUsize,
    persistence: SnapshotPersistence,
}

struct SnapshotPersistence {
    sender: SyncSender<PersistenceMessage>,
    runtime: crate::runtime::CoreRuntime,
}

enum PersistenceMessage {
    Persist(Arc<Slot>),
    Shutdown,
}

#[derive(Default)]
struct Slot {
    state: Mutex<SnapshotState>,
    scan: Mutex<()>,
    completed: parking_lot::Condvar,
    foreground_waiting: AtomicUsize,
    index_waiting: AtomicUsize,
    persistence: Mutex<PendingPersistence>,
    persistence_fence: Mutex<()>,
}

#[derive(Default)]
struct PendingPersistence {
    queued: bool,
    latest: Option<PersistenceItem>,
}

struct PersistenceItem {
    root: PathBuf,
    directory: PathBuf,
    epoch: u64,
    revision: u64,
    assets: Arc<Vec<AssetSummary>>,
}

#[derive(Default)]
struct SnapshotState {
    current: Option<Arc<Snapshot>>,
    epoch: u64,
    loaded: bool,
    validated: bool,
    validated_at: Option<Instant>,
    validating: bool,
    error: Option<String>,
    revision: u64,
    previous: Option<(u64, Arc<Snapshot>)>,
    persistence_error: Option<String>,
}

enum Contents {
    Names(NameListing),
    Full(Arc<Vec<AssetSummary>>),
}

pub(super) struct Snapshot {
    contents: Contents,
    order: Mutex<Option<Arc<AssetOrder>>>,
}

impl Snapshot {
    fn shared(assets: Arc<Vec<AssetSummary>>) -> Arc<Self> {
        Arc::new(Self {
            contents: Contents::Full(assets),
            order: Mutex::default(),
        })
    }

    pub(super) fn assets(&self) -> Option<&Arc<Vec<AssetSummary>>> {
        match &self.contents {
            Contents::Full(assets) => Some(assets),
            Contents::Names(_) => None,
        }
    }

    pub(super) fn names(&self) -> Option<&NameListing> {
        match &self.contents {
            Contents::Names(names) => Some(names),
            Contents::Full(_) => None,
        }
    }

    /// Each immutable snapshot owns one lazy order. Only readers sorting that
    /// snapshot wait for it, never the slot, persistence worker or other folders.
    pub(super) fn unfiltered_page(
        &self,
        query: &AssetQuery,
        offset: usize,
    ) -> Option<Page<AssetSummary>> {
        if query.kind.is_some()
            || query.search.as_ref().is_some_and(|s| !s.is_empty())
            || query.filters_tags()
            || query.person_tuple_filter.is_some()
            || query.needs_metadata_enrichment()
        {
            return None;
        }
        let assets = self.assets()?;
        let order = {
            let mut cached = self.order.lock();
            if cached
                .as_ref()
                .is_some_and(|order| order.sort != query.sort)
            {
                *cached = None;
            }
            Arc::clone(cached.get_or_insert_with(|| Arc::new(AssetOrder::new(assets, query))))
        };
        Some(order.page(assets, query, offset))
    }
}

pub struct DirectoryRead {
    pub(super) snapshot: Arc<Snapshot>,
    pub source: &'static str,
    pub needs_validation: bool,
    pub epoch: u64,
    pub error: Option<String>,
    pub revision: u64,
    pub snapshot_serialize_ms: u64,
    pub snapshot_persist_ms: u64,
}

struct SnapshotPublish {
    published: bool,
    enqueue_ms: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Validation {
    Superseded,
    Unchanged,
    Updated,
}

impl DirectorySnapshots {
    pub(crate) fn new(connection: Arc<Mutex<Connection>>) -> Self {
        let (sender, receiver) = mpsc::sync_channel(SNAPSHOT_PERSIST_QUEUE_CAPACITY);
        let runtime = crate::runtime::CoreRuntime::default();
        let stopping_sender = sender.clone();
        runtime.on_stop(move || {
            // A full channel already wakes the consumer. Accepted cache writes
            // drain before exit; shutdown never blocks to enqueue its sentinel.
            let _ = stopping_sender.try_send(PersistenceMessage::Shutdown);
        });
        let worker_runtime = runtime.clone();
        runtime
            .spawn_named("directory-snapshot-persistence".into(), move || {
                loop {
                    let message = if worker_runtime.is_stopping() {
                        receiver.try_recv().ok()
                    } else {
                        receiver.recv().ok()
                    };
                    let Some(message) = message else {
                        break;
                    };
                    match message {
                        PersistenceMessage::Persist(slot) => {
                            persist_pending_snapshots(&connection, &slot);
                        }
                        PersistenceMessage::Shutdown => break,
                    }
                }
            })
            .expect("directory snapshot persistence worker must start");
        Self {
            slots: Mutex::new(HashMap::new()),
            background_scan: Mutex::new(()),
            index_waiting: AtomicUsize::new(0),
            persistence: SnapshotPersistence { sender, runtime },
        }
    }

    /// Waits for accepted persistence work to drain after stopping admission.
    pub(crate) fn shutdown(&self, timeout: Duration) -> bool {
        self.persistence.runtime.shutdown(timeout)
    }

    pub(crate) fn stop(&self) {
        self.persistence.runtime.stop();
    }

    fn enqueue(&self, slot: Arc<Slot>, item: PersistenceItem) -> Result<(), String> {
        if self.persistence.runtime.is_stopping() {
            return Err("application is shutting down".into());
        }
        let mut pending = slot.persistence.lock();
        pending.latest = Some(item);
        if pending.queued {
            return Ok(());
        }
        pending.queued = true;
        drop(pending);
        self.persistence
            .sender
            .send(PersistenceMessage::Persist(slot))
            .map_err(|error| error.to_string())
    }

    fn validated_assets(
        &self,
        root: &Path,
        directory: &Path,
        not_older_than: Instant,
    ) -> Option<Arc<Vec<AssetSummary>>> {
        let slot = self
            .slots
            .lock()
            .get(&(root.to_owned(), directory.to_owned()))
            .cloned()?;
        let state = slot.state.lock();
        (state.validated && state.validated_at.is_some_and(|at| at >= not_older_than))
            .then(|| {
                state
                    .current
                    .as_ref()
                    .and_then(|snapshot| snapshot.assets().cloned())
            })
            .flatten()
    }
}

impl Drop for DirectorySnapshots {
    fn drop(&mut self) {
        self.shutdown(Duration::from_secs(2));
    }
}

fn persist_pending_snapshots(connection: &Mutex<Connection>, slot: &Slot) {
    loop {
        let item = {
            let mut pending = slot.persistence.lock();
            let Some(item) = pending.latest.take() else {
                pending.queued = false;
                return;
            };
            item
        };
        let json = match serde_json::to_string(item.assets.as_ref()) {
            Ok(json) => json,
            Err(error) => {
                record_persistence_error(slot, &item, error.to_string());
                continue;
            }
        };
        let _fence = slot.persistence_fence.lock();
        {
            let state = slot.state.lock();
            if state.epoch != item.epoch
                || state.revision != item.revision
                || state
                    .current
                    .as_ref()
                    .and_then(|snapshot| snapshot.assets())
                    .is_none_or(|assets| !Arc::ptr_eq(assets, &item.assets))
            {
                continue;
            }
        }
        let result = repo::store_snapshot(&connection.lock(), &item.root, &item.directory, &json);
        let mut state = slot.state.lock();
        if state.epoch == item.epoch && state.revision == item.revision {
            match result {
                Ok(_) => state.persistence_error = None,
                Err(error) => state.persistence_error = Some(error.to_string()),
            }
        }
    }
}

fn record_persistence_error(slot: &Slot, item: &PersistenceItem, error: String) {
    let mut state = slot.state.lock();
    if state.epoch == item.epoch && state.revision == item.revision {
        state.persistence_error = Some(error);
    }
}

impl BrowseSnapshots {
    pub(crate) fn new(store: Arc<Store>, foreground: Arc<crate::jobs::ForegroundGate>) -> Self {
        let directory_snapshots = DirectorySnapshots::new(store.shared_connection());
        Self {
            store,
            directory_snapshots,
            foreground,
        }
    }
    pub(crate) fn stop(&self) {
        self.directory_snapshots.stop();
    }
    pub(crate) fn shutdown(&self, timeout: Duration) -> bool {
        self.directory_snapshots.shutdown(timeout)
    }

    pub(crate) fn validated_directory_assets(
        &self,
        root: &Path,
        directory: &Path,
        not_older_than: Instant,
    ) -> Option<Arc<Vec<AssetSummary>>> {
        self.directory_snapshots
            .validated_assets(root, directory, not_older_than)
    }

    fn directory_slot(&self, root: &Path, directory: &Path) -> Result<Arc<Slot>, BrowseError> {
        if !directory.starts_with(root)
            || directory
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(crate::files::FsError::OutsideSessionRoot(directory.to_owned()).into());
        }
        Ok(self
            .directory_snapshots
            .slots
            .lock()
            .entry((root.to_owned(), directory.to_owned()))
            .or_default()
            .clone())
    }

    /// Reads an independently completed directory. Only a cold miss touches
    /// the volume. Concurrent requests share one scan and one in-memory list.
    #[cfg(test)]
    pub(crate) fn browse_directory(
        &self,
        root: &Path,
        directory: &Path,
        report: impl FnMut(crate::files::ScanProgress),
    ) -> Result<DirectoryRead, BrowseError> {
        self.browse_directory_revision(root, directory, None, &FsCatalog::default(), false, report)
    }

    pub(crate) fn browse_directory_revision(
        &self,
        root: &Path,
        directory: &Path,
        revision: Option<u64>,
        catalog: &FsCatalog,
        allow_names: bool,
        mut report: impl FnMut(crate::files::ScanProgress),
    ) -> Result<DirectoryRead, BrowseError> {
        let slot = self.directory_slot(root, directory)?;
        {
            let mut state = slot.state.lock();
            if let Some(revision) = revision {
                let snapshot = if revision == state.revision {
                    state.current.clone()
                } else {
                    state
                        .previous
                        .as_ref()
                        .filter(|(old, _)| *old == revision)
                        .map(|(_, snapshot)| Arc::clone(snapshot))
                };
                return snapshot
                    .filter(|snapshot| allow_names || snapshot.assets().is_some())
                    .map(|snapshot| DirectoryRead {
                        snapshot,
                        source: "memory",
                        needs_validation: false,
                        epoch: state.epoch,
                        error: state.error.clone(),
                        revision,
                        snapshot_serialize_ms: 0,
                        snapshot_persist_ms: 0,
                    })
                    .ok_or(BrowseError::StaleDirectorySnapshot);
            }
            if !state.loaded {
                let json = repo::load_snapshot(&self.store.read(), root, directory)?;
                let has_snapshot_record =
                    json.is_some() || self.has_ancestor_snapshot_tombstone(root, directory)?;
                state.current = json
                    .and_then(|json| serde_json::from_str(&json).ok())
                    .map(|assets| Snapshot::shared(Arc::new(assets)));
                // Reuse a current completed index when no snapshot or explicit
                // invalidation record exists; this keeps an offline open cheap.
                if state.current.is_none() && !has_snapshot_record {
                    let mut reader = self.store.read();
                    let transaction = reader.transaction()?;
                    if crate::library::repo::index::has_completed_index(
                        &transaction,
                        &root.to_string_lossy(),
                    )? {
                        state.current = Some(Snapshot::shared(Arc::new(
                            crate::library::repo::index::directory_assets(
                                &transaction,
                                root,
                                directory,
                            )?,
                        )));
                    }
                }
                state.loaded = true;
            }
            if let Some(snapshot) = state.current.clone()
                && (allow_names || snapshot.assets().is_some())
            {
                let needs_validation = !state.validated && !state.validating;
                state.validating |= needs_validation;
                return Ok(DirectoryRead {
                    source: if state.validated || snapshot.names().is_some() {
                        "memory"
                    } else {
                        "snapshot"
                    },
                    snapshot,
                    needs_validation,
                    epoch: state.epoch,
                    error: state.error.clone(),
                    revision: state.revision,
                    snapshot_serialize_ms: 0,
                    snapshot_persist_ms: 0,
                });
            }
        }
        slot.foreground_waiting.fetch_add(1, Ordering::AcqRel);
        let _scan = slot.scan.lock();
        slot.foreground_waiting.fetch_sub(1, Ordering::AcqRel);
        // Another foreground consumer may have filled the slot while waiting.
        let epoch = {
            let state = slot.state.lock();
            if let Some(snapshot) = state.current.clone()
                && (allow_names || snapshot.assets().is_some())
            {
                return Ok(DirectoryRead {
                    snapshot,
                    source: "memory",
                    needs_validation: false,
                    epoch: state.epoch,
                    error: state.error.clone(),
                    revision: state.revision,
                    snapshot_serialize_ms: 0,
                    snapshot_persist_ms: 0,
                });
            }
            state.epoch
        };
        let mut children = ScanContext::begin(catalog);
        if allow_names && deferred::prefer_names(directory) {
            let read =
                self.try_name_listing(root, directory, &slot, epoch, &mut children, &mut report)?;
            children.publish(catalog, directory);
            return Ok(read);
        }
        let assets = self.scan_browse_directory(root, directory, &mut children, report)?;
        let publish = self.publish_directory(root, directory, &slot, epoch, assets.clone())?;
        if !publish.published {
            return Err(BrowseError::StaleDirectorySnapshot);
        }
        let state = slot.state.lock();
        let snapshot = state
            .current
            .as_ref()
            .filter(|current| current.assets().is_some_and(|v| Arc::ptr_eq(v, &assets)))
            .ok_or(BrowseError::StaleDirectorySnapshot)?;
        let snapshot = Arc::clone(snapshot);
        let revision = state.revision;
        drop(state);
        children.publish(catalog, directory);
        Ok(DirectoryRead {
            snapshot,
            source: "filesystem",
            needs_validation: false,
            epoch,
            error: None,
            revision,
            snapshot_serialize_ms: 0,
            snapshot_persist_ms: publish.enqueue_ms,
        })
    }

    fn scan_browse_directory(
        &self,
        root: &Path,
        directory: &Path,
        children: &mut ScanContext,
        mut report: impl FnMut(crate::files::ScanProgress),
    ) -> Result<Arc<Vec<AssetSummary>>, BrowseError> {
        report(crate::files::ScanProgress {
            resolving: true,
            ..Default::default()
        });
        let started = std::time::Instant::now();
        let resolved = directory.canonicalize()?;
        let resolve_ms = started.elapsed().as_millis() as u64;
        if !resolved.starts_with(root) {
            return Err(crate::files::FsError::OutsideSessionRoot(resolved).into());
        }
        if directory != resolved {
            children.discard();
        }
        Ok(Arc::new(crate::files::scan_assets_with_context(
            directory,
            |mut scan| {
                scan.resolve_ms = resolve_ms;
                report(scan);
            },
            || self.foreground.is_stopped(),
            children,
        )?))
    }

    fn publish_directory(
        &self,
        root: &Path,
        directory: &Path,
        slot: &Arc<Slot>,
        epoch: u64,
        assets: Arc<Vec<AssetSummary>>,
    ) -> Result<SnapshotPublish, BrowseError> {
        // Membership and all page attributes already returned to a host must
        // agree before a full scan can take over the same revision.
        let previous = {
            let state = slot.state.lock();
            if state.epoch != epoch {
                return Ok(SnapshotPublish {
                    published: false,
                    enqueue_ms: 0,
                });
            }
            state.current.clone()
        };
        let same_listing = previous
            .as_ref()
            .and_then(|old| old.names())
            .is_some_and(|names| names.reconcile(Arc::clone(&assets)));
        let next = Snapshot::shared(Arc::clone(&assets));
        if same_listing {
            *next.order.lock() = previous
                .as_ref()
                .and_then(|s| s.names())
                .and_then(NameListing::reconciled_order);
        }
        let fence = slot.persistence_fence.lock();
        let revision = {
            let mut state = slot.state.lock();
            if state.epoch != epoch {
                return Ok(SnapshotPublish {
                    published: false,
                    enqueue_ms: 0,
                });
            }
            if !same_listing {
                state.previous = state
                    .current
                    .take()
                    .filter(|snapshot| snapshot.assets().is_some())
                    .map(|snapshot| (state.revision, snapshot));
                state.revision += 1;
            }
            state.current = Some(next);
            state.loaded = true;
            state.validated = true;
            state.validated_at = Some(Instant::now());
            state.validating = false;
            state.error = None;
            state.persistence_error = None;
            state.revision
        };
        drop(fence);
        slot.completed.notify_all();
        let enqueue_started = std::time::Instant::now();
        if let Err(error) = self.directory_snapshots.enqueue(
            slot.clone(),
            PersistenceItem {
                root: root.to_owned(),
                directory: directory.to_owned(),
                epoch,
                revision,
                assets,
            },
        ) {
            let mut state = slot.state.lock();
            if state.epoch == epoch && state.revision == revision {
                state.persistence_error = Some(error);
            }
        }
        Ok(SnapshotPublish {
            published: true,
            enqueue_ms: enqueue_started.elapsed().as_millis() as u64,
        })
    }

    /// A single background directory scan at a time. Failed scans retain the
    /// last complete snapshot. Epoch fencing prevents refresh from reviving it.
    pub(super) fn revalidate_directory(
        &self,
        root: &Path,
        directory: &Path,
        epoch: u64,
        mut report: impl FnMut(crate::files::ScanProgress),
    ) -> Result<Validation, BrowseError> {
        let mut admitted_until = None;
        let _background = self.begin_validation(&mut admitted_until, None);
        let slot = self.directory_slot(root, directory)?;
        let previous = {
            let state = slot.state.lock();
            if state.epoch != epoch {
                return Ok(Validation::Superseded);
            }
            state.current.clone()
        };
        let result = self
            .scan_browse_directory(root, directory, &mut ScanContext::Background, |progress| {
                self.admit_validation(
                    &mut admitted_until,
                    &self.directory_snapshots.index_waiting,
                    None,
                );
                report(progress);
            })
            .and_then(|assets| {
                // Compare outside the slot lock. Even an unchanged listing can
                // come from the root index and still need its own disk snapshot.
                let unchanged = previous
                    .as_ref()
                    .is_some_and(|old| old.assets() == Some(&assets));
                let publish = self.publish_directory(root, directory, &slot, epoch, assets)?;
                Ok(if !publish.published {
                    Validation::Superseded
                } else if unchanged {
                    Validation::Unchanged
                } else {
                    Validation::Updated
                })
            });
        let mut state = slot.state.lock();
        if state.epoch != epoch {
            return Ok(Validation::Superseded);
        }
        state.validating = false;
        // Retry on next explicit refresh/restart rather than an offline loop.
        state.validated = true;
        state.error = result.as_ref().err().map(ToString::to_string);
        result
    }

    pub(crate) fn has_directory_snapshot(
        &self,
        root: &Path,
        directory: &Path,
    ) -> Result<bool, BrowseError> {
        if self
            .directory_slot(root, directory)?
            .state
            .lock()
            .current
            .is_some()
        {
            return Ok(true);
        }
        Ok(repo::has_snapshot(&self.store.read(), root, directory)?)
    }

    pub(crate) fn invalidate_snapshot_root(&self, root: &Path) -> Result<(), BrowseError> {
        self.with_invalidated_root(root, |connection| {
            repo::forget_root(connection, root).map_err(Into::into)
        })
    }

    pub(crate) fn with_invalidated_root(
        &self,
        root: &Path,
        operation: impl FnOnce(&mut Connection) -> Result<(), BrowseError>,
    ) -> Result<(), BrowseError> {
        let slots = self.directory_snapshots.slots.lock();
        let matching = slots
            .iter()
            .filter(|((stored, _), _)| stored == root)
            .map(|(_, slot)| slot)
            .collect::<Vec<_>>();
        let _persistence_fences = matching
            .iter()
            .map(|slot| slot.persistence_fence.lock())
            .collect::<Vec<_>>();
        let mut states = matching
            .iter()
            .map(|slot| slot.state.lock())
            .collect::<Vec<_>>();
        for state in &mut states {
            state.epoch += 1;
            state.revision += 1;
            state.current = None;
            state.previous = None;
            state.loaded = true;
            state.validated = false;
            state.validating = false;
            state.error = None;
        }
        for slot in &matching {
            slot.completed.notify_all();
        }
        operation(&mut self.store.write())
    }

    fn has_ancestor_snapshot_tombstone(
        &self,
        root: &Path,
        directory: &Path,
    ) -> Result<bool, BrowseError> {
        let connection = self.store.read();
        let tombstones = repo::tombstones(&connection, root)?;
        Ok(tombstones
            .iter()
            .any(|tombstone| directory.starts_with(tombstone)))
    }

    /// Explicit refresh and file operations invalidate both memory and disk,
    /// including descendant snapshots when a folder was moved or deleted.
    pub(crate) fn invalidate_directory_snapshots(
        &self,
        directory: &Path,
    ) -> Result<(), BrowseError> {
        let directory = directory
            .canonicalize()
            .unwrap_or_else(|_| directory.to_owned());
        let slots = self.directory_snapshots.slots.lock();
        let matching = slots
            .iter()
            .filter(|((_, path), _)| path.starts_with(&directory))
            .map(|(_, slot)| slot)
            .collect::<Vec<_>>();
        let _persistence_fences = matching
            .iter()
            .map(|slot| slot.persistence_fence.lock())
            .collect::<Vec<_>>();
        let mut states = matching
            .iter()
            .map(|slot| slot.state.lock())
            .collect::<Vec<_>>();
        for state in &mut states {
            state.epoch += 1;
            state.current = None;
            state.previous = None;
            state.revision += 1;
            state.loaded = true;
            state.validated = false;
            state.validating = false;
            state.error = None;
        }
        for slot in &matching {
            slot.completed.notify_all();
        }
        let mut connection = self.store.write();
        let mut paths = repo::paths(&connection)?;
        paths.extend(slots.keys().cloned());
        let registered_roots = crate::library::repo::list_roots(&connection)?
            .into_iter()
            .map(PathBuf::from);
        paths.extend(
            registered_roots
                .filter(|root| directory.starts_with(root))
                .map(|root| (root, directory.clone())),
        );
        let transaction = connection.transaction()?;
        for (root, path) in paths {
            if path.starts_with(&directory) {
                // A tombstone prevents a stale completed root index from
                // reseeding this explicitly invalidated directory on restart.
                repo::store_snapshot(&transaction, &root, &path, "")?;
            }
        }
        transaction.commit()?;
        Ok(())
    }
}

mod deferred;
pub(crate) use deferred::PendingListing;

impl BrowseSnapshots {
    pub(crate) fn tag_warm_assets(
        &self,
        root: &Path,
        directory: &Path,
    ) -> Option<Arc<Vec<AssetSummary>>> {
        self.directory_slot(root, directory)
            .ok()?
            .state
            .lock()
            .current
            .as_ref()
            .and_then(|snapshot| snapshot.assets().cloned())
    }

    pub(crate) fn scan_tag_directory(
        &self,
        root: &Path,
        directory: &Path,
        roots_revision: u64,
        cancelled: &impl Fn() -> bool,
        checkpoint: &impl Fn(),
    ) -> Result<Option<TagDirectoryScan>, BrowseError> {
        use crate::files::{scan_assets_with_progress_and_cancel, scan_tag_children};
        let slot = self.directory_slot(root, directory)?;
        let (epoch, revision) = {
            let state = slot.state.lock();
            (state.epoch, state.revision)
        };
        checkpoint();
        if cancelled() {
            return Ok(None);
        }
        let original = directory.canonicalize()?;
        if original != directory || !original.starts_with(root) {
            return Err(crate::files::FsError::OutsideSessionRoot(original).into());
        }
        let assets = Arc::new(scan_assets_with_progress_and_cancel(
            directory,
            |_| checkpoint(),
            cancelled,
        )?);
        let children = scan_tag_children(directory, cancelled, checkpoint);
        let compact_child = match &children {
            Ok(entries) if !entries.has_files && assets.is_empty() => {
                match entries.children.as_slice() {
                    [child] => Some(child.as_path()),
                    _ => None,
                }
            }
            _ => None,
        };
        let json =
            serde_json::to_string(assets.as_ref()).map_err(crate::storage::StoreError::from)?;
        let _fence = slot.persistence_fence.lock();
        {
            let state = slot.state.lock();
            if (state.epoch, state.revision) != (epoch, revision) || cancelled() {
                return Ok(None);
            }
        }
        let mut db = self.store.write();
        let tx = db.transaction()?;
        if repo::tag_revisions(&tx)?.1 != roots_revision || cancelled() {
            return Ok(None);
        }
        repo::store_snapshot(&tx, root, directory, &json)?;
        repo::store_tag_compact_child(&tx, root, directory, compact_child)?;
        tx.commit()?;
        let mut state = slot.state.lock();
        state.previous = state
            .current
            .take()
            .filter(|old| old.assets().is_some())
            .map(|old| (state.revision, old));
        state.current = Some(Snapshot::shared(Arc::clone(&assets)));
        state.revision += 1;
        state.epoch += 1;
        state.loaded = true;
        state.validating = false;
        state.validated = true;
        state.validated_at = Some(Instant::now());
        state.error = None;
        state.persistence_error = None;
        slot.completed.notify_all();
        Ok(Some(TagDirectoryScan { assets, children }))
    }

    pub(crate) fn tag_scan_roots(&self) -> Result<(Vec<PathBuf>, u64), String> {
        let mut db = self.store.read();
        let tx = db.transaction().map_err(|error| error.to_string())?;
        let roots = crate::library::repo::list_roots(&tx).map_err(|error| error.to_string())?;
        let (_, revision) = repo::tag_revisions(&tx).map_err(|error| error.to_string())?;
        Ok((roots.into_iter().map(PathBuf::from).collect(), revision))
    }
}

pub(crate) struct TagDirectoryScan {
    pub assets: Arc<Vec<AssetSummary>>,
    pub children: Result<TagDirectoryEntries, FsError>,
}

impl BrowseSnapshots {
    /// A fully enumerated parent can disprove cached child membership. Skip
    /// separately registered roots, whose availability is checked independently.
    pub(crate) fn retire_missing_tag_branches(
        &self,
        root: &Path,
        directory: &Path,
        children: &[PathBuf],
        (roots, roots_revision): (&[PathBuf], u64),
        cancelled: &impl Fn() -> bool,
        checkpoint: &impl Fn(),
    ) -> Result<(), BrowseError> {
        use std::collections::HashSet;
        if cancelled() {
            return Ok(());
        }
        let child_of = |path: &Path| {
            let name = path.strip_prefix(directory).ok()?.components().next()?;
            Some(directory.join(name))
        };
        let mut candidates = {
            let connection = self.store.read();
            let mut candidates =
                crate::library::repo::index::indexed_children(&connection, root, directory)?
                    .into_iter()
                    .collect::<HashSet<_>>();
            candidates.extend(
                repo::descendant_snapshot_paths(&connection, root, directory)?
                    .iter()
                    .filter_map(|path| child_of(path)),
            );
            candidates
        };
        // Remove listed children once. Searching the entire listing for each
        // cached branch makes a wide, unchanged directory quadratic.
        for child in children {
            if candidates.is_empty() || cancelled() {
                return Ok(());
            }
            candidates.remove(child);
        }
        for branch in candidates {
            if cancelled() {
                return Ok(());
            }
            if roots
                .iter()
                .any(|registered| registered != root && registered.starts_with(&branch))
            {
                continue;
            }
            // Each missing branch can require a separate transaction. Yield
            // outside the snapshot fences, before observing the path again.
            checkpoint();
            if cancelled() {
                return Ok(());
            }
            if !std::fs::symlink_metadata(&branch)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            {
                continue;
            }
            let slots = self.directory_snapshots.slots.lock();
            let matching = slots
                .iter()
                .filter(|((stored_root, path), _)| stored_root == root && path.starts_with(&branch))
                .map(|(_, slot)| slot)
                .collect::<Vec<_>>();
            let _fences = matching
                .iter()
                .map(|slot| slot.persistence_fence.lock())
                .collect::<Vec<_>>();
            let mut connection = self.store.write();
            let transaction = connection.transaction()?;
            if repo::tag_revisions(&transaction)?.1 != roots_revision || cancelled() {
                return Ok(());
            }
            let stored = repo::descendant_snapshot_paths(&transaction, root, &branch)?;
            for path in std::iter::once(&branch).chain(&stored) {
                repo::store_snapshot(&transaction, root, path, "")?;
            }
            transaction.commit()?;
            for slot in &matching {
                let mut state = slot.state.lock();
                *state = SnapshotState {
                    epoch: state.epoch + 1,
                    revision: state.revision + 1,
                    loaded: true,
                    ..Default::default()
                };
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Library;
    use rusqlite::params;

    #[test]
    fn snapshot_policy_delegates_statements_to_owning_repositories() {
        let source = include_str!("snapshots.rs").replace("\r\n", "\n");
        let source = source.split("\n#[cfg(test)]\nmod tests {").next().unwrap();
        for verb in ["SELECT ", "INSERT INTO ", "UPDATE ", "DELETE FROM "] {
            assert!(
                !source.contains(verb),
                "snapshot SQL belongs in a feature repository: {verb}"
            );
        }
    }
    use std::{
        fs,
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        thread,
    };
    use tempfile::tempdir;

    #[test]
    fn tag_scan_retires_only_unlisted_missing_branches_outside_independent_roots() {
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let listed = root.join("photos");
        let missing = root.join("photos-old").join("nested");
        let reappeared = root.join("back");
        let independent = root.join("offline").join("registered");
        fs::create_dir_all(&independent).unwrap();
        fs::create_dir(&reappeared).unwrap();
        let library = Library::in_memory().unwrap();
        library.add_root(&root).unwrap();
        library.add_root(&independent).unwrap();
        let (roots, revision) = library.snapshots.tag_scan_roots().unwrap();
        fs::remove_dir(&independent).unwrap();
        fs::remove_dir(independent.parent().unwrap()).unwrap();
        for path in [&listed, &missing, &reappeared, &independent] {
            repo::store_snapshot(&library.write(), &root, path, "[]").unwrap();
        }

        // A listed child can disappear after enumeration. A child absent
        // from the listing can reappear before the filesystem check.
        library
            .snapshots
            .retire_missing_tag_branches(
                &root,
                &root,
                std::slice::from_ref(&listed),
                (&roots, revision),
                &|| false,
                &|| {},
            )
            .unwrap();
        let db = library.write();
        for path in [&listed, &reappeared, &independent] {
            assert!(repo::has_snapshot(&db, &root, path).unwrap());
        }
        for path in [missing.parent().unwrap(), &missing] {
            assert_eq!(
                repo::load_snapshot(&db, &root, path).unwrap().as_deref(),
                Some("")
            );
        }
    }

    #[test]
    fn tag_scan_yields_before_rechecking_each_missing_branch() {
        use std::cell::Cell;

        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let library = Library::in_memory().unwrap();
        library.add_root(&root).unwrap();
        let snapshots = &library.snapshots;
        let (roots, revision) = snapshots.tag_scan_roots().unwrap();
        let paths = [root.join("a"), root.join("b")];
        let slots = paths.each_ref().map(|path| {
            repo::store_snapshot(&library.write(), &root, path, "[]").unwrap();
            snapshots.directory_slot(&root, path).unwrap()
        });
        let writer = snapshots.store.shared_connection();
        let checks = Cell::new(0usize);
        let checkpoint = || {
            assert!(snapshots.directory_snapshots.slots.try_lock().is_some());
            assert!(
                slots
                    .iter()
                    .all(|slot| slot.persistence_fence.try_lock().is_some())
            );
            let remaining = {
                let db = writer.try_lock().unwrap();
                paths
                    .iter()
                    .filter(|path| repo::has_snapshot(&db, &root, path).unwrap())
                    .collect::<Vec<_>>()
            };
            assert_eq!(remaining.len() + checks.get(), paths.len());
            checks.set(checks.get() + 1);
            // Whichever sibling came first has already committed. The
            // other can return while a foreground read holds up this scan.
            if let [path] = remaining.as_slice() {
                fs::create_dir(path).unwrap();
            }
        };
        snapshots
            .retire_missing_tag_branches(
                &root,
                &root,
                &[],
                (&roots, revision),
                &|| false,
                &checkpoint,
            )
            .unwrap();
        assert_eq!(checks.get(), 2);
        for path in &paths {
            assert_eq!(
                repo::has_snapshot(&library.write(), &root, path).unwrap(),
                path.exists()
            );
        }
    }

    #[test]
    fn tag_scan_stops_matching_after_the_last_candidate_or_cancellation() {
        use std::cell::Cell;

        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let library = Library::in_memory().unwrap();
        library.add_root(&root).unwrap();
        let (roots, revision) = library.snapshots.tag_scan_roots().unwrap();
        let children: Vec<_> = (0..32).map(|i| root.join(i.to_string())).collect();
        let checks = Cell::new(0);
        let retire = |cancel_after| {
            checks.set(0);
            library
                .snapshots
                .retire_missing_tag_branches(
                    &root,
                    &root,
                    &children,
                    (&roots, revision),
                    &|| {
                        checks.set(checks.get() + 1);
                        checks.get() >= cancel_after
                    },
                    &|| panic!("no filesystem checks expected"),
                )
                .unwrap();
        };
        retire(usize::MAX);
        assert!(checks.get() < children.len());
        repo::store_snapshot(&library.write(), &root, &children[0], "[]").unwrap();
        retire(usize::MAX);
        assert!(checks.get() < children.len());
        let missing = root.join("missing");
        repo::store_snapshot(&library.write(), &root, &missing, "[]").unwrap();
        retire(5);
        assert_eq!(checks.get(), 5);
        assert!(repo::has_snapshot(&library.write(), &root, &missing).unwrap());
    }

    #[test]
    fn cold_listing_supplies_tree_and_index_without_a_second_enumeration() {
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let library = Library::in_memory().unwrap();
        let catalog = FsCatalog::default();
        let session = catalog.open_folder(&root).unwrap();
        fs::create_dir(root.join("album")).unwrap();
        fs::write(root.join("a.jpg"), b"photo").unwrap();
        let read = library
            .snapshots
            .browse_directory_revision(&root, &root, None, &catalog, false, |_| {})
            .unwrap();
        assert_eq!(read.snapshot.assets().unwrap().len(), 1);
        let children = catalog
            .scan_index_directories_cached(&root, || panic!("second enumeration"))
            .unwrap();
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].name, "album");
        catalog
            .set_directory_expanded(&session.id, &root, true)
            .unwrap();
        let tree = catalog.load_directory_children(&session.id, &root).unwrap();
        assert_eq!(tree.root.children.unwrap()[0].entry, children[0]);
        catalog.invalidate_directory(&root);
        // A memory hit is not proof of the current set of child directories.
        library
            .snapshots
            .browse_directory_revision(&root, &root, None, &catalog, false, |_| {})
            .unwrap();
        fs::create_dir(root.join("later")).unwrap();
        assert_eq!(
            catalog.list_directories(&session.id, None).unwrap().len(),
            2
        );
    }

    #[test]
    fn memory_snapshot_reads_do_not_wait_for_background_sqlite_persistence() {
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        fs::write(root.join("one.jpg"), "photo").unwrap();
        let library = Library::in_memory().unwrap();
        let slot = library.snapshots.directory_slot(&root, &root).unwrap();
        let assets = Arc::new(crate::files::scan_index_assets(&root).unwrap());
        let connection = library.write();
        library
            .snapshots
            .publish_directory(&root, &root, &slot, 0, assets)
            .unwrap();
        let mut persistence_is_waiting = false;
        for _ in 0..100 {
            if slot.persistence_fence.try_lock().is_none() {
                persistence_is_waiting = true;
                break;
            }
            thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(persistence_is_waiting);
        let (read_tx, read_rx) = mpsc::channel();
        thread::scope(|scope| {
            scope.spawn(|| {
                let read = library
                    .snapshots
                    .browse_directory(&root, &root, |_| {})
                    .unwrap();
                read_tx.send(read.source).unwrap();
            });
            assert_eq!(
                read_rx
                    .recv_timeout(std::time::Duration::from_secs(1))
                    .unwrap(),
                "memory"
            );
            drop(connection);
        });
    }

    #[test]
    fn background_persistence_failure_does_not_revoke_the_memory_snapshot() {
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        fs::write(root.join("one.jpg"), "photo").unwrap();
        let library = Library::in_memory().unwrap();
        library
            .write()
            .execute("DROP TABLE directory_snapshots", [])
            .unwrap();
        let slot = library.snapshots.directory_slot(&root, &root).unwrap();
        let assets = Arc::new(crate::files::scan_index_assets(&root).unwrap());
        let publish = library
            .snapshots
            .publish_directory(&root, &root, &slot, 0, assets.clone())
            .unwrap();
        assert!(publish.published);

        for _ in 0..100 {
            if slot.state.lock().persistence_error.is_some() {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(slot.state.lock().persistence_error.is_some());
        let read = library
            .snapshots
            .browse_directory(&root, &root, |_| {})
            .unwrap();
        assert!(Arc::ptr_eq(read.snapshot.assets().unwrap(), &assets));
        assert_eq!(read.source, "memory");
        assert!(read.error.is_none());
    }

    #[test]
    fn stale_queued_snapshot_cannot_revive_an_invalidated_record() {
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        fs::write(root.join("one.jpg"), "photo").unwrap();
        let library = Library::in_memory().unwrap();
        library
            .write()
            .execute(
                "INSERT INTO directory_snapshots(root_path,directory_path,assets_json) VALUES (?1,?2,'')",
                params![root.to_string_lossy(), root.to_string_lossy()],
            )
            .unwrap();
        let slot = library.snapshots.directory_slot(&root, &root).unwrap();
        let assets = Arc::new(crate::files::scan_index_assets(&root).unwrap());
        {
            let mut state = slot.state.lock();
            state.current = Some(Snapshot::shared(Arc::clone(&assets)));
            state.epoch = 2;
            state.revision = 2;
        }
        {
            let mut pending = slot.persistence.lock();
            pending.queued = true;
            pending.latest = Some(PersistenceItem {
                root: root.clone(),
                directory: root.clone(),
                epoch: 1,
                revision: 1,
                assets,
            });
        }

        persist_pending_snapshots(&library.snapshots.store.shared_connection(), &slot);

        let json: String = library
            .write()
            .query_row(
                "SELECT assets_json FROM directory_snapshots WHERE root_path=?1 AND directory_path=?2",
                params![root.to_string_lossy(), root.to_string_lossy()],
                |row| row.get("assets_json"),
            )
            .unwrap();
        assert!(json.is_empty());
    }

    #[test]
    fn newer_queued_snapshot_coalesces_and_is_restart_durable() {
        let cache = tempdir().unwrap();
        let volume = tempdir().unwrap();
        let root = volume.path().join("photos");
        fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let database = cache.path().join("library.sqlite");
        fs::write(root.join("one.jpg"), "one").unwrap();
        let first_assets = Arc::new(crate::files::scan_index_assets(&root).unwrap());
        fs::write(root.join("two.jpg"), "two").unwrap();
        let latest_assets = Arc::new(crate::files::scan_index_assets(&root).unwrap());
        let library = Library::open(&database).unwrap();
        let slot = library.snapshots.directory_slot(&root, &root).unwrap();
        let mut state = slot.state.lock();
        state.current = Some(Snapshot::shared(Arc::clone(&latest_assets)));
        state.loaded = true;
        state.validated = true;
        state.revision = 2;
        library
            .snapshots
            .directory_snapshots
            .enqueue(
                slot.clone(),
                PersistenceItem {
                    root: root.clone(),
                    directory: root.clone(),
                    epoch: 0,
                    revision: 1,
                    assets: first_assets,
                },
            )
            .unwrap();
        library
            .snapshots
            .directory_snapshots
            .enqueue(
                slot.clone(),
                PersistenceItem {
                    root: root.clone(),
                    directory: root.clone(),
                    epoch: 0,
                    revision: 2,
                    assets: latest_assets,
                },
            )
            .unwrap();
        drop(state);
        drop(library);

        fs::rename(&root, volume.path().join("offline")).unwrap();
        let cached = Library::open(&database)
            .unwrap()
            .snapshots
            .browse_directory(&root, &root, |_| panic!("must restore the queued snapshot"))
            .unwrap();
        assert_eq!(cached.snapshot.assets().unwrap().len(), 2);
        assert_eq!(cached.source, "snapshot");
    }

    #[test]
    fn completed_directory_survives_restart_without_a_root_index_or_volume() {
        let cache = tempdir().unwrap();
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let child = root.join("2026");
        fs::create_dir(&child).unwrap();
        fs::write(child.join("one.jpg"), "photo").unwrap();
        let database = cache.path().join("library.sqlite");
        let library = Library::open(&database).unwrap();
        library.add_root(&root).unwrap();
        let first = library
            .snapshots
            .browse_directory(&root, &child, |_| {})
            .unwrap();
        assert_eq!(first.source, "filesystem");
        assert!(library.root_needs_index(&root).unwrap());
        drop(library);
        fs::rename(&child, root.join("offline")).unwrap();
        let library = Library::open(&database).unwrap();
        let cached = library
            .snapshots
            .browse_directory(&root, &child, |_| panic!("must not scan the volume"))
            .unwrap();
        assert_eq!(
            cached.snapshot.assets().unwrap().as_ref(),
            first.snapshot.assets().unwrap().as_ref()
        );
        assert!(cached.needs_validation);
        assert!(
            library
                .snapshots
                .revalidate_directory(&root, &child, cached.epoch, |_| {})
                .is_err()
        );
        let retained = library
            .snapshots
            .browse_directory(&root, &child, |_| {})
            .unwrap();
        assert_eq!(retained.snapshot.assets().unwrap().len(), 1);
        assert!(retained.error.is_some());
        assert!(!retained.needs_validation);
    }

    #[test]
    fn empty_directory_is_a_complete_snapshot() {
        let cache = tempdir().unwrap();
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let database = cache.path().join("library.sqlite");
        Library::open(&database)
            .unwrap()
            .snapshots
            .browse_directory(&root, &root, |_| {})
            .unwrap();
        let library = Library::open(&database).unwrap();
        let read = library
            .snapshots
            .browse_directory(&root, &root, |_| panic!("empty is cached"))
            .unwrap();
        assert!(read.snapshot.assets().unwrap().is_empty());
        assert_eq!(read.source, "snapshot");
        assert_eq!(
            library
                .snapshots
                .revalidate_directory(&root, &root, read.epoch, |_| {})
                .unwrap(),
            Validation::Unchanged
        );
    }

    #[test]
    fn successful_validation_atomically_replaces_added_deleted_and_sidecar_state() {
        let cache = tempdir().unwrap();
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let database = cache.path().join("library.sqlite");
        fs::write(root.join("old.jpg"), "old").unwrap();
        Library::open(&database)
            .unwrap()
            .snapshots
            .browse_directory(&root, &root, |_| {})
            .unwrap();
        fs::remove_file(root.join("old.jpg")).unwrap();
        fs::write(root.join("new.jpg"), "new").unwrap();
        fs::write(root.join("new.xmp"), "sidecar").unwrap();
        let library = Library::open(&database).unwrap();
        let read = library
            .snapshots
            .browse_directory(&root, &root, |_| {})
            .unwrap();
        assert_eq!(read.snapshot.assets().unwrap()[0].name, "old.jpg");
        assert_eq!(
            library
                .snapshots
                .revalidate_directory(&root, &root, read.epoch, |_| {})
                .unwrap(),
            Validation::Updated
        );
        let updated = library
            .snapshots
            .browse_directory(&root, &root, |_| {})
            .unwrap();
        assert_eq!(updated.snapshot.assets().unwrap().len(), 1);
        assert_eq!(updated.snapshot.assets().unwrap()[0].name, "new.jpg");
        assert!(updated.snapshot.assets().unwrap()[0].has_sidecar);
        assert!(!updated.needs_validation);
    }

    #[test]
    fn concurrent_cold_requests_share_one_scan() {
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let library = Library::in_memory().unwrap();
        let scans = AtomicUsize::new(0);
        thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    library
                        .snapshots
                        .browse_directory(&root, &root, |progress| {
                            if !progress.reading_attributes && !progress.resolving {
                                scans.fetch_add(1, Ordering::Relaxed);
                            }
                        })
                        .unwrap()
                });
            }
        });
        assert_eq!(scans.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn refresh_fences_a_running_background_scan_without_blocking_foreground() {
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let library = Library::in_memory().unwrap();
        let first = library
            .snapshots
            .browse_directory(&root, &root, |_| {})
            .unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        thread::scope(|scope| {
            let library_ref = &library;
            let root_ref = &root;
            let background = scope.spawn(move || {
                let mut first_callback = true;
                library_ref
                    .snapshots
                    .revalidate_directory(root_ref, root_ref, first.epoch, |_| {
                        if first_callback {
                            first_callback = false;
                            entered_tx.send(()).unwrap();
                            resume_rx.recv().unwrap();
                        }
                    })
                    .unwrap()
            });
            entered_rx
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            library
                .snapshots
                .invalidate_directory_snapshots(&root)
                .unwrap();
            let _foreground = library.foreground.enter();
            library
                .snapshots
                .browse_directory(&root, &root, |_| {})
                .unwrap();
            drop(_foreground);
            resume_tx.send(()).unwrap();
            assert_eq!(background.join().unwrap(), Validation::Superseded);
        });
    }

    #[test]
    fn old_completed_index_can_seed_browsing_but_not_after_explicit_invalidation() {
        let cache = tempdir().unwrap();
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let database = cache.path().join("library.sqlite");
        fs::write(root.join("old.jpg"), "old").unwrap();
        let library = Library::open(&database).unwrap();
        library.add_root(&root).unwrap();
        library.index_root(&root).unwrap();
        let read = library
            .snapshots
            .browse_directory(&root, &root, |_| panic!("reuse existing index"))
            .unwrap();
        assert_eq!(read.snapshot.assets().unwrap().len(), 1);
        library
            .snapshots
            .invalidate_directory_snapshots(&root)
            .unwrap();
        drop(library);
        fs::remove_file(root.join("old.jpg")).unwrap();
        let read = Library::open(&database)
            .unwrap()
            .snapshots
            .browse_directory(&root, &root, |_| {})
            .unwrap();
        assert!(read.snapshot.assets().unwrap().is_empty());
        assert_eq!(read.source, "filesystem");
    }

    #[test]
    fn unbrowsed_destination_tombstone_blocks_index_seed_for_its_descendants() {
        let cache = tempdir().unwrap();
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let destination = root.join("destination");
        let nested = destination.join("nested");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("stale.jpg"), "old").unwrap();
        let database = cache.path().join("library.sqlite");
        let library = Library::open(&database).unwrap();
        library.add_root(&root).unwrap();
        library.index_root(&root).unwrap();

        fs::remove_file(nested.join("stale.jpg")).unwrap();
        fs::write(nested.join("current.jpg"), "new").unwrap();
        library
            .snapshots
            .invalidate_directory_snapshots(&destination)
            .unwrap();
        drop(library);

        let library = Library::open(&database).unwrap();
        let tombstone: String = library
            .write()
            .query_row(
                "SELECT assets_json FROM directory_snapshots
                 WHERE root_path=?1 AND directory_path=?2",
                params![root.to_string_lossy(), destination.to_string_lossy()],
                |row| row.get("assets_json"),
            )
            .unwrap();
        assert!(tombstone.is_empty());
        let read = library
            .snapshots
            .browse_directory(&root, &nested, |_| {})
            .unwrap();
        assert_eq!(read.source, "filesystem");
        assert_eq!(read.snapshot.assets().unwrap().len(), 1);
        assert_eq!(read.snapshot.assets().unwrap()[0].name, "current.jpg");
    }

    #[test]
    fn browse_cache_does_not_wait_for_an_index_generation() {
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let library = Library::in_memory().unwrap();
        library.add_root(&root).unwrap();
        let _index = library.index_gate.lock();
        assert!(
            library
                .snapshots
                .browse_directory(&root, &root, |_| {})
                .unwrap()
                .snapshot
                .assets()
                .unwrap()
                .is_empty()
        );
        assert!(library.root_needs_index(&root).unwrap());
    }

    #[test]
    fn cached_paths_cannot_escape_the_session_root() {
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let library = Library::in_memory().unwrap();
        assert!(
            library
                .snapshots
                .browse_directory(&root, &root.join("../outside"), |_| {})
                .is_err()
        );
        assert!(
            library
                .snapshots
                .browse_directory(&root, root.parent().unwrap(), |_| {})
                .is_err()
        );
    }

    #[test]
    fn removing_parent_root_preserves_child_root_snapshot() {
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let child = root.join("child");
        fs::create_dir(&child).unwrap();
        let library = Library::in_memory().unwrap();
        library.add_root(&root).unwrap();
        library.add_root(&child).unwrap();
        library
            .snapshots
            .browse_directory(&root, &child, |_| {})
            .unwrap();
        library
            .snapshots
            .browse_directory(&child, &child, |_| {})
            .unwrap();
        library.snapshots.invalidate_snapshot_root(&root).unwrap();
        library.remove_root(&root).unwrap();
        assert!(
            !library
                .snapshots
                .has_directory_snapshot(&root, &child)
                .unwrap()
        );
        assert!(
            library
                .snapshots
                .has_directory_snapshot(&child, &child)
                .unwrap()
        );
        assert_eq!(
            library
                .snapshots
                .browse_directory(&child, &child, |_| panic!("child remains cached"))
                .unwrap()
                .source,
            "memory"
        );
    }

    #[test]
    fn unfiltered_pages_reuse_one_order_across_sizes_and_directions() {
        use crate::browse::types::{AssetSort, SortDirection};
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        for (name, bytes) in [("A.jpg", 3), ("c.png", 2), ("b.jpg", 2)] {
            fs::write(root.join(name), vec![0; bytes]).unwrap();
        }
        let library = Library::in_memory().unwrap();
        let read = library
            .snapshots
            .browse_directory(&root, &root, |_| {})
            .unwrap();
        let snapshot = &read.snapshot;
        let order = || Arc::clone(snapshot.order.lock().as_ref().unwrap());
        let mut query = AssetQuery {
            page_size: Some(1),
            ..Default::default()
        };
        let first = snapshot.unfiltered_page(&query, 0).unwrap();
        assert_eq!(first.total, 3);
        assert_eq!(first.items[0].name, "A.jpg");
        let names = order();
        query.page_size = Some(2);
        query.direction = SortDirection::Descending;
        let page = snapshot
            .unfiltered_page(&query, first.next_cursor.unwrap())
            .unwrap();
        assert_eq!(page.items[0].name, "b.jpg");
        assert_eq!(page.items[1].name, "A.jpg");
        assert!(page.next_cursor.is_none());
        assert!(
            snapshot
                .unfiltered_page(&query, usize::MAX)
                .unwrap()
                .items
                .is_empty()
        );
        assert!(Arc::ptr_eq(&names, &order()));

        query.sort = AssetSort::Size;
        let page = snapshot.unfiltered_page(&query, 0).unwrap();
        assert_eq!(page.items[0].name, "A.jpg");
        assert_eq!(page.items[1].name, "c.png");
        let sizes = order();
        assert!(!Arc::ptr_eq(&names, &sizes));
        query.search = Some("b".into());
        assert!(snapshot.unfiltered_page(&query, 0).is_none());
        query.search = None;
        query.minimum_rating = Some(1);
        assert!(snapshot.unfiltered_page(&query, 0).is_none());
        assert!(Arc::ptr_eq(&sizes, &order()));
    }

    #[test]
    #[ignore = "set OXY_BROWSE_FIXTURE to a real photo directory and run in release mode"]
    fn measure_snapshot_paging() {
        let root = PathBuf::from(std::env::var_os("OXY_BROWSE_FIXTURE").unwrap())
            .canonicalize()
            .unwrap();
        let library = Library::in_memory().unwrap();
        let query = AssetQuery {
            page_size: Some(250),
            ..Default::default()
        };
        let start = Instant::now();
        let read = library
            .snapshots
            .browse_directory(&root, &root, |_| {})
            .unwrap();
        let scan = start.elapsed();
        let start = Instant::now();
        let first = read.snapshot.unfiltered_page(&query, 0).unwrap();
        let first_page = start.elapsed();
        let mut cursor = first.next_cursor;
        let mut count = first.items.len();
        let mut sample = 0;
        let mut uncached = Duration::ZERO;
        let mut cached = Duration::ZERO;
        let mut remaining = Duration::ZERO;
        while let Some(offset) = cursor {
            let start = Instant::now();
            let page = read.snapshot.unfiltered_page(&query, offset).unwrap();
            let elapsed = start.elapsed();
            remaining += elapsed;
            if sample < 20 {
                let start = Instant::now();
                let reference =
                    crate::files::page_assets(read.snapshot.assets().unwrap(), &query, offset);
                uncached += start.elapsed();
                cached += elapsed;
                sample += 1;
                assert_eq!(page.items, reference.items);
                assert_eq!(page.next_cursor, reference.next_cursor);
            }
            count += page.items.len();
            cursor = page.next_cursor;
        }
        assert_eq!(count, first.total);
        eprintln!(
            "assets={count} scan={scan:?} first_page={first_page:?} sample_pages={sample} uncached={uncached:?} cached={cached:?} all_following_pages={remaining:?}"
        );
    }

    #[test]
    fn paging_keeps_the_previous_snapshot_when_validation_inserts_an_earlier_file() {
        let cache = tempdir().unwrap();
        let volume = tempdir().unwrap();
        let root = volume.path().canonicalize().unwrap();
        let database = cache.path().join("library.sqlite");
        for name in ["b.jpg", "c.jpg"] {
            fs::write(root.join(name), "photo").unwrap();
        }
        Library::open(&database)
            .unwrap()
            .snapshots
            .browse_directory(&root, &root, |_| {})
            .unwrap();
        let library = Library::open(&database).unwrap();
        let original = library
            .snapshots
            .browse_directory(&root, &root, |_| {})
            .unwrap();
        let query = crate::browse::types::AssetQuery {
            page_size: Some(1),
            ..Default::default()
        };
        assert_eq!(
            original.snapshot.unfiltered_page(&query, 0).unwrap().items[0].name,
            "b.jpg"
        );
        fs::write(root.join("a.jpg"), "new").unwrap();
        library
            .snapshots
            .revalidate_directory(&root, &root, original.epoch, |_| {})
            .unwrap();
        let next = library
            .snapshots
            .browse_directory_revision(
                &root,
                &root,
                Some(original.revision),
                &FsCatalog::default(),
                false,
                |_| {},
            )
            .unwrap();
        assert!(Arc::ptr_eq(&original.snapshot, &next.snapshot));
        assert_eq!(
            next.snapshot.unfiltered_page(&query, 1).unwrap().items[0].name,
            "c.jpg"
        );
        let latest = library
            .snapshots
            .browse_directory(&root, &root, |_| {})
            .unwrap();
        assert_ne!(latest.revision, original.revision);
        assert!(!Arc::ptr_eq(&original.snapshot, &latest.snapshot));
        assert_eq!(
            latest.snapshot.unfiltered_page(&query, 0).unwrap().items[0].name,
            "a.jpg"
        );
        library
            .snapshots
            .invalidate_directory_snapshots(&root)
            .unwrap();
        assert!(matches!(
            library.snapshots.browse_directory_revision(
                &root,
                &root,
                Some(original.revision),
                &FsCatalog::default(),
                false,
                |_| {}
            ),
            Err(BrowseError::StaleDirectorySnapshot)
        ));
    }
}
