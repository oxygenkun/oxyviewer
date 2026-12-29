//! One worker discovers roots between enumeration or write batches. Competing
//! asset plans rotate after each commit, with at most two partially written
//! directory listings retained across all roots.
use super::*;
use crate::browse::snapshots::PendingListing;
use crate::library::index::{AssetPlan, AssetStep, ScanAdmission};
use parking_lot::MutexGuard;

const MAX_BUFFERED_DIRECTORIES: usize = 2;

pub(super) struct Turn {
    root: PathBuf,
    pub(super) token: Arc<AtomicBool>,
    assets: bool,
    deferred: bool,
}

impl Active {
    fn runnable(&self, busy: bool) -> bool {
        if self.cancelled.load(Ordering::Acquire) {
            return true;
        }
        if self
            .pending_listing
            .as_ref()
            .is_some_and(PendingListing::still_pending)
        {
            return false;
        }
        !busy
            || self
                .progress
                .as_ref()
                .is_some_and(|p| p.pending_directory_count > 0)
    }
}

impl LibraryIndexWork {
    // Allow one discovery beyond the two listing slots. Count the writer
    // inside a checkpoint, but ignore plans parked for idle cleanup.
    fn has_discovery_slot(&self) -> bool {
        self.active
            .iter()
            .chain(&self.ready)
            .filter(|plan| plan.runnable(true))
            .nth(MAX_BUFFERED_DIRECTORIES)
            .is_none()
    }

    fn next_assets(&mut self, busy: bool) -> Option<Active> {
        // Busy buffered writes skip the inline discovery checkpoint. Offer
        // one separate turn, consumed even if discovery fails or is cancelled.
        if std::mem::take(&mut self.after_buffered_write)
            && busy
            && !self.pending.is_empty()
            && self.has_discovery_slot()
        {
            return None;
        }
        // A third listing waits until one of the two existing readers has
        // drained. Within each eligible set, preserve FIFO order.
        if self.ready.len() > MAX_BUFFERED_DIRECTORIES
            && self.ready.iter().filter(|item| item.buffered).count() >= MAX_BUFFERED_DIRECTORIES
        {
            let next = self.ready.iter().position(|item| item.buffered)?;
            return self.ready.remove(next);
        }
        // Skip provisional listings and, while busy, deferred cleanup.
        let next = self.ready.iter().position(|item| item.runnable(busy))?;
        self.ready.remove(next)
    }

    fn activate(&mut self, active: Active) -> Turn {
        let turn = Turn {
            root: active.root.clone(),
            token: Arc::clone(&active.cancelled),
            assets: active.progress.is_some(),
            deferred: false,
        };
        self.active = Some(active);
        turn
    }

    fn start_discovery(&mut self, root: PathBuf) -> Turn {
        // A refresh may replace a cancelled plan before it reaches the front.
        self.ready.retain(|queued| queued.root != root);
        self.activate(Active {
            root,
            cancelled: Arc::new(AtomicBool::new(false)),
            progress: None,
            buffered: false,
            pending_listing: None,
        })
    }
}

impl LibraryIndexQueue {
    pub(super) fn next(&self) -> Option<Turn> {
        let busy = self.library.foreground.is_busy();
        let mut work = self.work.lock();
        if let Some(ready) = work.next_assets(busy) {
            return Some(work.activate(ready));
        }
        if let Some(root) = work.pending.pop_front() {
            return Some(work.start_discovery(root));
        }
        // A foreground query can finish validation before the next quiet period.
        let deferred = work
            .ready
            .iter()
            .position(|a| a.pending_listing.is_some())
            .unwrap_or(0);
        if let Some(ready) = work.ready.remove(deferred) {
            // Only deferred plans remain. Arm under the same lock as
            // enqueue so a new root cannot miss the wakeup.
            self.interrupt_wait.store(false, Ordering::Release);
            let mut turn = work.activate(ready);
            turn.deferred = true;
            return Some(turn);
        }
        work.running = false;
        None
    }

    pub(super) fn run(&self, app: &CoreRuntime) {
        let mut worker = Worker {
            queue: self,
            app,
            plans: HashMap::new(),
        };
        while !app.is_stopping() {
            let Some(turn) = self.next() else { return };
            worker.run_turn(turn);
        }
        // Shutdown cannot leave resumable metadata without its owning worker.
        *self.work.lock() = LibraryIndexWork::default();
    }
}

struct Worker<'a> {
    queue: &'a LibraryIndexQueue,
    app: &'a CoreRuntime,
    plans: HashMap<PathBuf, AssetPlan<'a>>,
}

enum Outcome<'a> {
    Ready(AssetPlan<'a>),
    Complete(IndexStats),
    Cancelled,
    Rediscover,
}

impl<'a> Worker<'a> {
    fn run_turn(&mut self, turn: Turn) {
        let queue = self.queue;
        let cancelled = || turn.token.load(Ordering::Acquire) || self.app.is_stopping();
        if turn.deferred
            && let Some(plan) = self.plans.get(&turn.root)
        {
            // A foreground filter may complete a different parked root.
            // Check its weak hint at the existing cancellation checkpoints.
            let interrupted = || {
                queue.interrupt_wait.load(Ordering::Acquire)
                    || (plan.pending_listing.is_some()
                        && self.plans.iter().any(|(root, other)| {
                            root != &turn.root
                                && other
                                    .pending_listing
                                    .as_ref()
                                    .is_some_and(|wait| !wait.still_pending())
                        }))
            };
            plan.wait_for_resume(|| cancelled() || interrupted());
            // Let runnable roots proceed without readmitting the stalled scan.
            if plan.pending_listing.is_some()
                && interrupted()
                && let Some(plan) = self.plans.remove(&turn.root)
            {
                self.finish(turn, Ok(Outcome::Ready(plan)));
                return;
            }
        }
        let Some(gate) = queue.library.lock_index(&cancelled) else {
            self.plans.remove(&turn.root);
            self.finish(turn, Ok(Outcome::Cancelled));
            return;
        };
        let result = if turn.assets {
            self.assets(&turn, &gate)
        } else {
            self.discover(&turn, &gate)
        };
        self.finish(turn, result);
    }

    fn discover(
        &mut self,
        turn: &Turn,
        gate: &MutexGuard<'_, ()>,
    ) -> Result<Outcome<'a>, LibraryError> {
        let root = &turn.root;
        self.plans.remove(root);
        let library = &self.queue.library;
        let cancelled = || turn.token.load(Ordering::Acquire) || self.app.is_stopping();
        if let Some(stats) = library.completed_index_stats(root)? {
            return Ok(Outcome::Complete(stats));
        }
        if !library.contains_root(root)? {
            return Ok(Outcome::Cancelled);
        }
        let admission = ScanAdmission::Background(library.foreground.admit_scan_slice(&cancelled));
        let Some(reservation) = library.reserve_index(root, &cancelled)? else {
            return Ok(Outcome::Cancelled);
        };
        let Some(plan) = library.discover_directories(
            gate,
            reservation,
            admission,
            |progress| self.queue.update_progress(progress),
            |directory, checkpoint, stopped| {
                self.queue
                    .files
                    .scan_index_directories_cached_cancellable(directory, checkpoint, stopped)
            },
            &cancelled,
        )?
        else {
            return Ok(Outcome::Cancelled);
        };
        let progress = plan.progress();
        let update = LibraryIndexUpdate {
            root_path: progress.root_path.clone(),
            asset_count: progress.asset_count,
            directory_count: progress.directory_count,
        };
        self.queue.update_progress(progress);
        if !cancelled() {
            let _ = self
                .app
                .publish(CoreEvent::LibraryDirectoriesIndexed(update));
        }
        Ok(Outcome::Ready(plan))
    }

    fn assets(
        &mut self,
        turn: &Turn,
        gate: &MutexGuard<'_, ()>,
    ) -> Result<Outcome<'a>, LibraryError> {
        let Some(mut plan) = self.plans.remove(&turn.root) else {
            return Ok(Outcome::Cancelled);
        };
        let queue = self.queue;
        let app = self.app;
        let step = queue.library.index_asset_directory(
            gate,
            &mut plan,
            |progress| queue.update_progress(progress),
            || self.checkpoint(gate),
            &|| turn.token.load(Ordering::Acquire) || app.is_stopping(),
        )?;
        Ok(match step {
            AssetStep::More => Outcome::Ready(plan),
            AssetStep::Cancelled => Outcome::Cancelled,
            AssetStep::Rediscover => Outcome::Rediscover,
            AssetStep::Complete(stats) => Outcome::Complete(stats),
        })
    }

    /// A true result lets the current writer yield after the committed
    /// prefix. The normal single-root path samples the queue just once.
    fn checkpoint(&mut self, gate: &MutexGuard<'_, ()>) -> bool {
        if self.app.is_stopping() {
            return false;
        }
        let busy = self.queue.library.foreground.is_busy();
        let turn = {
            let mut work = self.queue.work.lock();
            if work
                .active
                .as_ref()
                .is_none_or(|a| a.cancelled.load(Ordering::Acquire))
            {
                return false;
            }
            if busy && !work.pending.is_empty() && !work.has_discovery_slot() {
                return true;
            }
            let Some(root) = work.pending.pop_front() else {
                return !work.ready.is_empty();
            };
            work.interrupted = work.active.take();
            work.start_discovery(root)
        };
        let result = self.discover(&turn, gate);
        self.finish(turn, result);
        !self.queue.work.lock().ready.is_empty()
    }

    fn finish(&mut self, turn: Turn, result: Result<Outcome<'a>, LibraryError>) {
        let root = turn.root;
        let progress = {
            let mut work = self.queue.work.lock();
            let Some(mut active) = work.active.take() else {
                return;
            };
            work.active = work.interrupted.take();
            if turn.token.load(Ordering::Acquire) || self.app.is_stopping() {
                return;
            }
            match &result {
                Ok(Outcome::Ready(plan)) => {
                    active.buffered = plan.has_buffered_directory();
                    active.pending_listing = plan.pending_listing.clone();
                    work.after_buffered_write = active.buffered;
                    work.ready.push_back(active);
                    None
                }
                Ok(Outcome::Rediscover) => {
                    work.pending.push_back(root.clone());
                    None
                }
                Err(error) => {
                    // A failed asset pass leaves the published directory tree usable.
                    if !turn.assets {
                        work.failures.insert(
                            root.clone(),
                            Failure {
                                scan_id: active.progress.as_ref().map(|p| p.scan_id),
                                message: error.to_string(),
                            },
                        );
                    }
                    active.progress
                }
                _ => None,
            }
        };
        match result {
            Ok(Outcome::Ready(plan)) => {
                self.plans.insert(root, plan);
            }
            Ok(Outcome::Complete(stats)) => {
                let _ = self
                    .app
                    .publish(CoreEvent::LibraryIndexed(LibraryIndexUpdate {
                        root_path: root,
                        asset_count: stats.asset_count,
                        directory_count: stats.directory_count,
                    }));
            }
            Ok(Outcome::Cancelled | Outcome::Rediscover) => {}
            Err(error) => {
                eprintln!("library indexing failed for {}: {error}", root.display());
                publish_failure(self.app, root, progress.as_ref());
            }
        }
    }
}

#[cfg(test)]
mod tests;
