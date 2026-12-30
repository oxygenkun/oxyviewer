//! Preview lanes, scheduling, consumer cancellation and invalidation.
//! Admission and worker execution share the state guarded by each lane's mutex.
//! Projection validation and publication run outside that mutex.
mod admission;
mod projection;
pub(crate) mod trace;
mod worker;

use super::{projections::ResourceProjections, service::FullPurpose};
use crate::jobs::{
    CancellationToken, CoalescingPriorityQueue, EffectiveScheduleChange, OmittedIntentPolicy,
    QueuePlacement, SchedulePosition, ScopedIntentScheduler,
};
use crate::library::Library;
use crate::resources::cache::CacheManager;
use crate::resources::types::{
    DebugQueueItem, DebugQueueState, ImageProjection, OmittedScheduleAction, PreviewOmittedPolicy,
    PreviewScheduleIntent, SchedulePlacement,
};
use crate::runtime::CoreRuntime;
use oxy_media::types::{PreviewPriority, RenderLevel};
use projection::ProjectionSourceRevision;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, Sender},
    },
    time::{Duration, Instant},
};

const MAX_RETAINED_THUMBNAILS: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RequestKey {
    source_revision: ProjectionSourceRevision,
    generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PreviewScheduleKey {
    pub path: PathBuf,
    pub level: RenderLevel,
}

struct WorkRequest {
    source_revision: ProjectionSourceRevision,
    valid_at: u64,
    waiters: Vec<Waiter>,
    cancellation: CancellationToken,
    started_tier: u16,
}

impl WorkRequest {
    fn requested_position(&self) -> SchedulePosition {
        self.waiters
            .iter()
            .map(|waiter| waiter.position)
            .max()
            .unwrap_or_else(|| schedule_position(PreviewPriority::Preload, u32::MAX))
    }

    // A selected Full can join after dispatch. Only calls that have not
    // started can use a later promotion without restarting the producer.
    fn media_position(&self, dispatched: SchedulePosition) -> SchedulePosition {
        if self.source_revision.level == RenderLevel::Full {
            dispatched.max(self.requested_position())
        } else {
            dispatched
        }
    }

    fn take_waiters_for_restart(&mut self, priority: PreviewPriority) -> Option<Vec<Waiter>> {
        if self.cancellation.is_cancelled()
            || (self.source_revision.level != RenderLevel::Full
                && priority == PreviewPriority::Loupe
                && self.started_tier > 0)
        {
            self.cancellation.cancel();
            Some(std::mem::take(&mut self.waiters))
        } else {
            None
        }
    }

    fn remove_waiter(&mut self, request_id: &str, retain_unobserved: bool) -> bool {
        let previous_len = self.waiters.len();
        self.waiters.retain(|waiter| waiter.id != request_id);
        let removed = self.waiters.len() != previous_len;
        if removed && self.waiters.is_empty() && !retain_unobserved {
            self.cancellation.cancel();
        }
        removed
    }
}

struct Waiter {
    id: String,
    position: SchedulePosition,
    sender: Sender<Result<ImageProjection, String>>,
    interim_delivered: bool,
}

struct SessionWork {
    id: String,
    path: PathBuf,
    cancellation: CancellationToken,
    run: Box<dyn FnOnce(CancellationToken) + Send>,
}

#[derive(Clone)]
pub struct PreviewRequest {
    pub selection: Option<u64>,
    pub request_id: String,
    pub path: PathBuf,
    pub preview_dir: PathBuf,
    pub level: RenderLevel,
    pub priority: PreviewPriority,
    pub rank: u32,
}

/// Only a subscriber joining existing work or a cache hit needs a replay.
/// A new producer announces its initial projection before waking a worker.
pub(super) type PreviewSubscription = (
    Option<ImageProjection>,
    Receiver<Result<ImageProjection, String>>,
);

/// A selected native client may consume a cold TIFF in its Full worker.
/// A live projection or a producer with subscribers takes precedence.
pub(super) struct TiffRequest {
    pub revision: String,
    pub generation: u64,
    pub action: TiffAction,
}

pub(super) enum TiffAction {
    TryStrip(Box<dyn FnOnce(oxy_media::SourceRevision, CancellationToken) + Send>),
    ResumeArtifact(CancellationToken),
}

pub struct PreviewIdentity {
    pub path: PathBuf,
    pub level: RenderLevel,
}

#[derive(Default)]
struct WorkState {
    stopping: bool,
    admission_locks: HashMap<(PathBuf, RenderLevel), Arc<Mutex<()>>>,
    admitting: HashSet<String>,
    selected_path: Option<PathBuf>,
    selection_epoch: u64,
    sessions: VecDeque<SessionWork>,
    active_sessions: HashMap<String, (PathBuf, CancellationToken)>,
    pending: CoalescingPriorityQueue<RequestKey, WorkRequest, SchedulePosition>,
    pending_keys: HashMap<PreviewScheduleKey, HashSet<RequestKey>>,
    active: HashMap<RequestKey, Arc<Mutex<WorkRequest>>>,
    schedule: ScopedIntentScheduler<PreviewScheduleKey, String>,
    active_directory: Option<crate::resources::MediaScope>,
    cancelled_before_admission: VecDeque<(String, Instant)>,
}

impl WorkState {
    fn stop(&mut self) {
        self.stopping = true;
        for session in self.sessions.drain(..) {
            session.cancellation.cancel();
        }
        for (_, cancellation) in self.active_sessions.values() {
            cancellation.cancel();
        }
        for (_, mut request, _) in self.pending.remove_if(|_, _| true) {
            request.cancellation.cancel();
            for waiter in request.waiters.drain(..) {
                let _ = waiter
                    .sender
                    .send(Err("application is shutting down".into()));
            }
        }
        self.pending_keys.clear();
        for request in self.active.values() {
            let mut request = request
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            request.cancellation.cancel();
            for waiter in request.waiters.drain(..) {
                let _ = waiter
                    .sender
                    .send(Err("application is shutting down".into()));
            }
        }
        self.schedule = ScopedIntentScheduler::default();
    }

    fn accepts_directory(&self, path: &std::path::Path, cross_folder: bool) -> bool {
        cross_folder
            || self
                .active_directory
                .as_ref()
                .is_none_or(|directory| directory.contains(path))
    }

    fn selection(&self) -> Option<u64> {
        self.selected_path.as_ref().map(|_| self.selection_epoch)
    }

    fn select_full(&mut self, path: &std::path::Path) -> u64 {
        if self.selected_path.as_deref() != Some(path) {
            self.selection_epoch += 1;
            self.selected_path = Some(path.to_owned());
            self.cancel_full_work();
        }
        self.selection_epoch
    }

    fn cancel_full_work(&mut self) {
        for session in self.sessions.drain(..) {
            session.cancellation.cancel();
        }
        for (_, cancellation) in self.active_sessions.values() {
            cancellation.cancel();
        }
        let removed = self.pending.remove_if(|_, _| true);
        self.pending_keys.clear();
        let mut released = Vec::new();
        for (_, request, _) in removed {
            request.cancellation.cancel();
            for waiter in request.waiters {
                let _ = waiter.sender.send(Err("full selection changed".into()));
                released.push(waiter.id);
            }
        }
        for request in self.active.values() {
            let mut request = request
                .lock()
                .expect("active preview request lock poisoned");
            request.cancellation.cancel();
            for waiter in std::mem::take(&mut request.waiters) {
                let _ = waiter.sender.send(Err("full selection changed".into()));
                released.push(waiter.id);
            }
        }
        for id in released {
            self.schedule.release_scope(&id);
        }
    }

    fn check_selection(&self, selection: Option<u64>) -> Result<(), String> {
        if self.stopping {
            return Err("application is shutting down".into());
        }
        if let Some(epoch) = selection
            && self.selection() != Some(epoch)
        {
            return Err("full selection changed before admission".into());
        }
        Ok(())
    }

    fn remember_early_cancellation(&mut self, request_id: &str) {
        self.expire_early_cancellations();
        // Commands may still be observing source metadata when cancellation
        // arrives. Bound these short tombstones; request IDs are unique UUIDs.
        if self.cancelled_before_admission.len() == 1024 {
            self.cancelled_before_admission.pop_front();
        }
        self.cancelled_before_admission
            .push_back((request_id.to_owned(), Instant::now()));
    }

    fn expire_early_cancellations(&mut self) {
        while self
            .cancelled_before_admission
            .front()
            .is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(120))
        {
            self.cancelled_before_admission.pop_front();
        }
    }

    fn take_early_cancellation(&mut self, request_id: &str) -> bool {
        self.expire_early_cancellations();
        let Some(index) = self
            .cancelled_before_admission
            .iter()
            .position(|(id, _)| id == request_id)
        else {
            return false;
        };
        self.cancelled_before_admission.remove(index);
        true
    }

    fn apply_schedule_changes(
        &mut self,
        changes: Vec<EffectiveScheduleChange<PreviewScheduleKey>>,
    ) {
        for change in changes {
            let Some(request_keys) = self.pending_keys.get(&change.key).cloned() else {
                continue;
            };
            for request_key in request_keys {
                self.pending
                    .apply_schedule_if_present(&request_key, |request| {
                        change
                            .position
                            .unwrap_or_else(|| request.requested_position())
                    });
            }
        }
    }

    fn cancel_active_waiter(
        &mut self,
        identity: &PreviewScheduleKey,
        request_id: &str,
        retention_limit: usize,
        generation: u64,
    ) -> bool {
        let same_directory = self
            .active_directory
            .as_ref()
            .is_some_and(|directory| directory.contains(&identity.path));
        let mut retained = self
            .active
            .values()
            .filter(|request| {
                let request = request
                    .lock()
                    .expect("active preview request lock poisoned");
                request.source_revision.level == RenderLevel::Thumbnail
                    && request.waiters.is_empty()
                    && !request.cancellation.is_cancelled()
            })
            .count();
        let mut changed = false;
        for (key, request) in &self.active {
            if key.source_revision.path != identity.path
                || key.source_revision.level != identity.level
            {
                continue;
            }
            let mut request = request
                .lock()
                .expect("active preview request lock poisoned");
            let retain = same_directory
                && identity.level == RenderLevel::Thumbnail
                && key.generation == generation
                && retained < retention_limit;
            let removed = request.remove_waiter(request_id, retain);
            if removed && request.waiters.is_empty() && !request.cancellation.is_cancelled() {
                retained += 1;
            }
            changed |= removed;
        }
        changed
    }
}

#[derive(Clone)]
pub struct PreviewQueue {
    thumbnail: RenderQueue,
    loupe: RenderQueue,
}

impl PreviewQueue {
    pub(super) fn request_tiff(
        &self,
        app: &CoreRuntime,
        request: PreviewRequest,
        session: TiffRequest,
    ) -> Result<Option<PreviewSubscription>, String> {
        self.loupe.admit(app, request, false, Some(session))
    }

    /// HEIF tile delivery uses exactly the same bounded full workers as file
    /// artifacts. The session token also reaches subprocess/native decode work.
    pub fn enqueue_full_session(
        &self,
        id: String,
        path: PathBuf,
        epoch: u64,
        run: impl FnOnce(CancellationToken) + Send + 'static,
    ) -> Result<(), String> {
        let mut work = self
            .loupe
            .work
            .0
            .lock()
            .expect("preview queue lock poisoned");
        work.check_selection(Some(epoch))?;
        if work.take_early_cancellation(&id) {
            return Err("full request cancelled before admission".into());
        }
        self.loupe.enqueue_session(work, id, path, Box::new(run));
        Ok(())
    }
    /// Runs at command admission, before any blocking source/cache observation.
    pub fn select_full(&self, path: &std::path::Path) -> u64 {
        let epoch = self
            .loupe
            .work
            .0
            .lock()
            .expect("preview queue lock poisoned")
            .select_full(path);
        self.loupe.work.1.notify_all();
        epoch
    }

    /// Background full work belongs to the current selection, without changing it.
    pub fn full_request_selection(
        &self,
        path: &std::path::Path,
        purpose: FullPurpose,
    ) -> Result<u64, String> {
        if purpose == FullPurpose::Selected {
            return Ok(self.select_full(path));
        }
        let work = self
            .loupe
            .work
            .0
            .lock()
            .expect("preview queue lock poisoned");
        work.check_selection(None)?;
        work.selection()
            .ok_or_else(|| "background full request requires an active selection".into())
    }

    pub(crate) fn cached_full_projection(
        &self,
        path: &std::path::Path,
        dir: &std::path::Path,
        kind: oxy_media::types::AssetKind,
    ) -> Result<Option<ImageProjection>, String> {
        let source = ProjectionSourceRevision::observe(path, dir, kind, RenderLevel::Full)?;
        self.loupe
            .cached_projection(&(path.to_owned(), RenderLevel::Full), &source)
    }

    pub(crate) fn loupe_generation(&self) -> u64 {
        self.loupe.request_generation.load(Ordering::Relaxed)
    }

    pub(crate) fn full_selection_current(&self, epoch: u64, generation: u64) -> bool {
        self.loupe_generation() == generation
            && self
                .loupe
                .work
                .0
                .lock()
                .expect("preview queue lock poisoned")
                .check_selection(Some(epoch))
                .is_ok()
    }

    pub fn check_full_selection(&self, epoch: u64, request_id: &str) -> Result<(), String> {
        let mut work = self
            .loupe
            .work
            .0
            .lock()
            .expect("preview queue lock poisoned");
        work.check_selection(Some(epoch))?;
        if work.take_early_cancellation(request_id) {
            return Err("full request cancelled before admission".into());
        }
        Ok(())
    }

    pub(crate) fn new(
        app: CoreRuntime,
        library: Arc<Library>,
        persistent: Arc<ResourceProjections>,
        cache: Arc<CacheManager>,
    ) -> Self {
        Self {
            thumbnail: RenderQueue::new(
                app.clone(),
                library.clone(),
                persistent.clone(),
                cache.clone(),
                RenderLevel::Thumbnail,
            ),
            loupe: RenderQueue::new(app, library, persistent, cache, RenderLevel::Full),
        }
    }

    fn queue(&self, level: RenderLevel) -> &RenderQueue {
        if level == RenderLevel::Full {
            &self.loupe
        } else {
            &self.thumbnail
        }
    }

    pub(super) fn continue_loupe_read(&self) -> crate::jobs::ForegroundGuard<'_> {
        self.loupe.library.foreground.enter_continuation()
    }

    pub fn request(
        &self,
        app: &CoreRuntime,
        request: PreviewRequest,
    ) -> Result<PreviewSubscription, String> {
        self.queue(request.level).request(app, request)
    }

    /// Explicit history browsing may span folders. It shares bounded workers,
    /// source validation, generations, leases and per-consumer cancellation.
    pub fn request_history(
        &self,
        app: &CoreRuntime,
        request: PreviewRequest,
    ) -> Result<PreviewSubscription, String> {
        self.queue(request.level).request_scoped(app, request, true)
    }

    pub fn cached_heif_full_projection(
        &self,
        path: &std::path::Path,
        preview_dir: &std::path::Path,
        display_sharpening: bool,
    ) -> Result<Option<ImageProjection>, String> {
        self.loupe
            .cached_heif_full_projection(path, preview_dir, display_sharpening)
    }

    pub fn cancel_request(&self, identity: PreviewIdentity, request_id: &str) -> bool {
        self.queue(identity.level)
            .cancel_request(identity, request_id)
    }

    pub fn reconcile_schedule(
        &self,
        scope_id: String,
        epoch: u64,
        intents: Vec<PreviewScheduleIntent>,
        omitted: PreviewOmittedPolicy,
    ) -> Result<bool, String> {
        let (full, thumbnails) = intents
            .into_iter()
            .partition(|intent: &PreviewScheduleIntent| intent.level == RenderLevel::Full);
        let thumbnail =
            self.thumbnail
                .reconcile_schedule(scope_id.clone(), epoch, thumbnails, omitted)?;
        let loupe = self
            .loupe
            .reconcile_schedule(scope_id, epoch, full, omitted)?;
        Ok(thumbnail || loupe)
    }

    pub fn upsert_schedule(
        &self,
        scope_id: String,
        epoch: u64,
        key: PreviewScheduleKey,
        priority: PreviewPriority,
        placement: SchedulePlacement,
    ) -> bool {
        self.queue(key.level)
            .upsert_schedule(scope_id, epoch, key, priority, placement)
    }

    pub fn release_schedule(&self, scope_id: &str, epoch: u64, key: &PreviewScheduleKey) -> bool {
        self.queue(key.level).release_schedule(scope_id, epoch, key)
    }

    /// Apply promotions and demotions atomically without touching the Full
    /// queue. Keep the original FIFO order within each viewport tier.
    pub(super) fn replace_thumbnail_priorities(
        &self,
        scope: &str,
        priorities: impl Iterator<Item = (PathBuf, PreviewPriority)>,
    ) {
        let intents = priorities
            .map(|(path, priority)| {
                (
                    PreviewScheduleKey {
                        path,
                        level: RenderLevel::Thumbnail,
                    },
                    schedule_position(priority, 0),
                )
            })
            .collect();
        self.thumbnail.reconcile_positions(
            scope.to_owned(),
            0,
            intents,
            OmittedIntentPolicy::Release,
        );
    }

    pub(crate) fn clear_pending_outside_directory(
        &self,
        directory: &crate::resources::MediaScope,
    ) -> usize {
        self.thumbnail.clear_pending_outside_directory(directory)
            + self.loupe.clear_pending_outside_directory(directory)
    }

    pub fn invalidate_directory(&self, directory: &std::path::Path) {
        self.thumbnail.invalidate_directory(directory);
        self.loupe.invalidate_directory(directory);
    }

    pub fn invalidate_preview(&self, path: &std::path::Path, requested_level: RenderLevel) {
        let queue = self.queue(requested_level);
        // Fence admissions already doing I/O; keep thumbnails and other decoded
        // resources. Persisted records carry the regeneration source identity.
        queue.request_generation.fetch_add(1, Ordering::Relaxed);
        let matches = |candidate: &std::path::Path, level: RenderLevel| {
            level == requested_level && path == candidate
        };
        {
            let work = queue.work.0.lock().expect("preview queue lock poisoned");
            for (key, request, _) in work.pending.entries() {
                if matches(&key.source_revision.path, key.source_revision.level) {
                    request.cancellation.cancel();
                }
            }
            for (key, request) in &work.active {
                if matches(&key.source_revision.path, key.source_revision.level) {
                    request
                        .lock()
                        .expect("active preview request lock poisoned")
                        .cancellation
                        .cancel();
                }
            }
        }
        queue
            .projections
            .write()
            .expect("image projection lock poisoned")
            .retain(|(candidate, level), _| !matches(candidate, *level));
    }

    pub fn invalidate_all(&self) {
        if let Err(error) = self.thumbnail.persistent.invalidate_image_projections() {
            eprintln!("failed to invalidate persisted image projections: {error}");
        }
        self.thumbnail.invalidate_all();
        self.loupe.invalidate_all();
    }

    pub fn debug_snapshot(&self) -> [Option<DebugQueueState>; 2] {
        [self.loupe.debug_snapshot(), self.thumbnail.debug_snapshot()]
    }
}

#[derive(Clone)]
struct RenderQueue {
    work: Arc<(Mutex<WorkState>, Condvar)>,
    lane: RenderLevel,
    projections: Arc<RwLock<HashMap<(PathBuf, RenderLevel), ImageProjection>>>,
    library: Arc<Library>,
    persistent: Arc<ResourceProjections>,
    cache: Arc<CacheManager>,
    request_generation: Arc<AtomicU64>,
}

impl RenderQueue {
    fn new(
        app: CoreRuntime,
        library: Arc<Library>,
        persistent: Arc<ResourceProjections>,
        cache: Arc<CacheManager>,
        lane: RenderLevel,
    ) -> Self {
        let queue = Self {
            work: Arc::new((Mutex::new(WorkState::default()), Condvar::new())),
            lane,
            projections: Arc::new(RwLock::new(HashMap::new())),
            library,
            persistent,
            cache,
            request_generation: Arc::new(AtomicU64::new(0)),
        };
        let stop_work = Arc::clone(&queue.work);
        app.on_stop(move || {
            let mut work = stop_work
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            work.stop();
            stop_work.1.notify_all();
        });
        for worker_index in 0..queue.worker_count() {
            queue.spawn_worker(app.clone(), worker_index);
        }
        queue
    }

    pub fn cancel_request(&self, identity: PreviewIdentity, request_id: &str) -> bool {
        let schedule_key = PreviewScheduleKey {
            path: identity.path,
            level: identity.level,
        };
        let mut work = self.work.0.lock().expect("preview queue lock poisoned");
        let changes = work.schedule.release_scope(&request_id.to_owned());
        let mut changed = !changes.is_empty();
        work.sessions.retain(|session| {
            if session.id != request_id {
                return true;
            }
            session.cancellation.cancel();
            changed = true;
            false
        });
        if let Some((_, cancellation)) = work.active_sessions.get(request_id) {
            cancellation.cancel();
            changed = true;
        }
        work.apply_schedule_changes(changes);
        let remaining_position = work.schedule.effective_position(&schedule_key);

        let pending_keys = work
            .pending_keys
            .get(&schedule_key)
            .cloned()
            .unwrap_or_default();
        for key in pending_keys {
            // A late cancellation can refer to an earlier request for this path.
            // Updating the replacement would move it behind its FIFO peers.
            let Some(request) = work.pending.get(&key) else {
                continue;
            };
            if !request.waiters.iter().any(|waiter| waiter.id == request_id) {
                continue;
            }
            let mut remove_key = false;
            changed |= work.pending.update_or_remove_if_present(&key, |request| {
                request.waiters.retain(|waiter| waiter.id != request_id);
                remove_key = request.waiters.is_empty();
                (!remove_key)
                    .then(|| remaining_position.unwrap_or_else(|| request.requested_position()))
            });
            if remove_key && let Some(keys) = work.pending_keys.get_mut(&schedule_key) {
                keys.remove(&key);
                if keys.is_empty() {
                    work.pending_keys.remove(&schedule_key);
                }
            }
        }

        // Only work already taken by a worker may finish without observers.
        // Leave capacity for the new viewport, including on a single-core host.
        let retention_limit = self
            .worker_count()
            .saturating_sub(1)
            .min(MAX_RETAINED_THUMBNAILS);
        changed |= work.cancel_active_waiter(
            &schedule_key,
            request_id,
            retention_limit,
            self.request_generation.load(Ordering::Relaxed),
        );
        if !changed || work.admitting.contains(request_id) {
            work.remember_early_cancellation(request_id);
        }
        drop(work);
        self.work.1.notify_all();
        // Removing one subscriber need not cancel a shared producer. A
        // no-op can also leave an early cancellation for a racing admission.
        if identity.level != RenderLevel::Thumbnail {
            trace::record(|| {
                format!(
                    "event=cancel_request id={} changed={changed}",
                    trace::id(request_id)
                )
            });
        }
        changed
    }

    pub fn reconcile_schedule(
        &self,
        scope_id: String,
        epoch: u64,
        intents: Vec<PreviewScheduleIntent>,
        omitted: PreviewOmittedPolicy,
    ) -> Result<bool, String> {
        let intents = intents
            .into_iter()
            .map(|intent| {
                (
                    PreviewScheduleKey {
                        path: intent.path,
                        level: intent.level,
                    },
                    schedule_position(intent.priority, intent.rank),
                )
            })
            .collect::<Vec<_>>();
        let omitted = omitted_policy(omitted)?;
        Ok(self.reconcile_positions(scope_id, epoch, intents, omitted))
    }

    fn reconcile_positions(
        &self,
        scope_id: String,
        epoch: u64,
        intents: Vec<(PreviewScheduleKey, SchedulePosition)>,
        omitted: OmittedIntentPolicy,
    ) -> bool {
        let mut work = self.work.0.lock().expect("preview queue lock poisoned");
        let Some(changes) = work.schedule.reconcile(scope_id, epoch, intents, omitted) else {
            return false;
        };
        work.apply_schedule_changes(changes);
        true
    }

    pub fn upsert_schedule(
        &self,
        scope_id: String,
        epoch: u64,
        key: PreviewScheduleKey,
        priority: PreviewPriority,
        placement: SchedulePlacement,
    ) -> bool {
        let tier = schedule_position(priority, 0).tier;
        let placement = runtime_placement(placement);
        let mut work = self.work.0.lock().expect("preview queue lock poisoned");
        let Some(changes) = work.schedule.upsert(scope_id, epoch, key, tier, placement) else {
            return false;
        };
        work.apply_schedule_changes(changes);
        true
    }

    pub fn release_schedule(&self, scope_id: &str, epoch: u64, key: &PreviewScheduleKey) -> bool {
        let mut work = self.work.0.lock().expect("preview queue lock poisoned");
        let Some(changes) = work.schedule.release(&scope_id.to_owned(), epoch, key) else {
            return false;
        };
        work.apply_schedule_changes(changes);
        true
    }

    /// Drops work that has not started for assets outside the directory the
    /// user is currently viewing and cancels active work outside it.
    pub(crate) fn clear_pending_outside_directory(
        &self,
        directory: &crate::resources::MediaScope,
    ) -> usize {
        let mut work = self.work.0.lock().expect("preview queue lock poisoned");
        work.active_directory = Some(directory.to_owned());
        // Prepared Full requests have an epoch but no queue entry to cancel.
        // Keep the counter so returning to this path cannot revive old work.
        if work
            .selected_path
            .as_deref()
            .is_some_and(|path| !directory.contains(path))
        {
            work.selected_path = None;
        }
        work.sessions.retain(|session| {
            if directory.contains(&session.path) {
                return true;
            }
            session.cancellation.cancel();
            false
        });
        for (path, cancellation) in work.active_sessions.values() {
            if !directory.contains(path) {
                cancellation.cancel();
            }
        }
        let removed = work
            .pending
            .remove_if(|key, _| !directory.contains(&key.source_revision.path));
        for (key, request, _) in &removed {
            let schedule_key = PreviewScheduleKey {
                path: key.source_revision.path.clone(),
                level: key.source_revision.level,
            };
            if let Some(keys) = work.pending_keys.get_mut(&schedule_key) {
                keys.remove(key);
                if keys.is_empty() {
                    work.pending_keys.remove(&schedule_key);
                }
            }
            for waiter in &request.waiters {
                let changes = work.schedule.release_scope(&waiter.id);
                work.apply_schedule_changes(changes);
            }
        }
        for (key, request) in &work.active {
            if !directory.contains(&key.source_revision.path) {
                request
                    .lock()
                    .expect("active preview request lock poisoned")
                    .cancellation
                    .cancel();
            }
        }
        let removed_count = removed.len();
        drop(work);
        for (_, request, _) in removed {
            for waiter in request.waiters {
                let _ = waiter
                    .sender
                    .send(Err("preview request left the active directory".into()));
            }
        }
        removed_count
    }

    pub fn invalidate_directory(&self, directory: &std::path::Path) {
        self.request_generation.fetch_add(1, Ordering::Relaxed);
        self.cancel_invalidated_requests(Some(directory));
        self.projections
            .write()
            .expect("image projection lock poisoned")
            .retain(|(path, _), _| path.parent() != Some(directory));
    }

    pub fn invalidate_all(&self) {
        self.request_generation.fetch_add(1, Ordering::Relaxed);
        if self.lane == RenderLevel::Full {
            // Prepared but not dispatched requests have only the selection
            // epoch. Fence them and native sessions as well as queue entries.
            let mut work = self.work.0.lock().expect("preview queue lock poisoned");
            if work.selected_path.is_some() {
                work.selection_epoch += 1;
            }
            work.cancel_full_work();
        } else {
            self.cancel_invalidated_requests(None);
        }
        self.projections
            .write()
            .expect("image projection lock poisoned")
            .clear();
    }

    fn cancel_invalidated_requests(&self, directory: Option<&std::path::Path>) {
        let work = self.work.0.lock().expect("preview queue lock poisoned");
        let matches = |path: &std::path::Path| {
            directory.is_none_or(|directory| path.parent() == Some(directory))
        };
        // A native strip reads the original throughout tile delivery. Match
        // directory invalidation of its ordinary artifact counterpart.
        let cancel_strip = |path: &std::path::Path, token: &CancellationToken| {
            use oxy_media::types::AssetKind;
            if matches(path) && AssetKind::from_path(path) == Some(AssetKind::Tiff) {
                token.cancel();
            }
        };
        for session in &work.sessions {
            cancel_strip(&session.path, &session.cancellation);
        }
        for (path, token) in work.active_sessions.values() {
            cancel_strip(path, token);
        }
        for (key, request, _) in work.pending.entries() {
            if matches(&key.source_revision.path) {
                request.cancellation.cancel();
            }
        }
        for (key, request) in &work.active {
            if matches(&key.source_revision.path) {
                request
                    .lock()
                    .expect("active preview request lock poisoned")
                    .cancellation
                    .cancel();
            }
        }
    }

    pub fn debug_snapshot(&self) -> Option<DebugQueueState> {
        let work = self.work.0.try_lock().ok()?;
        let mut pending = work
            .pending
            .entries()
            .map(|(key, request, position)| debug_item(key, request, position))
            .collect::<Vec<_>>();
        let mut active = work
            .active
            .iter()
            .map(|(key, request)| {
                let request = request.try_lock().ok()?;
                let schedule_key = PreviewScheduleKey {
                    path: key.source_revision.path.clone(),
                    level: key.source_revision.level,
                };
                let position = work
                    .schedule
                    .effective_position(&schedule_key)
                    .unwrap_or_else(|| request.requested_position());
                Some(debug_item(key, &request, position))
            })
            .collect::<Option<Vec<_>>>()?;
        pending.extend(
            work.sessions
                .iter()
                .map(|session| session_debug_item(&session.id, &session.path)),
        );
        active.extend(
            work.active_sessions
                .iter()
                .map(|(id, (path, _))| session_debug_item(id, path)),
        );
        Some(DebugQueueState {
            name: if self.lane == RenderLevel::Full {
                "loupe"
            } else {
                "thumbnail"
            }
            .into(),
            concurrency: self.worker_count(),
            pending,
            active,
        })
    }
}

fn debug_item(
    key: &RequestKey,
    request: &WorkRequest,
    position: SchedulePosition,
) -> DebugQueueItem {
    let priority = priority_from_position(position);
    DebugQueueItem {
        key: format!(
            "{}:{:?}:{}",
            key.source_revision.path.display(),
            key.source_revision.level,
            key.generation
        ),
        path: Some(key.source_revision.path.clone()),
        root_path: None,
        stage: format!("{:?}", key.source_revision.level).to_lowercase(),
        priority: format!("{priority:?}").to_lowercase(),
        rank: Some(i64::from(position.rank)),
        consumers: request.waiters.len(),
        pending_count: None,
        asset_count: None,
        directory_count: None,
    }
}

fn runtime_placement(placement: SchedulePlacement) -> QueuePlacement {
    match placement {
        SchedulePlacement::Front => QueuePlacement::Front,
        SchedulePlacement::Back => QueuePlacement::Back,
    }
}

fn omitted_policy(policy: PreviewOmittedPolicy) -> Result<OmittedIntentPolicy, String> {
    match policy.action {
        OmittedScheduleAction::Release => Ok(OmittedIntentPolicy::Release),
        OmittedScheduleAction::Demote => {
            let priority = policy
                .priority
                .ok_or_else(|| "demote policy requires priority".to_owned())?;
            let placement = policy
                .placement
                .ok_or_else(|| "demote policy requires placement".to_owned())?;
            Ok(OmittedIntentPolicy::Demote {
                tier: schedule_position(priority, 0).tier,
                placement: runtime_placement(placement),
            })
        }
    }
}

fn session_debug_item(id: &str, path: &std::path::Path) -> DebugQueueItem {
    DebugQueueItem {
        key: id.to_owned(),
        path: Some(path.to_owned()),
        root_path: None,
        stage: "full-tiles".into(),
        priority: "loupe".into(),
        rank: Some(0),
        consumers: 1,
        pending_count: None,
        asset_count: None,
        directory_count: None,
    }
}

fn schedule_position(priority: PreviewPriority, rank: u32) -> SchedulePosition {
    let tier = match priority {
        PreviewPriority::Loupe => 0,
        PreviewPriority::Visible => 1,
        PreviewPriority::Nearby => 2,
        PreviewPriority::Preload => 3,
    };
    SchedulePosition::new(tier, rank)
}

fn priority_from_position(position: SchedulePosition) -> PreviewPriority {
    match position.tier {
        0 => PreviewPriority::Loupe,
        1 => PreviewPriority::Visible,
        2 => PreviewPriority::Nearby,
        _ => PreviewPriority::Preload,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{events::CoreEvent, resources::types::ResourceLoadStatus};
    use oxy_media::types::AssetKind;
    use std::sync::mpsc;

    #[test]
    fn stopping_cancels_pending_active_and_session_work_and_releases_waiters() {
        let directory = tempfile::tempdir().unwrap();
        let mut state = WorkState::default();
        let mut receivers = Vec::new();
        let mut tokens = Vec::new();
        for (index, name) in ["pending.hif", "active.hif"].into_iter().enumerate() {
            let (key, mut request) =
                thumbnail_work(directory.path(), name, PreviewPriority::Visible);
            let (sender, receiver) = mpsc::channel();
            request.waiters[0].sender = sender;
            receivers.push(receiver);
            tokens.push(request.cancellation.clone());
            if index == 0 {
                state
                    .pending
                    .push(key, request, schedule_position(PreviewPriority::Visible, 0));
            } else {
                state.active.insert(key, Arc::new(Mutex::new(request)));
            }
        }
        let session_token = CancellationToken::default();
        state.active_sessions.insert(
            "session".into(),
            (directory.path().join("session.hif"), session_token.clone()),
        );
        let pending_session = CancellationToken::default();
        state.sessions.push_back(SessionWork {
            id: "pending-session".into(),
            path: directory.path().join("pending-session.hif"),
            cancellation: pending_session.clone(),
            run: Box::new(|_| panic!("stopped session must never start")),
        });
        state.stop();
        assert!(tokens.iter().all(CancellationToken::is_cancelled));
        assert!(session_token.is_cancelled());
        assert!(pending_session.is_cancelled());
        assert!(state.pending.is_empty());
        assert!(state.sessions.is_empty());
        for receiver in receivers {
            assert_eq!(
                receiver
                    .recv_timeout(Duration::from_secs(1))
                    .unwrap()
                    .unwrap_err(),
                "application is shutting down"
            );
        }
        assert!(state.check_selection(None).is_err());
    }

    fn thumbnail_work(
        directory: &std::path::Path,
        name: &str,
        priority: PreviewPriority,
    ) -> (RequestKey, WorkRequest) {
        let path = directory.join(name);
        std::fs::write(&path, b"source").unwrap();
        let source_revision = ProjectionSourceRevision::observe(
            &path,
            directory,
            AssetKind::Heif,
            RenderLevel::Thumbnail,
        )
        .unwrap();
        let (sender, _receiver) = mpsc::channel();
        let position = schedule_position(priority, 0);
        (
            RequestKey {
                source_revision: source_revision.clone(),
                generation: 0,
            },
            WorkRequest {
                source_revision,
                valid_at: 1,
                waiters: vec![Waiter {
                    id: name.into(),
                    position,
                    sender,
                    interim_delivered: false,
                }],
                cancellation: CancellationToken::default(),
                started_tier: position.tier,
            },
        )
    }

    fn schedule_key(key: &RequestKey) -> PreviewScheduleKey {
        PreviewScheduleKey {
            path: key.source_revision.path.clone(),
            level: key.source_revision.level,
        }
    }

    pub(super) fn take_loading(
        events: &Receiver<CoreEvent>,
        replay: Option<ImageProjection>,
    ) -> ImageProjection {
        assert!(replay.is_none());
        events
            .try_iter()
            .find_map(|event| match event {
                CoreEvent::ImageProjectionUpdated(p) if p.status == ResourceLoadStatus::Loading => {
                    Some(*p)
                }
                _ => None,
            })
            .expect("new work must announce Loading before admission returns")
    }

    pub(super) fn thumbnail_queue(directory: &std::path::Path) -> RenderQueue {
        let library = Arc::new(Library::in_memory().unwrap());
        RenderQueue {
            lane: RenderLevel::Thumbnail,
            work: Arc::new((Mutex::new(WorkState::default()), Condvar::new())),
            projections: Arc::new(RwLock::new(HashMap::new())),
            persistent: Arc::new(ResourceProjections::new(library.store())),
            library,
            cache: Arc::new(
                CacheManager::load(
                    CoreRuntime::default(),
                    directory.join("previews"),
                    directory.join("config.json"),
                )
                .unwrap(),
            ),
            request_generation: Arc::new(AtomicU64::new(0)),
        }
    }

    #[test]
    fn explicit_history_scope_spans_directories_but_remains_cancellable() {
        let directory = tempfile::tempdir().unwrap();
        let queue = thumbnail_queue(directory.path());
        let (key, request) =
            thumbnail_work(directory.path(), "history.jpg", PreviewPriority::Visible);
        let token = request.cancellation.clone();
        {
            let mut work = queue.work.0.lock().unwrap();
            work.active_directory = Some(crate::resources::MediaScope {
                base: directory.path().join("current"),
                recursive: false,
            });
            assert!(!work.accepts_directory(&key.source_revision.path, false));
            assert!(work.accepts_directory(&key.source_revision.path, true));
            work.active
                .insert(key.clone(), Arc::new(Mutex::new(request)));
        }
        assert!(queue.cancel_request(
            PreviewIdentity {
                path: key.source_revision.path,
                level: RenderLevel::Thumbnail
            },
            "history.jpg"
        ));
        assert!(token.is_cancelled());
    }

    #[test]
    fn leaving_the_selected_folder_fences_prepared_full_work_even_after_return() {
        let directory = tempfile::tempdir().unwrap();
        let mut loupe = thumbnail_queue(directory.path());
        loupe.lane = RenderLevel::Full;
        let queue = PreviewQueue {
            thumbnail: thumbnail_queue(directory.path()),
            loupe,
        };
        let scope = |recursive| crate::resources::MediaScope {
            base: directory.path().to_owned(),
            recursive,
        };
        let photo = directory.path().join("child/a.hif");
        let child = crate::resources::MediaScope {
            base: directory.path().join("child"),
            recursive: false,
        };
        queue.clear_pending_outside_directory(&child);
        let original = queue.select_full(&photo);
        queue.clear_pending_outside_directory(&scope(true));
        assert_eq!(queue.select_full(&photo), original);

        // Changing to direct children excludes the old photo before another
        // selection is made. A late tile submission must not start a worker.
        queue.clear_pending_outside_directory(&scope(false));
        assert!(
            queue
                .enqueue_full_session("late".into(), photo.clone(), original, |_| {})
                .is_err()
        );
        assert!(
            queue
                .full_request_selection(&photo, FullPurpose::Neighbor)
                .is_err()
        );
        queue.clear_pending_outside_directory(&child);
        let current = queue.select_full(&photo);
        assert!(current > original);
        assert!(queue.check_full_selection(original, "stale").is_err());
        queue.check_full_selection(current, "fresh").unwrap();
    }

    #[test]
    fn raw_full_retry_cancels_only_the_selected_full_work_and_fences_admission() {
        let directory = tempfile::tempdir().unwrap();
        let queue = PreviewQueue {
            thumbnail: thumbnail_queue(directory.path()),
            loupe: thumbnail_queue(directory.path()),
        };
        let mut tokens = Vec::new();
        for (name, level, active) in [
            ("a.arw", RenderLevel::Full, false),
            ("a.arw", RenderLevel::Full, true),
            ("a.arw", RenderLevel::Thumbnail, false),
            ("b.arw", RenderLevel::Full, true),
            ("c.hif", RenderLevel::Full, false),
        ] {
            let (mut key, mut request) =
                thumbnail_work(directory.path(), name, PreviewPriority::Loupe);
            key.source_revision.level = level;
            request.source_revision = key.source_revision.clone();
            tokens.push(request.cancellation.clone());
            let lane = if level == RenderLevel::Thumbnail {
                &queue.thumbnail
            } else {
                &queue.loupe
            };
            let mut work = lane.work.0.lock().unwrap();
            if active {
                work.active.insert(key, Arc::new(Mutex::new(request)));
            } else {
                work.pending
                    .push(key, request, schedule_position(PreviewPriority::Loupe, 0));
            }
        }
        queue.invalidate_preview(&directory.path().join("a.arw"), RenderLevel::Full);
        assert!(tokens[0].is_cancelled());
        assert!(tokens[1].is_cancelled());
        assert!(tokens[2..].iter().all(|token| !token.is_cancelled()));
        assert_eq!(queue.loupe.request_generation.load(Ordering::Relaxed), 1);
        assert_eq!(
            queue.thumbnail.request_generation.load(Ordering::Relaxed),
            0
        );
    }

    #[test]
    fn snapshot_never_waits_for_queue_or_active_request_locks() {
        let directory = tempfile::tempdir().unwrap();
        let queue = thumbnail_queue(directory.path());
        let guard = queue.work.0.lock().unwrap();
        let other = queue.clone();
        let (sender, receiver) = mpsc::channel();
        let worker = std::thread::spawn(move || sender.send(other.debug_snapshot()).unwrap());
        let sample = receiver.recv_timeout(Duration::from_secs(1));
        drop(guard);
        worker.join().unwrap();
        assert!(sample.unwrap().is_none());

        let (key, request) = thumbnail_work(directory.path(), "busy.hif", PreviewPriority::Visible);
        let active = Arc::new(Mutex::new(request));
        queue
            .work
            .0
            .lock()
            .unwrap()
            .active
            .insert(key, Arc::clone(&active));
        let guard = active.lock().unwrap();
        let (sender, receiver) = mpsc::channel();
        let worker = std::thread::spawn(move || sender.send(queue.debug_snapshot()).unwrap());
        let sample = receiver.recv_timeout(Duration::from_secs(1));
        drop(guard);
        worker.join().unwrap();
        assert!(sample.unwrap().is_none());
    }

    #[test]
    fn cancellation_during_admission_is_retained_after_scope_release() {
        let directory = tempfile::tempdir().unwrap();
        let queue = thumbnail_queue(directory.path());
        let path = directory.path().join("admitting.hif");
        {
            let mut work = queue.work.0.lock().unwrap();
            work.admitting.insert("admitting".into());
            work.schedule.reconcile(
                "admitting".into(),
                0,
                [(
                    PreviewScheduleKey {
                        path: path.clone(),
                        level: RenderLevel::Thumbnail,
                    },
                    schedule_position(PreviewPriority::Visible, 0),
                )],
                OmittedIntentPolicy::Release,
            );
        }
        assert!(queue.cancel_request(
            PreviewIdentity {
                path,
                level: RenderLevel::Thumbnail
            },
            "admitting"
        ));
        assert!(
            queue
                .work
                .0
                .lock()
                .unwrap()
                .take_early_cancellation("admitting")
        );
    }

    #[test]
    fn late_full_cancellation_keeps_the_new_subscriber_in_fifo_order() {
        let directory = tempfile::tempdir().unwrap();
        let queue = RenderQueue {
            lane: RenderLevel::Full,
            ..thumbnail_queue(directory.path())
        };
        let app = CoreRuntime::default();
        let request = |name: &str| {
            let path = directory.path().join(name);
            std::fs::write(&path, b"source").unwrap();
            queue
                .request(
                    &app,
                    PreviewRequest {
                        selection: None,
                        request_id: name.into(),
                        path,
                        preview_dir: directory.path().join("previews"),
                        level: RenderLevel::Full,
                        priority: PreviewPriority::Nearby,
                        rank: 0,
                    },
                )
                .unwrap()
        };
        let _first = request("a.hif");
        let _second = request("b.hif");
        assert!(!queue.cancel_request(
            PreviewIdentity {
                path: directory.path().join("a.hif"),
                level: RenderLevel::Full,
            },
            "previous-a"
        ));
        let mut work = queue.work.0.lock().unwrap();
        assert!(work.take_early_cancellation("previous-a"));
        for id in ["a.hif", "b.hif"] {
            let (_, request, _) = work.pending.pop().unwrap();
            assert_eq!(request.waiters[0].id, id);
            assert!(!request.cancellation.is_cancelled());
        }
    }

    #[test]
    fn newest_viewport_demotes_pending_work_despite_its_original_visible_priority() {
        let directory = tempfile::tempdir().unwrap();
        let queue = PreviewQueue {
            thumbnail: thumbnail_queue(directory.path()),
            loupe: thumbnail_queue(directory.path()),
        };
        let mut work = queue.thumbnail.work.0.lock().unwrap();
        let (old, old_request) =
            thumbnail_work(directory.path(), "old.hif", PreviewPriority::Visible);
        let (new, new_request) =
            thumbnail_work(directory.path(), "new.hif", PreviewPriority::Nearby);
        let (next, next_request) =
            thumbnail_work(directory.path(), "next.hif", PreviewPriority::Preload);
        for (key, request) in [
            (old.clone(), old_request),
            (new.clone(), new_request),
            (next.clone(), next_request),
        ] {
            let position = request.requested_position();
            work.pending_keys
                .insert(schedule_key(&key), HashSet::from([key.clone()]));
            work.pending.push(key, request, position);
        }
        drop(work);
        // The viewport reports the two promotions in reverse order. Ties
        // must still respect the enqueue order, even across a reversal.
        let overrides = [
            (schedule_key(&next).path, PreviewPriority::Visible),
            (schedule_key(&old).path, PreviewPriority::Nearby),
            (schedule_key(&new).path, PreviewPriority::Visible),
        ];
        queue.replace_thumbnail_priorities("viewport", overrides.clone().into_iter());
        queue.replace_thumbnail_priorities("viewport", std::iter::empty());
        queue.replace_thumbnail_priorities("viewport", overrides.into_iter());
        let mut work = queue.thumbnail.work.0.lock().unwrap();
        assert_eq!(work.pending.pop().unwrap().0, new);
        assert_eq!(work.pending.pop().unwrap().0, next);
        let changes = work.schedule.release_scope(&"viewport".into());
        work.apply_schedule_changes(changes);
        assert_eq!(
            work.pending.pop().unwrap().2,
            schedule_position(PreviewPriority::Visible, 0)
        );
    }

    #[test]
    fn retains_only_a_bounded_number_of_started_thumbnails_and_reuses_them() {
        let directory = tempfile::tempdir().unwrap();
        let mut work = WorkState {
            active_directory: Some(crate::resources::MediaScope {
                base: directory.path().to_owned(),
                recursive: false,
            }),
            ..Default::default()
        };
        let mut keys = Vec::new();
        for name in ["a.hif", "b.hif", "c.hif"] {
            let (key, request) = thumbnail_work(directory.path(), name, PreviewPriority::Visible);
            work.active
                .insert(key.clone(), Arc::new(Mutex::new(request)));
            assert!(work.cancel_active_waiter(&schedule_key(&key), name, 2, 0));
            keys.push(key);
        }
        for (index, key) in keys.iter().enumerate() {
            let request = work.active[key].lock().unwrap();
            assert!(request.waiters.is_empty());
            assert_eq!(request.cancellation.is_cancelled(), index == 2);
        }
        let mut returning = work.active[&keys[0]].lock().unwrap();
        assert!(
            returning
                .take_waiters_for_restart(PreviewPriority::Visible)
                .is_none()
        );
        let (sender, _receiver) = mpsc::channel();
        returning.waiters.push(Waiter {
            id: "return".into(),
            position: schedule_position(PreviewPriority::Visible, 0),
            sender,
            interim_delivered: false,
        });
        drop(returning);
        let (key, request) = thumbnail_work(directory.path(), "d.hif", PreviewPriority::Visible);
        work.active
            .insert(key.clone(), Arc::new(Mutex::new(request)));
        assert!(work.cancel_active_waiter(&schedule_key(&key), "d.hif", 2, 0));
        assert!(
            !work.active[&key]
                .lock()
                .unwrap()
                .cancellation
                .is_cancelled()
        );
    }

    #[test]
    fn active_retention_respects_directory_generation_and_available_capacity() {
        let directory = tempfile::tempdir().unwrap();
        for (same_directory, generation, limit) in [(false, 0, 2), (true, 1, 2), (true, 0, 0)] {
            let (key, request) =
                thumbnail_work(directory.path(), "image.hif", PreviewPriority::Visible);
            let token = request.cancellation.clone();
            let mut work = WorkState {
                active_directory: Some(crate::resources::MediaScope {
                    recursive: false,
                    base: if same_directory {
                        directory.path().to_owned()
                    } else {
                        directory.path().join("other")
                    },
                }),
                ..Default::default()
            };
            work.active
                .insert(key.clone(), Arc::new(Mutex::new(request)));
            assert!(work.cancel_active_waiter(&schedule_key(&key), "image.hif", limit, generation));
            assert!(token.is_cancelled());
        }
    }

    #[test]
    fn unobserved_pending_work_is_removed_and_invalidation_cancels_retained_work() {
        let directory = tempfile::tempdir().unwrap();
        let queue = thumbnail_queue(directory.path());
        let (key, request) =
            thumbnail_work(directory.path(), "pending.hif", PreviewPriority::Visible);
        {
            let mut work = queue.work.0.lock().unwrap();
            work.active_directory = Some(crate::resources::MediaScope {
                base: directory.path().to_owned(),
                recursive: false,
            });
            work.pending_keys
                .insert(schedule_key(&key), HashSet::from([key.clone()]));
            work.pending.push(
                key.clone(),
                request,
                schedule_position(PreviewPriority::Visible, 0),
            );
        }
        assert!(queue.cancel_request(
            PreviewIdentity {
                path: key.source_revision.path,
                level: RenderLevel::Thumbnail
            },
            "pending.hif"
        ));
        assert!(queue.work.0.lock().unwrap().pending.is_empty());
        let (key, mut request) =
            thumbnail_work(directory.path(), "active.hif", PreviewPriority::Visible);
        assert!(request.remove_waiter("active.hif", true));
        let token = request.cancellation.clone();
        queue
            .work
            .0
            .lock()
            .unwrap()
            .active
            .insert(key, Arc::new(Mutex::new(request)));
        queue.invalidate_directory(directory.path());
        assert!(token.is_cancelled());
        assert_eq!(queue.request_generation.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn switching_directories_cancels_unobserved_running_thumbnails() {
        let directory = tempfile::tempdir().unwrap();
        let queue = thumbnail_queue(directory.path());
        let (key, mut request) =
            thumbnail_work(directory.path(), "retained.hif", PreviewPriority::Visible);
        assert!(request.remove_waiter("retained.hif", true));
        let token = request.cancellation.clone();
        queue
            .work
            .0
            .lock()
            .unwrap()
            .active
            .insert(key, Arc::new(Mutex::new(request)));
        queue.clear_pending_outside_directory(&crate::resources::MediaScope {
            base: directory.path().join("other"),
            recursive: false,
        });
        assert!(token.is_cancelled());
    }

    #[test]
    fn full_selection_and_worker_capacity_are_independent_of_thumbnail_work() {
        let directory = tempfile::tempdir().unwrap();
        let library = Arc::new(Library::in_memory().unwrap());
        let cache = Arc::new(
            CacheManager::load(
                CoreRuntime::default(),
                directory.path().join("previews"),
                directory.path().join("config.json"),
            )
            .unwrap(),
        );
        let make = |lane| RenderQueue {
            lane,
            work: Arc::new((Mutex::new(WorkState::default()), Condvar::new())),
            projections: Arc::new(RwLock::new(HashMap::new())),
            persistent: Arc::new(ResourceProjections::new(library.store())),
            library: library.clone(),
            cache: cache.clone(),
            request_generation: Arc::new(AtomicU64::new(0)),
        };
        let queues = PreviewQueue {
            thumbnail: make(RenderLevel::Thumbnail),
            loupe: make(RenderLevel::Full),
        };
        assert_eq!(queues.queue(RenderLevel::Full).worker_count(), 2);
        assert_eq!(
            queues.queue(RenderLevel::Thumbnail).worker_count(),
            crate::jobs::image_worker_count()
        );
        assert!(!Arc::ptr_eq(
            &queues.queue(RenderLevel::Thumbnail).work,
            &queues.queue(RenderLevel::Full).work
        ));
        let guard = queues.thumbnail.work.0.lock().unwrap();
        let other = queues.clone();
        let (sender, receiver) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            sender
                .send(other.select_full(std::path::Path::new("selected.hif")))
                .unwrap();
        });
        let selected = receiver.recv_timeout(Duration::from_secs(1));
        drop(guard);
        worker.join().unwrap();
        assert!(selected.is_ok(), "thumbnail work blocked full admission");
        let [full, thumbnail] = queues.debug_snapshot();
        assert_eq!(full.unwrap().name, "loupe");
        assert_eq!(thumbnail.unwrap().name, "thumbnail");
    }

    #[test]
    fn returning_to_a_photo_waits_for_a_real_full_slot_and_shares_the_new_producer() {
        let directory = tempfile::tempdir().unwrap();
        let (app, events) = CoreRuntime::channel();
        let thumbnail = thumbnail_queue(directory.path());
        let queues = PreviewQueue {
            loupe: RenderQueue::new(
                app.clone(),
                Arc::clone(&thumbnail.library),
                Arc::clone(&thumbnail.persistent),
                Arc::clone(&thumbnail.cache),
                RenderLevel::Full,
            ),
            thumbnail,
        };
        let timeout = Duration::from_secs(3);
        let a = directory.path().join("a.png");
        let b = directory.path().join("b.hif");
        image::RgbImage::new(8, 4).save(&a).unwrap();

        // Model native calls that cannot return as soon as cancellation is set.
        // Wait for each actual worker to enter the call before changing selection.
        let occupy = |id: &str, path: &std::path::Path| {
            let (entered, started) = mpsc::channel();
            let (release, gate) = mpsc::channel::<()>();
            let selection = queues.select_full(path);
            queues
                .enqueue_full_session(id.into(), path.into(), selection, move |token| {
                    entered.send(token).unwrap();
                    let _ = gate.recv_timeout(timeout);
                })
                .unwrap();
            (release, started.recv_timeout(timeout).unwrap(), selection)
        };
        let (release_a, old_a, original) = occupy("first-a", &a);
        let (release_b, old_b, _) = occupy("b", &b);
        let current = queues.select_full(&a);
        assert!(current > original);
        assert!(old_a.is_cancelled() && old_b.is_cancelled());
        let request = |id: &str, selection| {
            queues.request(
                &app,
                PreviewRequest {
                    selection: Some(selection),
                    request_id: id.into(),
                    path: a.clone(),
                    preview_dir: directory.path().join("previews"),
                    level: RenderLevel::Full,
                    priority: PreviewPriority::Loupe,
                    rank: 0,
                },
            )
        };
        assert!(request("late-a", original).is_err());
        let (replay, first) = request("return", current).unwrap();
        let initial = take_loading(&events, replay);
        let (joined, second) = request("zoom", current).unwrap();
        let joined = joined.unwrap();
        assert_eq!(initial.valid_at, joined.valid_at);
        assert_eq!(initial.state_revision, joined.state_revision);
        let snapshot = queues.loupe.debug_snapshot().unwrap();
        assert_eq!(snapshot.active.len(), 2);
        assert_eq!(snapshot.pending.len(), 1);
        assert_eq!(snapshot.pending[0].consumers, 2);

        release_b.send(()).unwrap();
        let ready = first.recv_timeout(timeout).unwrap().unwrap();
        let zoom = second.recv_timeout(timeout).unwrap().unwrap();
        assert_eq!(ready.valid_at, initial.valid_at);
        assert_eq!(zoom.valid_at, ready.valid_at);
        let resource = ready.result.unwrap().resource.unwrap();
        assert_eq!(
            zoom.result.unwrap().resource.unwrap().resource_id,
            resource.resource_id
        );
        oxy_media::shared_resource_registry().release(&resource.resource_id);
        assert!(!app.shutdown(Duration::ZERO));
        release_a.send(()).unwrap();
        assert!(app.shutdown(timeout));
        assert!(queues.loupe.debug_snapshot().unwrap().active.is_empty());
    }

    #[test]
    fn full_selection_cancels_active_and_pending_artifacts_and_sessions() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("first.hif");
        std::fs::write(&path, b"source").unwrap();
        let source_revision = ProjectionSourceRevision::observe(
            &path,
            directory.path(),
            AssetKind::Heif,
            RenderLevel::Full,
        )
        .unwrap();
        let key = RequestKey {
            source_revision: source_revision.clone(),
            generation: 0,
        };
        let (sender, receiver) = mpsc::channel();
        let token = CancellationToken::default();
        let request = WorkRequest {
            source_revision,
            valid_at: 1,
            waiters: vec![Waiter {
                id: "first".into(),
                position: schedule_position(PreviewPriority::Loupe, 0),
                sender,
                interim_delivered: false,
            }],
            cancellation: token.clone(),
            started_tier: 0,
        };
        let mut work = WorkState::default();
        let first_epoch = work.select_full(&path);
        work.active.insert(key, Arc::new(Mutex::new(request)));
        let session_token = CancellationToken::default();
        work.active_sessions.insert(
            "active-session".into(),
            (path.clone(), session_token.clone()),
        );
        let pending_token = CancellationToken::default();
        work.sessions.push_back(SessionWork {
            id: "pending-session".into(),
            path: path.clone(),
            cancellation: pending_token.clone(),
            run: Box::new(|_| panic!("stale session must not run")),
        });

        assert_eq!(work.select_full(&path), first_epoch);
        assert!(!token.is_cancelled());
        let second_epoch = work.select_full(&directory.path().join("second.hif"));
        assert!(token.is_cancelled());
        assert!(session_token.is_cancelled());
        assert!(pending_token.is_cancelled());
        assert!(work.sessions.is_empty());
        // IPC subscribers are released without waiting for the native call.
        assert!(receiver.try_recv().unwrap().is_err());
        assert!(work.check_selection(Some(first_epoch)).is_err());
        assert!(work.check_selection(Some(second_epoch)).is_ok());
        let return_epoch = work.select_full(&path);
        assert!(return_epoch > second_epoch);
        assert!(work.check_selection(Some(first_epoch)).is_err());
    }

    #[test]
    fn cancellation_before_admission_is_consumed_and_bounded() {
        let mut state = WorkState::default();
        state.remember_early_cancellation("early");
        assert!(state.take_early_cancellation("early"));
        assert!(!state.take_early_cancellation("early"));
        for index in 0..2048 {
            state.remember_early_cancellation(&format!("request-{index}"));
        }
        assert_eq!(state.cancelled_before_admission.len(), 1024);
        assert!(!state.take_early_cancellation("request-0"));
        assert!(state.take_early_cancellation("request-2047"));
        state.cancelled_before_admission.clear();
        state
            .cancelled_before_admission
            .push_back(("expired".into(), Instant::now() - Duration::from_secs(121)));
        assert!(!state.take_early_cancellation("expired"));
    }

    #[test]
    fn interim_upgrade_stays_cancellable_after_its_display_reply() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("image.HIF");
        std::fs::write(&path, b"source").unwrap();
        let (sender, _receiver) = mpsc::channel();
        let cancellation = CancellationToken::default();
        let mut request = WorkRequest {
            source_revision: ProjectionSourceRevision::observe(
                &path,
                std::path::Path::new("cache"),
                AssetKind::Heif,
                RenderLevel::Preview,
            )
            .unwrap(),
            valid_at: 1,
            waiters: vec![Waiter {
                id: "consumer".into(),
                position: schedule_position(PreviewPriority::Loupe, 0),
                sender,
                interim_delivered: true,
            }],
            cancellation: cancellation.clone(),
            started_tier: 0,
        };

        assert!(request.remove_waiter("consumer", false));
        assert!(cancellation.is_cancelled());
    }

    #[test]
    fn selection_promotes_active_neighbors_without_losing_subscribers() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("image.HIF");
        std::fs::write(&path, b"source").unwrap();
        let (sender, _receiver) = mpsc::channel();
        let mut request = WorkRequest {
            source_revision: ProjectionSourceRevision::observe(
                &path,
                directory.path(),
                AssetKind::Heif,
                RenderLevel::Thumbnail,
            )
            .unwrap(),
            valid_at: 1,
            waiters: vec![Waiter {
                id: "neighbor".into(),
                position: schedule_position(PreviewPriority::Nearby, 0),
                sender,
                interim_delivered: false,
            }],
            cancellation: CancellationToken::default(),
            started_tier: 2,
        };
        assert!(
            request
                .take_waiters_for_restart(PreviewPriority::Visible)
                .is_none()
        );
        assert!(!request.cancellation.is_cancelled());
        let waiters = request
            .take_waiters_for_restart(PreviewPriority::Loupe)
            .unwrap();
        assert_eq!(waiters[0].id, "neighbor");
        assert!(request.waiters.is_empty());
        assert!(request.cancellation.is_cancelled());
        // A rapid return to a cancelled request must restart even at the same priority.
        request.started_tier = 0;
        assert!(
            request
                .take_waiters_for_restart(PreviewPriority::Loupe)
                .is_some()
        );
    }

    #[test]
    fn selected_order_is_preserved_inside_each_priority_tier() {
        assert!(
            schedule_position(PreviewPriority::Loupe, 999_999)
                > schedule_position(PreviewPriority::Visible, 0)
        );
        assert!(
            schedule_position(PreviewPriority::Visible, 0)
                > schedule_position(PreviewPriority::Visible, 10)
        );
        assert_eq!(
            priority_from_position(schedule_position(PreviewPriority::Nearby, 4)),
            PreviewPriority::Nearby
        );
    }
}
