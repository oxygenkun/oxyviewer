//! Short-lived, memory-only directory membership for the first name pages.
use super::*;
use crate::files::ScanProgress;

// On APFS this corresponds to about 4k entries. Directory length is only
// a cost hint. The iterator alone determines membership and page totals.
pub(super) fn prefer_names(directory: &Path) -> bool {
    !cfg!(windows)
        && directory
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_dir() && metadata.len() >= 128 * 1024)
}

/// A scheduling hint only. Neither keep the listing alive nor wait for its
/// mutex under the index queue lock. The reader rechecks the current slot.
#[derive(Clone)]
pub(crate) struct PendingListing(std::sync::Weak<Slot>);

// The queue retains only its weak hint. Demand exists only while the worker
// has no runnable root and is actually waiting outside the migration gate.
struct IndexWait<'a> {
    directory: &'a AtomicUsize,
    any: &'a AtomicUsize,
}

impl Drop for IndexWait<'_> {
    fn drop(&mut self) {
        self.directory.fetch_sub(1, Ordering::Release);
        self.any.fetch_sub(1, Ordering::Release);
    }
}

impl PendingListing {
    pub(crate) fn still_pending(&self) -> bool {
        self.0.upgrade().is_some_and(|slot| {
            slot.state
                .try_lock()
                .is_none_or(|state| state.listing_pending())
        })
    }
}

impl SnapshotState {
    fn listing_pending(&self) -> bool {
        self.validating && self.current.as_ref().is_some_and(|s| s.names().is_some())
    }
}

impl BrowseSnapshots {
    pub(super) fn try_name_listing(
        &self,
        root: &Path,
        directory: &Path,
        slot: &Slot,
        epoch: u64,
        children: &mut ScanContext,
        report: &mut impl FnMut(ScanProgress),
    ) -> Result<DirectoryRead, BrowseError> {
        report(ScanProgress {
            resolving: true,
            ..Default::default()
        });
        let started = Instant::now();
        let resolved = directory.canonicalize()?;
        if !resolved.starts_with(root) {
            return Err(FsError::OutsideSessionRoot(resolved).into());
        }
        if resolved != directory {
            children.discard();
        }
        let resolve_ms = started.elapsed().as_millis() as u64;
        let names = NameListing::scan(
            directory,
            &resolved,
            |mut scan| {
                scan.resolve_ms = resolve_ms;
                report(scan);
            },
            || self.foreground.is_stopped(),
            children,
        )?;
        let snapshot = Arc::new(Snapshot {
            contents: Contents::Names(names),
            order: Mutex::default(),
        });
        let _fence = slot.persistence_fence.lock();
        let mut state = slot.state.lock();
        if state.epoch != epoch || state.current.is_some() {
            return Err(BrowseError::StaleDirectorySnapshot);
        }
        state.revision += 1;
        state.current = Some(Arc::clone(&snapshot));
        state.loaded = true;
        state.validating = true;
        state.validated = false;
        state.validated_at = None;
        state.error = None;
        Ok(DirectoryRead {
            snapshot,
            epoch,
            revision: state.revision,
            source: "filesystem",
            needs_validation: true,
            error: None,
            snapshot_serialize_ms: 0,
            snapshot_persist_ms: 0,
        })
    }

    fn existing_slot(&self, root: &Path, directory: &Path) -> Option<Arc<Slot>> {
        self.directory_snapshots
            .slots
            .lock()
            .get(&(root.to_owned(), directory.to_owned()))
            .cloned()
    }

    pub(crate) fn pending_listing(&self, root: &Path, directory: &Path) -> Option<PendingListing> {
        let slot = self.existing_slot(root, directory)?;
        slot.state
            .lock()
            .listing_pending()
            .then(|| PendingListing(Arc::downgrade(&slot)))
    }

    pub(crate) fn wait_for_listing(
        &self,
        root: &Path,
        directory: &Path,
        cancelled: impl Fn() -> bool,
    ) {
        let Some(slot) = self.existing_slot(root, directory) else {
            return;
        };
        self.wait_until_listed(&slot, cancelled);
    }

    pub(crate) fn wait_for_index_listing(
        &self,
        root: &Path,
        directory: &Path,
        cancelled: impl Fn() -> bool,
    ) {
        let Some(slot) = self.existing_slot(root, directory) else {
            return;
        };
        if cancelled() || self.foreground.is_stopped() || !slot.state.lock().listing_pending() {
            return;
        }
        let demand = IndexWait {
            directory: &slot.index_waiting,
            any: &self.directory_snapshots.index_waiting,
        };
        demand.directory.fetch_add(1, Ordering::Release);
        demand.any.fetch_add(1, Ordering::Release);
        self.wait_until_listed(&slot, cancelled);
    }

    fn wait_until_listed(&self, slot: &Slot, cancelled: impl Fn() -> bool) {
        while !cancelled() && !self.foreground.is_stopped() {
            let mut state = slot.state.lock();
            if !state.listing_pending() {
                break;
            }
            slot.completed
                .wait_for(&mut state, Duration::from_millis(30));
        }
    }

    // A quiet gap can admit several readers before they reach the single
    // scan lock. Recheck there so only the requested directory starts under
    // pressure. An earlier scan already in progress can finish in slices.
    pub(super) fn begin_validation(
        &self,
        until: &mut Option<Instant>,
        requested: Option<&AtomicUsize>,
    ) -> parking_lot::MutexGuard<'_, ()> {
        loop {
            if let Some(demand) = requested {
                self.admit_validation(until, demand, None);
            } else {
                self.foreground.wait_for_background();
            }
            let scan = self.directory_snapshots.background_scan.lock();
            if !self.foreground.is_busy()
                || self.foreground.is_stopped()
                || requested.is_some_and(|n| n.load(Ordering::Acquire) != 0)
            {
                return scan;
            }
        }
    }

    // Both cancellation predicates run under the foreground gate. They only
    // read atomics. Losing demand during a yield restores the ordinary idle
    // policy; a foreground query waiting for this scan always goes first.
    pub(super) fn admit_validation(
        &self,
        until: &mut Option<Instant>,
        demand: &AtomicUsize,
        foreground_waiting: Option<&AtomicUsize>,
    ) {
        let needed = || demand.load(Ordering::Acquire) != 0;
        let urgent = || foreground_waiting.is_some_and(|n| n.load(Ordering::Acquire) != 0);
        if needed() && until.is_some_and(|end| Instant::now() < end) {
            return;
        }
        *until = None;
        while !urgent() && self.foreground.is_busy() && !self.foreground.is_stopped() {
            if needed() {
                *until = self.foreground.admit_scan_slice(&|| !needed() || urgent());
                if until.is_some() {
                    break;
                }
            } else {
                self.foreground
                    .wait_for_background_or_cancel(&|| needed() || urgent());
            }
        }
    }

    pub(crate) fn listing_page(
        &self,
        root: &Path,
        directory: &Path,
        read: &DirectoryRead,
        query: &AssetQuery,
        offset: usize,
    ) -> Result<Page<AssetSummary>, BrowseError> {
        let slot = self.directory_slot(root, directory)?;
        let names = read
            .snapshot
            .names()
            .ok_or(BrowseError::StaleDirectorySnapshot)?;
        let page = names.page(query, offset, || self.foreground.is_stopped());
        let state = slot.state.lock();
        if state.epoch != read.epoch || state.revision != read.revision {
            return Err(BrowseError::StaleDirectorySnapshot);
        }
        drop(state);
        if page.is_err() && read.needs_validation {
            self.discard_listing(root, directory, read.epoch, read.revision);
        }
        Ok(page?)
    }

    // A failed first page or unscheduled completion must never leave a
    // provisional revision with background consumers waiting on it.
    pub(crate) fn discard_listing(&self, root: &Path, directory: &Path, epoch: u64, revision: u64) {
        let Ok(slot) = self.directory_slot(root, directory) else {
            return;
        };
        let mut state = slot.state.lock();
        if state.epoch == epoch
            && state.revision == revision
            && state.current.as_ref().is_some_and(|s| s.names().is_some())
        {
            state.current = None;
            state.epoch += 1;
            state.validating = false;
            slot.completed.notify_all();
        }
    }

    pub(in crate::browse) fn complete_listing(
        &self,
        root: &Path,
        directory: &Path,
        epoch: u64,
        revision: u64,
    ) -> Result<Validation, BrowseError> {
        let slot = self.directory_slot(root, directory)?;
        let mut admitted_until = None;
        let _background = self.begin_validation(&mut admitted_until, Some(&slot.index_waiting));
        let _scan = slot.scan.lock();
        {
            let state = slot.state.lock();
            if state.epoch != epoch {
                return Ok(Validation::Superseded);
            }
            if state.revision != revision {
                return Ok(Validation::Updated);
            }
            if state.current.as_ref().is_none_or(|s| s.names().is_none()) {
                return Ok(Validation::Unchanged);
            }
        }
        // Foreground filters may be blocked on this very scan. In that case
        // finish on their behalf instead of waiting for them to go idle.
        let result = self
            .scan_browse_directory(root, directory, &mut ScanContext::Background, |_| {
                self.admit_validation(
                    &mut admitted_until,
                    &self.directory_snapshots.index_waiting,
                    Some(&slot.foreground_waiting),
                );
            })
            .and_then(|assets| self.publish_directory(root, directory, &slot, epoch, assets));
        let mut state = slot.state.lock();
        if state.epoch != epoch {
            return Ok(Validation::Superseded);
        }
        if let Err(error) = result {
            state.validating = false;
            state.error = Some(error.to_string());
            slot.completed.notify_all();
            return Err(error);
        }
        Ok(if state.revision == revision {
            Validation::Unchanged
        } else {
            Validation::Updated
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Library;
    use std::fs;

    fn with_listing(test: impl FnOnce(&BrowseSnapshots, &Path, DirectoryRead)) {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        fs::write(root.join("a.jpg"), b"abc").unwrap();
        fs::write(root.join("b.jpg"), b"defg").unwrap();
        let library = Library::in_memory().unwrap();
        let snapshots = &library.snapshots;
        let read = snapshots.test_name_listing(&root);
        test(snapshots, &root, read);
    }

    impl BrowseSnapshots {
        pub(crate) fn test_name_listing(&self, root: &Path) -> DirectoryRead {
            let slot = self.directory_slot(root, root).unwrap();
            self.try_name_listing(
                root,
                root,
                &slot,
                0,
                &mut ScanContext::Background,
                &mut |_| {},
            )
            .unwrap()
        }

        pub(crate) fn complete_test_listing(&self, root: &Path, read: &DirectoryRead) {
            assert_eq!(
                self.complete_listing(root, root, read.epoch, read.revision)
                    .unwrap(),
                Validation::Unchanged
            );
        }
    }

    fn one() -> AssetQuery {
        AssetQuery {
            page_size: Some(1),
            ..Default::default()
        }
    }

    #[test]
    fn provisional_attributes_stay_in_memory_until_full_validation() {
        with_listing(|snapshots, root, read| {
            let first = snapshots
                .listing_page(root, root, &read, &one(), 0)
                .unwrap();
            assert_eq!(first.total, 2);
            assert_eq!(first.items[0].size_bytes, 3);
            assert!(read.snapshot.assets().is_none());
            assert!(
                repo::load_snapshot(&snapshots.store.read(), root, root)
                    .unwrap()
                    .is_none()
            );
            assert!(snapshots.tag_warm_assets(root, root).is_none());
            assert_eq!(
                snapshots
                    .complete_listing(root, root, read.epoch, read.revision)
                    .unwrap(),
                Validation::Unchanged
            );
            let next = snapshots
                .browse_directory_revision(
                    root,
                    root,
                    Some(read.revision),
                    &FsCatalog::default(),
                    true,
                    |_| panic!("rescanned"),
                )
                .unwrap();
            let page = next
                .snapshot
                .unfiltered_page(&one(), first.next_cursor.unwrap())
                .unwrap();
            assert_eq!(page.items[0].name, "b.jpg");
            assert_eq!(page.items[0].size_bytes, 4);
            assert!(Arc::ptr_eq(
                next.snapshot.assets().unwrap(),
                &snapshots.tag_warm_assets(root, root).unwrap()
            ));
            assert!(snapshots.shutdown(Duration::from_secs(2)));
            let json = repo::load_snapshot(&snapshots.store.read(), root, root)
                .unwrap()
                .unwrap();
            assert_eq!(
                serde_json::from_str::<Vec<AssetSummary>>(&json)
                    .unwrap()
                    .len(),
                2
            );
        });
    }

    #[test]
    fn changed_observation_rejects_pinned_pages_and_replaces_revision() {
        with_listing(|snapshots, root, read| {
            snapshots
                .listing_page(root, root, &read, &one(), 0)
                .unwrap();
            fs::write(root.join("a.jpg"), b"changed").unwrap();
            assert_eq!(
                snapshots
                    .complete_listing(root, root, read.epoch, read.revision)
                    .unwrap(),
                Validation::Updated
            );
            assert!(matches!(
                snapshots.listing_page(root, root, &read, &one(), 1),
                Err(BrowseError::StaleDirectorySnapshot)
            ));
            assert!(matches!(
                snapshots.browse_directory_revision(
                    root,
                    root,
                    Some(read.revision),
                    &FsCatalog::default(),
                    true,
                    |_| {}
                ),
                Err(BrowseError::StaleDirectorySnapshot)
            ));
        });
    }

    #[test]
    fn refresh_and_first_page_failure_release_waiters_without_publishing() {
        for refresh in [true, false] {
            with_listing(|snapshots, root, read| {
                if refresh {
                    snapshots.invalidate_directory_snapshots(root).unwrap();
                } else {
                    fs::remove_file(root.join("a.jpg")).unwrap();
                }
                assert!(
                    snapshots
                        .listing_page(root, root, &read, &one(), 0)
                        .is_err()
                );
                let start = Instant::now();
                snapshots
                    .wait_for_listing(root, root, || start.elapsed() >= Duration::from_secs(1));
                assert!(start.elapsed() < Duration::from_secs(1));
                assert_eq!(
                    snapshots
                        .complete_listing(root, root, read.epoch, read.revision)
                        .unwrap(),
                    Validation::Superseded
                );
                assert!(!snapshots.has_directory_snapshot(root, root).unwrap());
            });
        }
    }

    #[test]
    fn cancellation_does_not_require_another_snapshot_transition() {
        with_listing(|snapshots, root, _read| {
            let calls = AtomicUsize::new(0);
            snapshots.wait_for_listing(root, root, || calls.fetch_add(1, Ordering::Relaxed) == 1);
            assert_eq!(calls.load(Ordering::Relaxed), 2);
        });
    }

    #[test]
    fn cancelled_index_restores_idle_listing_admission() {
        with_listing(|snapshots, root, read| {
            let slot = snapshots.existing_slot(root, root).unwrap();
            let (done, completed) = mpsc::channel();
            std::thread::scope(|scope| {
                let _busy = snapshots.foreground.enter_continuation();
                scope.spawn(|| {
                    snapshots.complete_test_listing(root, &read);
                    done.send(()).unwrap();
                });
                // Cancel at the first checkpoint after the index starts waiting.
                snapshots.wait_for_index_listing(root, root, || {
                    slot.index_waiting.load(Ordering::Acquire) != 0
                });
                assert_eq!(slot.index_waiting.load(Ordering::Acquire), 0);
                assert_eq!(
                    snapshots
                        .directory_snapshots
                        .index_waiting
                        .load(Ordering::Acquire),
                    0
                );
                let delay = crate::jobs::ForegroundGate::QUIET_PERIOD + Duration::from_millis(80);
                assert_eq!(
                    completed.recv_timeout(delay),
                    Err(mpsc::RecvTimeoutError::Timeout)
                );
                let full = snapshots.browse_directory(root, root, |_| {}).unwrap();
                assert_eq!(full.snapshot.assets().unwrap().len(), 2);
                assert_eq!(full.revision, read.revision);
            });
        });
    }

    #[test]
    fn index_can_finish_a_listing_behind_an_in_flight_revalidation() {
        with_listing(|snapshots, root, read| {
            let other = root.join("other");
            fs::create_dir(&other).unwrap();
            let (entered, started) = mpsc::channel();
            let (resume, busy) = mpsc::channel();
            let timeout = Duration::from_secs(2);
            std::thread::scope(|scope| {
                scope.spawn(move || {
                    snapshots
                        .revalidate_directory(root, &other, 0, |progress| {
                            if progress.resolving {
                                entered.send(()).unwrap();
                                busy.recv_timeout(timeout).unwrap();
                            }
                        })
                        .unwrap();
                });
                started.recv_timeout(timeout).unwrap();
                let _busy = snapshots.foreground.enter_continuation();
                resume.send(()).unwrap();
                scope.spawn(|| snapshots.complete_test_listing(root, &read));
                let started = Instant::now();
                snapshots.wait_for_index_listing(root, root, || started.elapsed() >= timeout);
                assert!(snapshots.pending_listing(root, root).is_none());
                assert!(snapshots.tag_warm_assets(root, root).is_some());
            });
        });
    }

    #[test]
    fn foreground_full_query_can_finish_before_background_worker() {
        with_listing(|snapshots, root, read| {
            let full = {
                let _active = snapshots.foreground.enter();
                snapshots.browse_directory(root, root, |_| {}).unwrap()
            };
            assert_eq!(full.snapshot.assets().unwrap().len(), 2);
            assert_eq!(full.revision, read.revision);
            fs::remove_file(root.join("a.jpg")).unwrap();
            assert_eq!(
                snapshots
                    .complete_listing(root, root, read.epoch, read.revision)
                    .unwrap(),
                Validation::Unchanged
            );
        });
    }
}
