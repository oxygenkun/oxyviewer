//! Discovery publishes a complete directory tree and hands its exact visit
//! order to the asset stage. A reservation survives turns, while the migration
//! lock covers only the discovery pass or the current asset directory.
use super::*;
use crate::jobs::ForegroundGate;
use std::collections::VecDeque;

pub(in crate::library) enum ScanAdmission {
    UntilIdle,
    Background(Option<Instant>),
}

impl ScanAdmission {
    fn checkpoint(&mut self, foreground: &ForegroundGate, cancelled: &impl Fn() -> bool) {
        match self {
            Self::UntilIdle => foreground.wait_for_background_or_cancel(cancelled),
            Self::Background(until) => {
                if until.is_none_or(|end| Instant::now() >= end) {
                    *until = foreground.admit_scan_slice(cancelled);
                }
            }
        }
    }
}

pub(in crate::library) struct IndexReservation<'a> {
    library: &'a Library,
    root: PathBuf,
    invalidated: Arc<AtomicBool>,
}

impl IndexReservation<'_> {
    pub(super) fn invalidated(&self) -> bool {
        self.invalidated.load(AtomicOrdering::Acquire)
    }
}

impl Drop for IndexReservation<'_> {
    fn drop(&mut self) {
        self.library.indexing_roots.lock().remove(&self.root);
    }
}

pub(in crate::library) struct AssetPlan<'a> {
    reservation: IndexReservation<'a>,
    admission: ScanAdmission,
    scan_id: i64,
    index_started: Instant,
    directories: VecDeque<PathBuf>,
    stats: IndexStats,
    first_error: Option<Box<LibraryError>>,
    buffered: Option<BufferedDirectory>,
    pub(in crate::library) pending_listing: Option<crate::browse::snapshots::PendingListing>,
}

/// Exactly the summaries from the first read, even if the directory changes
/// while another root runs. The prefix advances only after a successful commit.
struct BufferedDirectory {
    assets: Arc<Vec<AssetSummary>>,
    committed: usize,
}

impl AssetPlan<'_> {
    pub(in crate::library) fn has_buffered_directory(&self) -> bool {
        self.buffered.is_some()
    }

    pub(in crate::library) fn wait_for_resume(&self, interrupted: impl Fn() -> bool) {
        let stop = || self.reservation.invalidated() || interrupted();
        let library = self.reservation.library;
        if let Some(directory) = self.directories.front() {
            library
                .snapshots
                .wait_for_listing(&self.reservation.root, directory, stop);
        } else {
            library.foreground.wait_for_background_or_cancel(&stop);
        }
    }

    pub(in crate::library) fn progress(&self) -> IndexProgress {
        let root = &self.reservation.root;
        IndexProgress {
            scan_id: self.scan_id,
            root_path: root.clone(),
            current_directory: self.directories.front().unwrap_or(root).clone(),
            pending_directory_count: self.directories.len(),
            asset_count: self.stats.asset_count,
            directory_count: self.stats.directory_count,
            stage: IndexStage::Assets,
        }
    }
}

pub(in crate::library) enum AssetStep {
    More,
    Complete(IndexStats),
    Cancelled,
    Rediscover,
}

impl Library {
    pub(in crate::library) fn lock_index(
        &self,
        cancelled: &impl Fn() -> bool,
    ) -> Option<MutexGuard<'_, ()>> {
        while !cancelled() && !self.foreground.is_stopped() {
            if let Some(guard) = self.index_gate.try_lock_for(Duration::from_millis(30)) {
                return Some(guard);
            }
        }
        None
    }

    pub(in crate::library) fn reserve_index(
        &self,
        root: &Path,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Option<IndexReservation<'_>>, LibraryError> {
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
        Ok(Some(IndexReservation {
            library: self,
            root,
            invalidated,
        }))
    }

    pub(in crate::library) fn discover_directories<'a>(
        &'a self,
        _gate: &MutexGuard<'_, ()>,
        reservation: IndexReservation<'a>,
        mut admission: ScanAdmission,
        mut report_progress: impl FnMut(IndexProgress),
        mut scan_directories: impl FnMut(
            &Path,
            &mut dyn FnMut(),
            &dyn Fn() -> bool,
        ) -> Result<Vec<DirectorySummary>, FsError>,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Option<AssetPlan<'a>>, LibraryError> {
        let root = reservation.root.as_path();
        let cancelled = || reservation.invalidated() || cancelled();
        let stopped = || cancelled() || self.foreground.is_stopped();
        let background = matches!(admission, ScanAdmission::Background(_));
        let mut checkpoint = || admission.checkpoint(&self.foreground, &cancelled);
        let index_started = Instant::now();
        let Some(scan_id) = self.begin_scan(root, &stopped)? else {
            return Ok(None);
        };
        let mut queue = DirectoryPriorityQueue::new(root.to_owned());
        let mut discovered_directories = VecDeque::new();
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
            checkpoint();
            if stopped() || !self.contains_root(root)? {
                return Ok(None);
            }
            let directories = match scan_directories(&directory, &mut checkpoint, &stopped) {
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
                        // The writer is free, but discovery still holds the
                        // migration gate. Only use bounded admission here.
                        if background && committed < children.len() {
                            checkpoint();
                            return !stopped();
                        }
                        true
                    },
                )?
            {
                return Ok(None);
            }
            directory_count += children.len();
            discovered_directories.push_back(directory);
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

        Ok(Some(AssetPlan {
            reservation,
            admission,
            scan_id,
            index_started,
            directories: discovered_directories,
            stats: IndexStats {
                asset_count: 0,
                directory_count,
            },
            first_error: None,
            buffered: None,
            pending_listing: None,
        }))
    }

    pub(in crate::library) fn index_asset_directory(
        &self,
        _gate: &MutexGuard<'_, ()>,
        plan: &mut AssetPlan<'_>,
        mut report_progress: impl FnMut(IndexProgress),
        mut checkpoint: impl FnMut() -> bool,
        cancelled: &impl Fn() -> bool,
    ) -> Result<AssetStep, LibraryError> {
        let root = plan.reservation.root.as_path();
        let cancelled = || plan.reservation.invalidated() || cancelled();
        let stopped = || cancelled() || self.foreground.is_stopped();
        if stopped() || !self.contains_root(root)? {
            return Ok(AssetStep::Cancelled);
        }
        // A folder migration can invalidate the tree between turns. Do not
        // resume an obsolete plan even if the root itself stayed registered.
        if !has_completed_directory_index(&self.read_connection(), &root.to_string_lossy())? {
            return Ok(AssetStep::Rediscover);
        }
        let progress = plan.progress();
        let Some(directory) = plan.directories.pop_front() else {
            // A deferred completion still needs the checks above. Never
            // enumerate or commit a directory a second time on resumption.
            return self.finish_or_defer_index(plan, &stopped);
        };
        let bounded =
            plan.buffered.is_some() || matches!(plan.admission, ScanAdmission::Background(_));
        let assets = if let Some(buffered) = plan.buffered.take() {
            // A stream of previews can keep extending the quiet period.
            // Admit one already enumerated slice without starting a new read.
            if !self
                .foreground
                .admit_background(ForegroundGate::QUIET_PERIOD, &cancelled)
            {
                return Ok(AssetStep::Cancelled);
            }
            Ok(buffered)
        } else {
            report_progress(progress.clone());
            checkpoint();
            plan.admission.checkpoint(&self.foreground, &cancelled);
            if matches!(plan.admission, ScanAdmission::Background(_)) {
                // A first name page can wait for quiet indefinitely. Keep the
                // same visit at the front and wait outside the migration gate.
                plan.pending_listing = self.snapshots.pending_listing(root, &directory);
                if plan.pending_listing.is_some() {
                    plan.directories.push_front(directory);
                    return Ok(AssetStep::More);
                }
            } else {
                self.snapshots.wait_for_listing(root, &directory, cancelled);
            }
            if stopped() {
                return Ok(AssetStep::Cancelled);
            }
            let listing = if let Some(assets) =
                self.snapshots
                    .validated_directory_assets(root, &directory, plan.index_started)
            {
                Ok(assets)
            } else {
                crate::files::scan_assets_with_progress_and_cancel(
                    &directory,
                    |_| {
                        checkpoint();
                        plan.admission.checkpoint(&self.foreground, &cancelled);
                    },
                    stopped,
                )
                .map(Arc::new)
            };
            listing.map(|assets| BufferedDirectory {
                assets,
                committed: 0,
            })
        };
        match assets {
            Ok(mut buffered) => {
                if stopped() {
                    return Ok(AssetStep::Cancelled);
                }
                let one_slice = bounded && self.foreground.is_busy();
                let Some(written) = self.write_asset_slices(
                    root,
                    &directory,
                    plan.scan_id,
                    &buffered.assets[buffered.committed..],
                    &stopped,
                    // Reuse the committed prefix on the next turn if browsing
                    // resumed during this slice, even with only one root.
                    || one_slice || checkpoint() || self.foreground.is_busy(),
                )?
                else {
                    return Ok(AssetStep::Cancelled);
                };
                buffered.committed += written;
                plan.stats.asset_count += written;
                if buffered.committed < buffered.assets.len() {
                    plan.directories.push_front(directory);
                    plan.buffered = Some(buffered);
                }
                report_progress(IndexProgress {
                    pending_directory_count: plan.directories.len(),
                    asset_count: plan.stats.asset_count,
                    ..progress
                });
            }
            Err(FsError::Cancelled) => return Ok(AssetStep::Cancelled),
            Err(source) => {
                let is_root = directory == root;
                let error = LibraryError::IndexDirectory {
                    path: directory,
                    source,
                };
                if is_root {
                    return Err(error);
                }
                plan.first_error.get_or_insert_with(|| Box::new(error));
            }
        }
        if stopped() {
            return Ok(AssetStep::Cancelled);
        }
        if !plan.directories.is_empty() {
            return Ok(AssetStep::More);
        }
        if let Some(error) = plan.first_error.take() {
            return Err(*error);
        }
        // A deferred plan keeps its scan reservation and counts only.
        plan.directories = VecDeque::new();
        if bounded && matches!(plan.admission, ScanAdmission::UntilIdle) {
            self.foreground.wait_for_background_or_cancel(&cancelled);
        }
        self.finish_or_defer_index(plan, &stopped)
    }

    fn finish_or_defer_index(
        &self,
        plan: &AssetPlan<'_>,
        stopped: &impl Fn() -> bool,
    ) -> Result<AssetStep, LibraryError> {
        // Reconciliation can touch unbounded old rows. Return the turn
        // before waiting, leaving the worker and migration gate available.
        if matches!(plan.admission, ScanAdmission::Background(_)) && self.foreground.is_busy() {
            return Ok(AssetStep::More);
        }
        if !self.finish_index(
            &plan.reservation.root,
            plan.scan_id,
            plan.stats.asset_count,
            plan.stats.directory_count,
            stopped,
        )? {
            return Ok(AssetStep::Cancelled);
        }
        Ok(AssetStep::Complete(plan.stats))
    }
}
