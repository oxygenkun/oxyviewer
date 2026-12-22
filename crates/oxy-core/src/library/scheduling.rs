//! Serial background indexing. One queue entry per root, including at most
//! one replacement for an active generation invalidated by refresh.
mod search;

use crate::files::FsCatalog;
use crate::library::types::LibraryIndexUpdate;
use crate::library::{IndexProgress, IndexStage, IndexStats, Library, LibraryError};
use crate::resources::types::{DebugQueueItem, DebugQueueState};
use crate::{events::CoreEvent, runtime::CoreRuntime};
use parking_lot::Mutex;
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone)]
pub(crate) struct LibraryIndexQueue {
    library: Arc<Library>,
    files: Arc<FsCatalog>,
    work: Arc<Mutex<LibraryIndexWork>>,
}

#[derive(Default)]
struct LibraryIndexWork {
    running: bool,
    pending: VecDeque<PathBuf>,
    active: Option<Active>,
    failures: HashMap<PathBuf, Failure>,
}

struct Active {
    root: PathBuf,
    cancelled: Arc<AtomicBool>,
    progress: Option<IndexProgress>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Failure {
    scan_id: Option<i64>,
    message: String,
}

impl LibraryIndexQueue {
    pub fn new(library: Arc<Library>, files: Arc<FsCatalog>) -> Self {
        Self {
            library,
            files,
            work: Arc::default(),
        }
    }

    /// Fence the old writer before removing completion markers. A worker
    /// already committing holds the writer first, so invalidation wins last.
    pub(crate) fn refresh(&self, app: CoreRuntime, root: &Path) -> Result<(), LibraryError> {
        self.forget(root);
        self.library.invalidate_index(root)?;
        // Also supersede a concurrent open that joined between the fence and
        // the database invalidation. Pending work will read the new markers.
        self.enqueue(app, root.to_owned(), true);
        Ok(())
    }

    pub(crate) fn forget(&self, root: &Path) {
        let mut work = self.work.lock();
        work.pending.retain(|path| path != root);
        work.failures.remove(root);
        if let Some(active) = &work.active
            && active.root == root
        {
            active.cancelled.store(true, Ordering::Release);
        }
    }

    pub fn schedule(&self, app: CoreRuntime, root: PathBuf) {
        self.enqueue(app, root, false);
    }

    fn enqueue(&self, app: CoreRuntime, root: PathBuf, replace: bool) {
        if app.is_stopping() {
            return;
        }
        {
            let mut work = self.work.lock();
            if let Some(active) = &work.active
                && active.root == root
            {
                if replace {
                    active.cancelled.store(true, Ordering::Release);
                } else if !active.cancelled.load(Ordering::Acquire) {
                    return;
                }
            }
            if work.pending.contains(&root) {
                return;
            }
            work.failures.remove(&root);
            work.pending.push_back(root);
            if work.running {
                return;
            }
            work.running = true;
        }

        let queue = self.clone();
        let runtime = app.clone();
        if let Err(error) = app.spawn_named("oxy-library-index".into(), move || queue.run(&runtime))
        {
            let roots = {
                let mut work = self.work.lock();
                work.running = false;
                let roots = std::mem::take(&mut work.pending);
                for root in &roots {
                    work.failures.insert(
                        root.clone(),
                        Failure {
                            scan_id: None,
                            message: error.to_string(),
                        },
                    );
                }
                roots
            };
            for root in roots {
                publish_failure(&app, root, None);
            }
        }
    }

    fn next(&self) -> Option<(PathBuf, Arc<AtomicBool>)> {
        let mut work = self.work.lock();
        let Some(root) = work.pending.pop_front() else {
            work.running = false;
            return None;
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        work.active = Some(Active {
            root: root.clone(),
            cancelled: Arc::clone(&cancelled),
            progress: None,
        });
        Some((root, cancelled))
    }

    fn run(&self, app: &CoreRuntime) {
        while !app.is_stopping()
            && let Some((root, token)) = self.next()
        {
            let cancelled = || token.load(Ordering::Acquire) || app.is_stopping();
            let result = self.index(app, &root, &cancelled);
            let progress = {
                let mut work = self.work.lock();
                let progress = work.active.take().and_then(|active| active.progress);
                if cancelled() {
                    continue;
                }
                // An asset failure leaves the published directory generation usable.
                if let Err(error) = &result
                    && progress
                        .as_ref()
                        .is_none_or(|p| p.stage == IndexStage::Directories)
                {
                    work.failures.insert(
                        root.clone(),
                        Failure {
                            scan_id: progress.as_ref().map(|p| p.scan_id),
                            message: error.to_string(),
                        },
                    );
                }
                progress
            };
            match result {
                Ok(Some(stats)) => {
                    let _ = app.publish(CoreEvent::LibraryIndexed(LibraryIndexUpdate {
                        root_path: root,
                        asset_count: stats.asset_count,
                        directory_count: stats.directory_count,
                    }));
                }
                Ok(None) => {}
                Err(error) => {
                    eprintln!("library indexing failed for {}: {error}", root.display());
                    publish_failure(app, root, progress.as_ref());
                }
            }
        }
    }

    fn index(
        &self,
        app: &CoreRuntime,
        root: &Path,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Option<IndexStats>, LibraryError> {
        if let Some(stats) = self.library.completed_index_stats(root)? {
            return Ok(Some(stats));
        }
        if !self.library.contains_root(root)? {
            return Ok(None);
        }
        self.library
            .foreground
            .wait_for_background_or_cancel(cancelled);
        if cancelled() {
            return Ok(None);
        }
        let mut directory_event_sent = false;
        self.library
            .index_root_with_progress_and_directory_scan_cancellable(
                root,
                |progress| {
                    if progress.stage == IndexStage::Assets && !directory_event_sent && !cancelled()
                    {
                        directory_event_sent = true;
                        let _ =
                            app.publish(CoreEvent::LibraryDirectoriesIndexed(LibraryIndexUpdate {
                                root_path: progress.root_path.clone(),
                                asset_count: progress.asset_count,
                                directory_count: progress.directory_count,
                            }));
                    }
                    self.update_progress(progress);
                },
                |directory| {
                    self.files.scan_index_directories_cached(directory, || {
                        self.library
                            .foreground
                            .wait_for_background_or_cancel(cancelled);
                    })
                },
                cancelled,
            )
    }

    fn update_progress(&self, progress: IndexProgress) {
        if let Some(active) = &mut self.work.lock().active {
            active.progress = Some(progress);
        }
    }

    pub fn debug_snapshot(&self) -> Option<DebugQueueState> {
        let work = self.work.try_lock()?;
        Some(DebugQueueState {
            name: "libraryIndex".into(),
            concurrency: 1,
            pending: work
                .pending
                .iter()
                .map(|root| library_index_debug_item(root, None))
                .collect(),
            active: work.active.as_ref().map_or_default(|active| {
                vec![library_index_debug_item(
                    &active.root,
                    active.progress.as_ref(),
                )]
            }),
        })
    }
}

fn publish_failure(app: &CoreRuntime, root: PathBuf, progress: Option<&IndexProgress>) {
    let _ = app.publish(CoreEvent::LibraryDirectoryIndexFailed(LibraryIndexUpdate {
        root_path: root,
        asset_count: progress.map_or(0, |p| p.asset_count),
        directory_count: progress.map_or(0, |p| p.directory_count),
    }));
}

fn library_index_debug_item(root: &Path, progress: Option<&IndexProgress>) -> DebugQueueItem {
    DebugQueueItem {
        key: root.to_string_lossy().into_owned(),
        path: Some(progress.map_or_else(
            || root.to_owned(),
            |progress| progress.current_directory.clone(),
        )),
        root_path: Some(root.to_owned()),
        stage: progress.map_or_else(
            || "waiting".into(),
            |progress| match progress.stage {
                IndexStage::Directories => "discoveringDirectories".into(),
                IndexStage::Assets => "indexingAssets".into(),
            },
        ),
        priority: "background".into(),
        rank: None,
        consumers: 1,
        pending_count: progress.map(|progress| progress.pending_directory_count),
        asset_count: progress.map(|progress| progress.asset_count),
        directory_count: progress.map(|progress| progress.directory_count),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browse::types::DirectorySearchStatus;
    use std::{fs, time::Duration};
    use tempfile::tempdir;

    #[test]
    fn committed_ancestors_are_searchable_and_refresh_during_assets_restarts_once() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let target = root.join("first/second/needle");
        fs::create_dir_all(&target).unwrap();
        let library = Arc::new(Library::in_memory().unwrap());
        library.add_root(&root).unwrap();
        let queue = LibraryIndexQueue::new(Arc::clone(&library), Arc::new(FsCatalog::default()));
        let (runtime, events) = CoreRuntime::channel();

        // Drive the same progress callback synchronously to pause the worker
        // at precise commit boundaries, without a timing-dependent UI race.
        queue.work.lock().running = true;
        queue.schedule(runtime.clone(), root.clone());
        let (_, token) = queue.next().unwrap();
        let mut saw_partial = false;
        let mut refreshed = false;
        let result = library
            .index_root_with_progress_and_directory_scan_cancellable(
                &root,
                |progress| {
                    let stage = progress.stage;
                    queue.update_progress(progress);
                    let page = queue.search(&root, "needle").unwrap();
                    if stage == IndexStage::Directories && !page.matches.is_empty() {
                        assert_eq!(page.status, DirectorySearchStatus::Indexing);
                        assert_eq!(page.matches[0].directory.path, target);
                        assert_eq!(page.matches[0].ancestors.len(), 2);
                        saw_partial = true;
                    }
                    if stage == IndexStage::Assets && !refreshed {
                        assert_eq!(page.status, DirectorySearchStatus::Complete);
                        fs::rename(&target, root.join("replacement")).unwrap();
                        for _ in 0..3 {
                            queue.refresh(runtime.clone(), &root).unwrap();
                        }
                        let waiting = queue.search(&root, "needle").unwrap();
                        assert_eq!(waiting.status, DirectorySearchStatus::Indexing);
                        assert!(waiting.matches.is_empty());
                        refreshed = true;
                    }
                },
                crate::files::scan_index_directories,
                || token.load(Ordering::Acquire),
            )
            .unwrap();
        assert!(saw_partial && refreshed && result.is_none());
        assert_eq!(queue.work.lock().pending.len(), 1);
        queue.run(&runtime);
        let page = queue.search(&root, "replacement").unwrap();
        assert_eq!(page.status, DirectorySearchStatus::Complete);
        assert_eq!(page.matches.len(), 1);
        assert!(queue.search(&root, "needle").unwrap().matches.is_empty());
        assert_eq!(
            events
                .try_iter()
                .filter(|e| matches!(e, CoreEvent::LibraryIndexed(_)))
                .count(),
            1
        );
        assert!(!queue.work.lock().running);
    }

    #[test]
    fn unavailable_root_reports_failure_and_recovers_on_refresh() {
        let tmp = tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("photos");
        let offline = root.with_file_name("offline");
        fs::create_dir_all(root.join("child")).unwrap();
        let library = Arc::new(Library::in_memory().unwrap());
        library.add_root(&root).unwrap();
        let queue = LibraryIndexQueue::new(library, Arc::new(FsCatalog::default()));
        let (runtime, events) = CoreRuntime::channel();
        fs::rename(&root, &offline).unwrap();
        queue.schedule(runtime.clone(), root.clone());
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)),
            Ok(CoreEvent::LibraryDirectoryIndexFailed(_))
        ));
        let page = queue.search(&root, "child").unwrap();
        assert_eq!(page.status, DirectorySearchStatus::Failed);
        assert!(page.error.unwrap().contains("photos"));
        fs::rename(&offline, &root).unwrap();
        queue.refresh(runtime.clone(), &root).unwrap();
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)),
            Ok(CoreEvent::LibraryDirectoriesIndexed(_))
        ));
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)),
            Ok(CoreEvent::LibraryIndexed(_))
        ));
        let page = queue.search(&root, "child").unwrap();
        assert_eq!(page.status, DirectorySearchStatus::Complete);
        assert_eq!(page.matches.len(), 1);
        // Re-importing a ready root still needs a terminal update.
        queue.schedule(runtime.clone(), root);
        assert!(
            matches!(events.recv_timeout(Duration::from_secs(3)), Ok(CoreEvent::LibraryIndexed(update)) if update.directory_count == 1)
        );
        assert!(runtime.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn library_index_snapshot_exposes_pending_and_active_progress() {
        let state = tempdir().unwrap();
        let root = tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let library = Arc::new(Library::open(&state.path().join("library.sqlite")).unwrap());
        let queue = LibraryIndexQueue::new(library, Arc::new(FsCatalog::default()));
        queue.work.lock().pending.push_back(root.clone());

        let pending = queue.debug_snapshot().unwrap();
        assert_eq!(pending.name, "libraryIndex");
        assert_eq!(pending.pending[0].root_path.as_ref(), Some(&root));
        assert_eq!(pending.pending[0].stage, "waiting");

        let current_directory = root.join("current");
        queue.next().unwrap();
        queue.update_progress(IndexProgress {
            scan_id: 1,
            root_path: root.clone(),
            current_directory: current_directory.clone(),
            pending_directory_count: 12,
            asset_count: 345,
            directory_count: 67,
            stage: IndexStage::Directories,
        });

        let active = queue.debug_snapshot().unwrap();
        assert!(active.pending.is_empty());
        assert_eq!(active.active[0].path.as_ref(), Some(&current_directory));
        assert_eq!(active.active[0].root_path.as_ref(), Some(&root));
        assert_eq!(active.active[0].pending_count, Some(12));
        assert_eq!(active.active[0].asset_count, Some(345));
        assert_eq!(active.active[0].directory_count, Some(67));
        assert_eq!(active.active[0].stage, "discoveringDirectories");
    }
}
