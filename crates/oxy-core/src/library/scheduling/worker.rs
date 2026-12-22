//! A single worker rotates roots at directory boundaries. Enumeration and
//! write checkpoints may run one pending discovery using the current migration
//! guard. This preserves the open scan and bounds resident asset data to one
//! directory even when several large roots are queued.
use super::*;
use crate::library::index::{AssetPlan, AssetStep};
use parking_lot::MutexGuard;

pub(super) struct Turn {
    root: PathBuf,
    pub(super) token: Arc<AtomicBool>,
    assets: bool,
}

impl LibraryIndexWork {
    fn activate(&mut self, active: Active) -> Turn {
        let turn = Turn {
            root: active.root.clone(),
            token: Arc::clone(&active.cancelled),
            assets: active.progress.is_some(),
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
        })
    }
}

impl LibraryIndexQueue {
    pub(super) fn next(&self) -> Option<Turn> {
        let mut work = self.work.lock();
        if let Some(ready) = work.ready.pop_front() {
            return Some(work.activate(ready));
        }
        if let Some(root) = work.pending.pop_front() {
            return Some(work.start_discovery(root));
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
        library.foreground.wait_for_background_or_cancel(&cancelled);
        let Some(reservation) = library.reserve_index(root, &cancelled)? else {
            return Ok(Outcome::Cancelled);
        };
        let Some(plan) = library.discover_directories(
            gate,
            reservation,
            |progress| self.queue.update_progress(progress),
            |directory| {
                self.queue
                    .files
                    .scan_index_directories_cached(directory, || {
                        library.foreground.wait_for_background_or_cancel(&cancelled);
                    })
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

    fn checkpoint(&mut self, gate: &MutexGuard<'_, ()>) {
        if self.app.is_stopping() {
            return;
        }
        let turn = {
            let mut work = self.queue.work.lock();
            if work
                .active
                .as_ref()
                .is_none_or(|a| a.cancelled.load(Ordering::Acquire))
            {
                return;
            }
            let Some(root) = work.pending.pop_front() else {
                return;
            };
            work.interrupted = work.active.take();
            work.start_discovery(root)
        };
        let result = self.discover(&turn, gate);
        self.finish(turn, result);
    }

    fn finish(&mut self, turn: Turn, result: Result<Outcome<'a>, LibraryError>) {
        let root = turn.root;
        let progress = {
            let mut work = self.queue.work.lock();
            let Some(active) = work.active.take() else {
                return;
            };
            work.active = work.interrupted.take();
            if turn.token.load(Ordering::Acquire) || self.app.is_stopping() {
                return;
            }
            match &result {
                Ok(Outcome::Ready(_)) => {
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
