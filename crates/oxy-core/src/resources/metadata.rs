use super::{embedded_metadata::EmbeddedMetadata, projections::ResourceProjections};
use crate::browse::types::AssetSummary;
use crate::files::FsCatalog;
use crate::jobs::CoalescingPriorityQueue;
use crate::metadata::types::{
    AssetDetails, AssetDetailsResult, MetadataCapability, MetadataProvider,
};
use crate::metadata::{
    MetadataDocument, MetadataFacade, MetadataObservation, SummaryMetadataSource,
    summary_metadata_source,
};
use crate::resources::types::{
    DebugQueueItem, DebugQueueState, MetadataProjection, MetadataRequestPriority,
    ResourceLoadStatus,
};
use crate::tags::{
    Tags,
    observations::{EmbeddedInput, Source, TagCollector},
    xmp_sync::TagXmpSync,
};
use crate::{
    events::{CoreEvent, EditReceipt},
    metadata::EditRefreshWindow,
    runtime::CoreRuntime,
};
use oxy_media::types::{AssetKind, EditableMetadata};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, RwLock, Weak,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RequestKey {
    path: PathBuf,
    source_revision: String,
    generation: u64,
    path_generation: u64,
}

struct Delivery<'a> {
    app: &'a CoreRuntime,
    receipt: EditReceipt,
}

impl Delivery<'_> {
    fn projection(&self, projection: MetadataProjection) {
        if let Some(receipt) = &self.receipt {
            receipt.observe_bytes(
                size_of::<MetadataProjection>()
                    + projection.path.capacity()
                    + projection.source_revision.capacity()
                    + projection.color_label.as_ref().map_or(0, String::capacity)
                    + projection.error.as_ref().map_or(0, String::capacity),
            );
        }
        let _ = self.app.publish(CoreEvent::MetadataProjectionUpdated(
            projection,
            self.receipt.clone(),
        ));
    }

    fn tags(&self, asset: &AssetSummary) {
        let _ = self.app.publish(CoreEvent::AssetTagsUpdated(
            asset.path.clone(),
            self.receipt.clone(),
        ));
    }
}

struct Request {
    receipt: EditReceipt,
    asset: AssetSummary,
    observation: MetadataObservation,
    detail_waiters: Vec<Sender<AssetDetailsResult>>,
    priority: MetadataRequestPriority,
}

type WarmWaiter = Weak<dyn Fn() + Send + Sync>;

/// Dropping a view's subscription cancels its one-shot notification.
pub struct SummaryWake {
    _wake: Arc<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct WorkState {
    stopping: bool,
    pending: CoalescingPriorityQueue<RequestKey, Request, MetadataRequestPriority>,
    retained_xmp_bytes: usize,
    active: HashMap<RequestKey, Arc<Mutex<Request>>>,
    active_directory: Option<crate::resources::MediaScope>,
    warm_waiters: Vec<WarmWaiter>,
}

impl WorkState {
    // Count each packet once from admission until the reader releases
    // it. Joining a request or claiming it does not add another packet.
    fn push_pending(&mut self, key: RequestKey, request: Request) {
        self.retained_xmp_bytes = self
            .retained_xmp_bytes
            .saturating_add(request.observation.source.xmp_capacity());
        let priority = request.priority;
        self.pending
            .push_or_merge(key, request, priority, |_, _| unreachable!());
    }

    fn pop_pending(&mut self, minimum: MetadataRequestPriority) -> Option<(RequestKey, Request)> {
        let (key, mut request, priority) = self.pending.pop_if(|priority| priority >= minimum)?;
        request.priority = priority;
        Some((key, request))
    }

    fn remove_pending(
        &mut self,
        remove: impl Fn(&RequestKey) -> bool,
    ) -> Vec<(RequestKey, Request, MetadataRequestPriority)> {
        self.pending.remove_if(|key, request| {
            if !remove(key) {
                return false;
            }
            self.retained_xmp_bytes = self
                .retained_xmp_bytes
                .saturating_sub(request.observation.source.xmp_capacity());
            true
        })
    }

    fn defer_warming(&self) -> bool {
        self.pending.len() > MetadataQueue::SUMMARY_BATCH || self.xmp_backlogged()
    }

    fn xmp_backlogged(&self) -> bool {
        !self.stopping && self.retained_xmp_bytes > MetadataQueue::SUMMARY_XMP_BYTES
    }

    fn take_warm_waiters(&mut self) -> Vec<WarmWaiter> {
        if self.defer_warming() {
            Vec::new()
        } else {
            std::mem::take(&mut self.warm_waiters)
        }
    }
}

fn resume_warming(waiters: Vec<WarmWaiter>) {
    for waiter in waiters {
        if let Some(wake) = waiter.upgrade() {
            wake();
        }
    }
}

#[derive(Default)]
struct PathState {
    generation: u64,
    gate: Weak<Mutex<()>>,
}

struct CachedDetails {
    key: RequestKey,
    result: AssetDetailsResult,
}

#[derive(Clone)]
pub struct MetadataQueue {
    files: Arc<FsCatalog>,
    metadata: MetadataFacade,
    projections: Arc<ResourceProjections>,
    /// Tags own a sidecar's keyword vocabulary and assignment sources.
    tags: Arc<Tags>,
    tag_collection: Option<(Arc<TagCollector>, Arc<TagXmpSync>)>,
    work: Arc<(Mutex<WorkState>, Condvar)>,
    details: Arc<RwLock<HashMap<PathBuf, CachedDetails>>>,
    request_generation: Arc<AtomicU64>,
    paths: Arc<Mutex<HashMap<PathBuf, PathState>>>,
}

impl MetadataQueue {
    pub(crate) const SUMMARY_BATCH: usize = 32;
    // Only the next idle batch waits. A large snapshot already admitted
    // can always reach a reader, including the reserved selection worker.
    const SUMMARY_XMP_BYTES: usize = 256 * 1024;

    pub(crate) fn new(
        app: CoreRuntime,
        files: Arc<FsCatalog>,
        metadata: MetadataFacade,
        projections: Arc<ResourceProjections>,
        tags: Arc<Tags>,
        tag_collection: Option<(Arc<TagCollector>, Arc<TagXmpSync>)>,
    ) -> Self {
        let queue = Self {
            files,
            metadata,
            projections,
            tags,
            tag_collection,
            work: Arc::new((Mutex::new(WorkState::default()), Condvar::new())),
            details: Arc::new(RwLock::new(HashMap::new())),
            request_generation: Arc::new(AtomicU64::new(0)),
            paths: Arc::new(Mutex::new(HashMap::new())),
        };
        let stop_work = Arc::clone(&queue.work);
        app.on_stop(move || {
            let mut work = stop_work
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            work.stopping = true;
            let removed = work.remove_pending(|_| true);
            let active = std::mem::take(&mut work.active);
            for request in active.values() {
                request
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .detail_waiters
                    .clear();
            }
            stop_work.1.notify_all();
            let waiters = work.take_warm_waiters();
            drop(work);
            drop(removed);
            drop(active);
            resume_warming(waiters);
        });
        // Keep background I/O serial. The reserved worker can pick up a
        // selection even while an unrelated native read is blocked on SMB.
        queue.spawn_worker(
            app.clone(),
            "oxy-metadata-projection",
            MetadataRequestPriority::Background,
        );
        queue.spawn_worker(
            app,
            "oxy-metadata-selected",
            MetadataRequestPriority::Selected,
        );
        queue
    }

    fn collect_tags(
        &self,
        delivery: &Delivery<'_>,
        asset: &AssetSummary,
        key: &RequestKey,
        input: EmbeddedInput<'_>,
        sidecar: Option<&crate::metadata::SidecarSnapshot>,
        revision: Option<u64>,
    ) {
        if let (Some((collector, sync)), Some(revision)) = (&self.tag_collection, revision)
            && let Ok(result) = collector.collect(asset, input, sidecar, revision, || {
                delivery.app.is_stopping() || !self.is_current(key)
            })
        {
            if result.assignments_changed {
                delivery.tags(asset);
            }
            if result.mirror_pending {
                sync.schedule();
            }
        }
    }

    pub(crate) fn warming_batch_full(&self) -> bool {
        self.work
            .0
            .lock()
            .expect("metadata queue lock poisoned")
            .xmp_backlogged()
    }

    pub(crate) fn defer_warming(
        &self,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Option<SummaryWake> {
        let mut work = self.work.0.lock().expect("metadata queue lock poisoned");
        if work.stopping || !work.defer_warming() {
            return None;
        }
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        work.warm_waiters.retain(|w| w.strong_count() > 0);
        work.warm_waiters.push(Arc::downgrade(&wake));
        Some(SummaryWake { _wake: wake })
    }

    pub fn request_summaries(
        &self,
        app: &CoreRuntime,
        paths: Vec<PathBuf>,
        priority: MetadataRequestPriority,
    ) -> Result<Vec<MetadataProjection>, String> {
        if app.is_stopping() {
            return Err("application is shutting down".into());
        }
        paths
            .into_iter()
            .filter(|path| !oxy_media::video::is_video_candidate(path))
            .map(|path| {
                self.with_path_gate(&path, || {
                    self.request_summary(Delivery { app, receipt: None }, &path, priority)
                })
            })
            .collect()
    }

    /// Writes and invalidations have finished. Wait only here, outside the
    /// path gate. The selected path can use the reserved foreground reader.
    pub(crate) fn refresh_edits(
        &self,
        app: &CoreRuntime,
        paths: Vec<PathBuf>,
        window: Option<&EditRefreshWindow>,
        selected: Option<&Path>,
    ) -> Result<(), String> {
        let refresh = |path: &Path, window: Option<&EditRefreshWindow>| {
            let receipt = window
                .map(|window| {
                    window.reserve(size_of::<MetadataProjection>() + path.as_os_str().len())
                })
                .transpose()?;
            let priority = if window.is_some() {
                MetadataRequestPriority::Visible
            } else {
                MetadataRequestPriority::Selected
            };
            self.with_path_gate(path, || {
                self.request_summary(Delivery { app, receipt }, path, priority)
            })
            .map(drop)
        };
        // Only reads move ahead. Keep write order and partial failure semantics.
        let first = selected.and_then(|path| paths.iter().position(|p| p == path));
        let mut foreground = first.map(|i| refresh(&paths[i], None));
        for (i, path) in paths.into_iter().enumerate() {
            if Some(i) == first {
                foreground.take().unwrap()?;
            } else {
                refresh(&path, window)?;
            }
        }
        Ok(())
    }

    fn request_summary(
        &self,
        delivery: Delivery<'_>,
        path: &Path,
        priority: MetadataRequestPriority,
    ) -> Result<MetadataProjection, String> {
        if delivery.app.is_stopping() {
            return Err("application is shutting down".into());
        }
        let generation = self.request_generation.load(Ordering::Relaxed);
        let path_generation = self.path_generation(path);
        let asset = self
            .files
            .get_asset(path)
            .map_err(|error| error.to_string())?;
        let optimistic = self
            .projections
            .metadata_projection_for_asset(&asset)
            .map_err(|error| error.to_string())?;
        if let Some(projection) = &optimistic {
            delivery.projection(projection.clone());
        }
        let source = summary_metadata_source(&asset);
        let key = RequestKey {
            path: asset.path.clone(),
            source_revision: source.fingerprint.source_revision(),
            generation,
            path_generation,
        };
        if !self.is_current(&key) {
            return Err("metadata request invalidated during admission".into());
        }
        if let Some(cached) = self
            .projections
            .metadata_projection(&asset.path, &key.source_revision)
            .map_err(|error| error.to_string())?
            && cached.status == ResourceLoadStatus::Ready
        {
            // Existing Ready projections may still need sidecar tag reconciliation.
            if let Some(editable) = source
                .sidecar_editable()
                .map_err(|error| error.to_string())?
            {
                self.import_sidecar_tags(&delivery, &asset, &key, &source, &editable);
            }
            if optimistic.as_ref().map(|value| value.state_revision) != Some(cached.state_revision)
            {
                delivery.projection(cached.clone());
            }
            return Ok(cached);
        }
        self.enqueue_admitted(delivery, asset, key, source, priority, None)
    }

    fn import_sidecar_tags(
        &self,
        delivery: &Delivery<'_>,
        asset: &AssetSummary,
        key: &RequestKey,
        source: &SummaryMetadataSource,
        editable: &EditableMetadata,
    ) {
        if !asset.has_sidecar || delivery.app.is_stopping() {
            return;
        }
        if let Some((collector, _)) = &self.tag_collection {
            self.collect_tags(
                delivery,
                asset,
                key,
                EmbeddedInput::Deferred,
                source.sidecar(),
                collector.roots_revision().ok(),
            );
            return;
        }
        match self.tags.import_sidecar_tags(
            &asset.path,
            &editable.keywords,
            &editable.hierarchical_keywords,
        ) {
            Ok(true) => {
                delivery.tags(asset);
            }
            Ok(false) => {}
            Err(error) => eprintln!("failed to import hierarchical tags: {error}"),
        }
    }

    pub fn invalidate_directory(&self, directory: &std::path::Path) {
        self.request_generation.fetch_add(1, Ordering::Relaxed);
        self.metadata.invalidate_summary_directory(directory);
        self.details
            .write()
            .expect("metadata details lock poisoned")
            .retain(|path, _| path.parent() != Some(directory));
    }

    /// Serialize admission/publication only for this path. The short map lock is
    /// released before filesystem/SQLite work; unrelated paths remain independent.
    fn with_path_gate<T>(&self, path: &Path, operation: impl FnOnce() -> T) -> T {
        let gate = {
            let mut paths = self.paths.lock().expect("metadata path state poisoned");
            let state = paths.entry(path.to_owned()).or_default();
            state.gate.upgrade().unwrap_or_else(|| {
                let gate = Arc::new(Mutex::new(()));
                state.gate = Arc::downgrade(&gate);
                gate
            })
        };
        let result = {
            let _guard = gate.lock().expect("metadata path gate poisoned");
            operation()
        };
        // Untouched paths need no permanent epoch entry. Keep changed epochs
        // while old requests may still carry an earlier generation.
        let mut paths = self.paths.lock().expect("metadata path state poisoned");
        if Arc::strong_count(&gate) == 1
            && paths.get(path).is_some_and(|state| state.generation == 0)
        {
            paths.remove(path);
        }
        result
    }

    fn path_generation(&self, path: &Path) -> u64 {
        self.paths
            .lock()
            .expect("metadata path state poisoned")
            .get(path)
            .map_or(0, |state| state.generation)
    }

    fn is_current(&self, key: &RequestKey) -> bool {
        key.generation == self.request_generation.load(Ordering::Relaxed)
            && key.path_generation == self.path_generation(&key.path)
    }

    pub(crate) fn invalidate_path(&self, path: &Path) {
        self.with_path_gate(path, || {
            self.paths
                .lock()
                .expect("metadata path state poisoned")
                .entry(path.to_owned())
                .or_default()
                .generation += 1;
            self.metadata.invalidate_summary_path(path);
            self.details
                .write()
                .expect("metadata details lock poisoned")
                .remove(path);
        });
    }

    /// Drops work that has not started for assets outside the directory the
    /// user is currently viewing. Active reads are allowed to finish so cache
    /// and projection transitions remain consistent.
    pub(crate) fn clear_pending_outside_directory(
        &self,
        directory: &crate::resources::MediaScope,
    ) -> usize {
        let mut work = self.work.0.lock().expect("metadata queue lock poisoned");
        work.active_directory = Some(directory.to_owned());
        let removed = work.remove_pending(|key| !directory.contains(&key.path));
        let waiters = work.take_warm_waiters();
        drop(work);
        let count = removed.len();
        drop(removed);
        resume_warming(waiters);
        count
    }

    pub fn debug_snapshot(&self) -> Option<DebugQueueState> {
        let work = self.work.0.try_lock().ok()?;
        let pending = work
            .pending
            .entries()
            .map(|(key, request, priority)| metadata_debug_item(key, request, priority))
            .collect::<Vec<_>>();
        let active = work
            .active
            .iter()
            .map(|(key, request)| {
                let request = request.try_lock().ok()?;
                Some(metadata_debug_item(key, &request, request.priority))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(DebugQueueState {
            name: "metadata".into(),
            concurrency: 2,
            pending,
            active,
        })
    }

    pub fn request_details(
        &self,
        app: &CoreRuntime,
        path: PathBuf,
        priority: MetadataRequestPriority,
    ) -> Result<Receiver<AssetDetailsResult>, String> {
        if app.is_stopping() {
            return Err("application is shutting down".into());
        }
        let asset = self
            .files
            .get_asset(&path)
            .map_err(|error| error.to_string())?;
        let source = summary_metadata_source(&asset);
        let key = RequestKey {
            path: asset.path.clone(),
            source_revision: source.fingerprint.source_revision(),
            generation: self.request_generation.load(Ordering::Relaxed),
            path_generation: self.path_generation(&asset.path),
        };
        let (sender, receiver) = mpsc::channel();
        if let Some(cached) = self
            .details
            .read()
            .expect("metadata details lock poisoned")
            .get(&key.path)
            .filter(|cached| cached.key == key)
            .map(|cached| cached.result.clone())
        {
            let _ = sender.send(cached);
            return Ok(receiver);
        }
        self.enqueue(app, asset, source, priority, Some(sender))?;
        Ok(receiver)
    }

    fn enqueue(
        &self,
        app: &CoreRuntime,
        asset: AssetSummary,
        source: SummaryMetadataSource,
        priority: MetadataRequestPriority,
        detail_waiter: Option<Sender<AssetDetailsResult>>,
    ) -> Result<MetadataProjection, String> {
        let key = RequestKey {
            path: asset.path.clone(),
            source_revision: source.fingerprint.source_revision(),
            generation: self.request_generation.load(Ordering::Relaxed),
            path_generation: self.path_generation(&asset.path),
        };
        let path = key.path.clone();
        self.with_path_gate(&path, || {
            self.enqueue_admitted(
                Delivery { app, receipt: None },
                asset,
                key,
                source,
                priority,
                detail_waiter,
            )
        })
    }

    fn enqueue_admitted(
        &self,
        delivery: Delivery<'_>,
        asset: AssetSummary,
        key: RequestKey,
        source: SummaryMetadataSource,
        priority: MetadataRequestPriority,
        detail_waiter: Option<Sender<AssetDetailsResult>>,
    ) -> Result<MetadataProjection, String> {
        if !self.is_current(&key) {
            return Err("metadata request invalidated during admission".into());
        }
        if let Some(waiter) = &detail_waiter
            && let Some(cached) = self
                .details
                .read()
                .expect("metadata details lock poisoned")
                .get(&key.path)
                .filter(|cached| cached.key == key)
                .map(|cached| cached.result.clone())
        {
            let projection = cached.metadata_projection.clone();
            let _ = waiter.send(cached);
            return Ok(projection);
        }
        let mut work = self.work.0.lock().expect("metadata queue lock poisoned");
        if work.stopping {
            return Err("application is shutting down".into());
        }
        if work
            .active_directory
            .as_ref()
            .is_some_and(|directory| !directory.contains(&key.path))
        {
            return Err("metadata request left the active directory".into());
        }
        if let Some(active) = work.active.get(&key) {
            if let Some(waiter) = detail_waiter {
                let mut active = active
                    .lock()
                    .expect("active metadata request lock poisoned");
                active.detail_waiters.push(waiter);
                active.priority = active.priority.max(priority);
            }
            drop(work);
            return self
                .metadata
                .cached_projection(&asset, source.fingerprint)
                .ok_or_else(|| "active metadata request has no projection".to_owned());
        }
        if work.pending.contains_key(&key) {
            let waiters = detail_waiter.into_iter().collect::<Vec<_>>();
            let updated = work.pending.update_if_present(&key, priority, |current| {
                current.detail_waiters.extend(waiters);
            });
            debug_assert!(updated);
            drop(work);
            self.work.1.notify_all();
            return self
                .metadata
                .cached_projection(&asset, source.fingerprint)
                .ok_or_else(|| "pending metadata request has no projection".to_owned());
        }
        drop(work);

        let valid_at = self
            .projections
            .next_resource_revision()
            .map_err(|error| error.to_string())?;
        let observation = MetadataObservation::from_source(&asset, source, valid_at);
        if let Some(cached) = self
            .projections
            .metadata_projection(&asset.path, &key.source_revision)
            .map_err(|error| error.to_string())?
        {
            self.metadata.restore_projection(&observation, &cached);
        } else if let Some(cached) = self
            .projections
            .metadata_projection_for_asset(&asset)
            .map_err(|error| error.to_string())?
        {
            self.metadata.restore_projection(&observation, &cached);
        }
        let loading = self
            .projections
            .accept_metadata_projection(self.metadata.mark_observation_loading(&observation))
            .map_err(|error| error.to_string())?;
        let request = Request {
            receipt: delivery.receipt.clone(),
            asset,
            observation,
            detail_waiters: detail_waiter.into_iter().collect(),
            priority,
        };
        let mut work = self.work.0.lock().expect("metadata queue lock poisoned");
        if work.stopping
            || !self.is_current(&key)
            || work
                .active_directory
                .as_ref()
                .is_some_and(|directory| !directory.contains(&key.path))
        {
            return Err("metadata request invalidated during admission".into());
        }
        work.push_pending(key, request);
        drop(work);
        self.work.1.notify_all();
        delivery.projection(loading.clone());
        Ok(loading)
    }

    fn requeue_waiters(&self, app: &CoreRuntime, key: &RequestKey, request: &Arc<Mutex<Request>>) {
        let (waiters, priority) = {
            let mut work = self.work.0.lock().expect("metadata queue lock poisoned");
            work.active.remove(key);
            let mut request = request
                .lock()
                .expect("active metadata request lock poisoned");
            (
                std::mem::take(&mut request.detail_waiters),
                request.priority,
            )
        };
        if waiters.is_empty() || app.is_stopping() {
            return;
        }
        let Ok(asset) = self.files.get_asset(&key.path) else {
            return;
        };
        let source = summary_metadata_source(&asset);
        for waiter in waiters {
            let _ = self.enqueue(app, asset.clone(), source.clone(), priority, Some(waiter));
        }
    }

    fn process_request(
        &self,
        app: &CoreRuntime,
        key: &RequestKey,
        request: &Arc<Mutex<Request>>,
    ) -> bool {
        if !self.is_current(key) {
            return false;
        }
        let (asset, observation, needs_details, delivery) = {
            let request = request
                .lock()
                .expect("active metadata request lock poisoned");
            (
                request.asset.clone(),
                request.observation.clone(),
                !request.detail_waiters.is_empty(),
                Delivery {
                    app,
                    receipt: request.receipt.clone(),
                },
            )
        };
        if !needs_details {
            let read = self.metadata.read_editable_observation(&observation, || {
                let (collector, _) = self.tag_collection.as_ref()?;
                let source = observation
                    .source
                    .original
                    .as_ref()
                    .map(Source::from_observation)
                    .or_else(|| Source::read(&asset.path).ok())?;
                let facts = collector.cached_metadata(&asset.path, &source)?;
                (Source::read(&asset.path).ok().as_ref() == Some(&source)).then_some(facts.editable)
            });
            if !self.is_current(key) || !observation.source.current(&asset.path) {
                return false;
            }
            let candidate = match read {
                Ok((editable, projection)) => {
                    self.import_sidecar_tags(
                        &delivery,
                        &asset,
                        key,
                        &observation.source,
                        &editable,
                    );
                    projection
                }
                Err(error) => self
                    .metadata
                    .fail_observation(&observation, error.to_string()),
            };
            if app.is_stopping() {
                return true;
            }
            if !self.is_current(key) {
                return false;
            }
            let projection = match self.projections.accept_metadata_projection(candidate) {
                Ok(projection) => projection,
                Err(error) => {
                    eprintln!("failed to persist metadata projection: {error}");
                    self.metadata
                        .fail_observation(&observation, error.to_string())
                }
            };
            if projection.error.as_deref() != Some("invalidated") {
                delivery.projection(projection);
            }
            let should_upgrade = {
                let mut work = self.work.0.lock().expect("metadata queue lock poisoned");
                let should_upgrade = !request
                    .lock()
                    .expect("active metadata request lock poisoned")
                    .detail_waiters
                    .is_empty();
                if !should_upgrade {
                    work.active.remove(key);
                }
                should_upgrade
            };
            if !should_upgrade {
                return true;
            }
        }

        let tag_source = self.tag_collection.as_ref().and_then(|(collector, _)| {
            let source = observation
                .source
                .original
                .as_ref()
                .map(Source::from_observation)
                .or_else(|| Source::read(&asset.path).ok())?;
            Some((collector, collector.roots_revision().ok()?, source))
        });
        let cached = tag_source.as_ref().and_then(|(collector, _, source)| {
            let facts = collector.cached_metadata(&asset.path, source)?;
            (Source::read(&asset.path).ok().as_ref() == Some(source)).then_some(facts)
        });
        let cache_hit = cached.is_some();
        let (dimensions, native) = cached.map_or_else(
            || EmbeddedMetadata::read(&asset),
            |facts| (facts.dimensions(), Ok(facts)),
        );
        let (document, native) = match native {
            Ok(facts) => (
                observation.source.with_sidecar(Ok(facts.document())),
                Some(facts),
            ),
            Err(error) => (observation.source.with_sidecar(Err(error.into())), None),
        };
        if app.is_stopping() {
            return true;
        }
        if !self.is_current(key) || !observation.source.current(&asset.path) {
            return false;
        }
        if let Some((_, revision, source)) = &tag_source {
            self.collect_tags(
                &delivery,
                &asset,
                key,
                if cache_hit {
                    EmbeddedInput::Deferred
                } else {
                    EmbeddedInput::Observed(source, native.as_ref())
                },
                observation.source.sidecar(),
                Some(*revision),
            );
        }
        if self.tag_collection.is_none()
            && let Ok(document) = &document
        {
            self.import_sidecar_tags(
                &delivery,
                &asset,
                key,
                &observation.source,
                &document.editable,
            );
        }
        let candidate = match &document {
            Ok(document) => self
                .metadata
                .project_editable(&observation, &document.editable),
            Err(error) => self
                .metadata
                .fail_observation(&observation, error.to_string()),
        };
        let projection = match self.projections.accept_metadata_projection(candidate) {
            Ok(projection) => projection,
            Err(error) => {
                eprintln!("failed to persist metadata projection: {error}");
                self.metadata
                    .fail_observation(&observation, error.to_string())
            }
        };
        let details = build_asset_details(asset, dimensions, document);
        let result = AssetDetailsResult {
            details,
            metadata_projection: projection.clone(),
        };
        self.details
            .write()
            .expect("metadata details lock poisoned")
            .insert(
                key.path.clone(),
                CachedDetails {
                    key: key.clone(),
                    result: result.clone(),
                },
            );
        if projection.error.as_deref() != Some("invalidated") {
            delivery.projection(projection);
        }
        let waiters = {
            let mut work = self.work.0.lock().expect("metadata queue lock poisoned");
            let waiters = std::mem::take(
                &mut request
                    .lock()
                    .expect("active metadata request lock poisoned")
                    .detail_waiters,
            );
            work.active.remove(key);
            waiters
        };
        for waiter in waiters {
            let _ = waiter.send(result.clone());
        }
        true
    }

    fn spawn_worker(&self, app: CoreRuntime, name: &str, minimum: MetadataRequestPriority) {
        let queue = self.clone();
        app.clone()
            .spawn_named(name.into(), move || {
                loop {
                    let (key, request, bytes, waiters) = {
                        let mut work = queue.work.0.lock().expect("metadata queue lock poisoned");
                        loop {
                            if app.is_stopping() || work.stopping {
                                return;
                            }
                            if let Some((key, request)) = work.pop_pending(minimum) {
                                let bytes = request.observation.source.xmp_capacity();
                                let request = Arc::new(Mutex::new(request));
                                work.active.insert(key.clone(), Arc::clone(&request));
                                break (key, request, bytes, work.take_warm_waiters());
                            }
                            work = queue
                                .work
                                .1
                                .wait(work)
                                .expect("metadata queue lock poisoned");
                        }
                    };
                    resume_warming(waiters);
                    let current = queue
                        .with_path_gate(&key.path, || queue.process_request(&app, &key, &request));
                    if !current {
                        queue.requeue_waiters(&app, &key, &request);
                    }
                    // Cover the active read, late upgrades and stale-result
                    // retries. Release outside both the path and queue locks.
                    drop(request);
                    if bytes != 0 {
                        let waiters = {
                            let mut work =
                                queue.work.0.lock().expect("metadata queue lock poisoned");
                            work.retained_xmp_bytes = work.retained_xmp_bytes.saturating_sub(bytes);
                            work.take_warm_waiters()
                        };
                        resume_warming(waiters);
                    }
                }
            })
            .expect("failed to start metadata projection worker");
    }
}

fn metadata_debug_item(
    key: &RequestKey,
    request: &Request,
    priority: MetadataRequestPriority,
) -> DebugQueueItem {
    DebugQueueItem {
        key: format!("{}:{}", key.path.display(), key.generation),
        path: Some(key.path.clone()),
        root_path: None,
        stage: if request.detail_waiters.is_empty() {
            "summary".into()
        } else {
            "details".into()
        },
        priority: format!("{priority:?}").to_lowercase(),
        rank: None,
        consumers: request.detail_waiters.len().max(1),
        pending_count: None,
        asset_count: None,
        directory_count: None,
    }
}

fn build_asset_details(
    mut asset: AssetSummary,
    dimensions: Option<(u32, u32)>,
    document: Result<MetadataDocument, crate::metadata::MetadataError>,
) -> AssetDetails {
    let sidecar_path = asset
        .has_sidecar
        .then(|| crate::files::sidecar_path(&asset.path));
    let (capture_metadata, focus_info, embedded_keywords, embedded_hierarchical_keywords) =
        document.as_ref().map_or_default(|document| {
            (
                document.capture.clone(),
                document.focus.clone(),
                document.embedded_editable.keywords.clone(),
                document.embedded_editable.hierarchical_keywords.clone(),
            )
        });
    let (metadata, metadata_capability) = metadata_for_details(
        asset.kind,
        asset.has_sidecar,
        document.map(|document| document.editable),
    );
    asset.rating = metadata.rating;
    asset.color_label.clone_from(&metadata.color_label);
    asset.pick_label = metadata.pick_label;
    AssetDetails {
        asset,
        width: dimensions.map(|(width, _)| width),
        height: dimensions.map(|(_, height)| height),
        metadata,
        embedded_keywords,
        embedded_hierarchical_keywords,
        metadata_capability,
        sidecar_path,
        capture_metadata,
        focus_info,
    }
}

/// The native engine reads embedded metadata; sidecars override it. ExifTool
/// remains an optional write capability for explicit embedded synchronization.
fn metadata_for_details(
    _kind: AssetKind,
    has_sidecar: bool,
    result: Result<EditableMetadata, crate::metadata::MetadataError>,
) -> (EditableMetadata, MetadataCapability) {
    let provider = if has_sidecar {
        MetadataProvider::Sidecar
    } else {
        MetadataProvider::Native
    };
    match result {
        Ok(metadata) => (
            metadata,
            MetadataCapability {
                provider,
                readable: true,
                writable: true,
                detail: None,
            },
        ),
        Err(error) => (
            EditableMetadata::default(),
            MetadataCapability {
                provider,
                readable: false,
                writable: true,
                detail: Some(error.to_string()),
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_can_finish_while_another_path_blocks_the_background_worker() {
        check_warming_backlog(MetadataQueue::SUMMARY_BATCH, None);
    }

    #[test]
    fn pending_xmp_pauses_warming_through_active_reads_and_wakes_on_shutdown() {
        let mut sidecar =
            br#"<rdf:Description xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
            xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4"/>"#
                .to_vec();
        sidecar.resize(MetadataQueue::SUMMARY_XMP_BYTES + 1, b' ');
        check_warming_backlog(1, Some(&sidecar));
    }

    fn check_warming_backlog(batch: usize, sidecar: Option<&[u8]>) {
        use std::time::{Duration, Instant};
        let root = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let blocked = root.path().join("blocked.jpg");
        let selected = root.path().join("selected.jpg");
        for path in [&blocked, &selected] {
            image::RgbImage::new(8, 8).save(path).unwrap();
        }
        let (runtime, events) = CoreRuntime::channel();
        let store = Arc::new(crate::storage::Store::in_memory().unwrap());
        let queue = MetadataQueue::new(
            runtime.clone(),
            Arc::new(FsCatalog::default()),
            MetadataFacade::default(),
            Arc::new(ResourceProjections::new(Arc::clone(&store))),
            Arc::new(Tags::new(store)),
            None,
        );
        let timeout = Duration::from_secs(3);
        // The caller holds the path gate until it has inspected the claim.
        let claim_background = |blocked: &Path| {
            let (tx, rx) = mpsc::channel();
            let asset = queue.files.get_asset(blocked).unwrap();
            let source = summary_metadata_source(&asset);
            let key = RequestKey {
                path: blocked.to_owned(),
                source_revision: source.fingerprint.source_revision(),
                generation: 0,
                path_generation: 0,
            };
            queue
                .enqueue_admitted(
                    Delivery {
                        app: &runtime,
                        receipt: None,
                    },
                    asset,
                    key.clone(),
                    source,
                    MetadataRequestPriority::Background,
                    Some(tx),
                )
                .unwrap();
            let deadline = Instant::now() + timeout;
            while !queue.work.0.lock().unwrap().active.contains_key(&key) {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            rx
        };
        let (background, resumed, _interest) = queue.with_path_gate(&blocked, || {
            let rx = claim_background(&blocked);
            // Loading is delivered even while the reader is blocked. No
            // consumer needs to drain projection events to release this wait.
            let warm = |directory: &Path, start: usize| {
                let paths = (start..start + batch)
                    .map(|i| {
                        let path = directory.join(format!("{i}.jpg"));
                        std::fs::copy(&selected, &path).unwrap();
                        if let Some(bytes) = sidecar {
                            std::fs::write(crate::files::sidecar_path(&path), bytes).unwrap();
                        }
                        path
                    })
                    .collect();
                let projections = queue
                    .request_summaries(&runtime, paths, MetadataRequestPriority::Background)
                    .unwrap();
                assert_eq!(projections.len(), batch);
                assert!(
                    projections
                        .iter()
                        .all(|p| p.status == ResourceLoadStatus::Loading)
                );
            };
            let (wake, resumed) = mpsc::channel();
            let pause = || {
                let wake = wake.clone();
                queue.defer_warming(move || wake.send(()).unwrap())
            };
            if sidecar.is_none() {
                warm(root.path(), 0);
                assert!(pause().is_none());
            }
            warm(elsewhere.path(), batch);
            assert_eq!(queue.warming_batch_full(), sidecar.is_some());
            if let Some(bytes) = sidecar {
                let pending = || {
                    let work = queue.work.0.lock().unwrap();
                    (work.pending.len(), work.retained_xmp_bytes)
                };
                let before = pending();
                assert_eq!(before.0, 1);
                assert!(before.1 >= bytes.len());
                // A visible reader can join the pending read without charging
                // a second snapshot or requiring a warm wake.
                queue
                    .request_summaries(
                        &runtime,
                        vec![elsewhere.path().join(format!("{batch}.jpg"))],
                        MetadataRequestPriority::Visible,
                    )
                    .unwrap();
                assert_eq!(pending(), before);
            } else {
                assert_eq!(queue.work.0.lock().unwrap().pending.len(), 2 * batch);
            }
            drop(pause().unwrap()); // The old view has gone away.
            let _current = pause().unwrap();
            assert!(resumed.try_recv().is_err());
            assert_eq!(
                queue.clear_pending_outside_directory(&crate::resources::MediaScope {
                    base: root.path().to_owned(),
                    recursive: false,
                }),
                batch
            );
            resumed.recv_timeout(timeout).unwrap();
            assert!(resumed.try_recv().is_err());
            assert_eq!(queue.work.0.lock().unwrap().retained_xmp_bytes, 0);
            assert!(!queue.warming_batch_full());
            assert!(pause().is_none());
            warm(root.path(), 2 * batch);
            let interest = pause().unwrap();
            let foreground = queue
                .request_details(
                    &runtime,
                    selected.clone(),
                    MetadataRequestPriority::Selected,
                )
                .unwrap();
            assert_eq!(
                foreground.recv_timeout(timeout).unwrap().details.asset.path,
                selected
            );
            assert!(rx.try_recv().is_err());
            assert!(resumed.try_recv().is_err());
            (rx, resumed, interest)
        });
        assert_eq!(
            background.recv_timeout(timeout).unwrap().details.asset.path,
            blocked
        );
        resumed.recv_timeout(timeout).unwrap();
        assert!(queue.work.0.lock().unwrap().pending.len() <= MetadataQueue::SUMMARY_BATCH);
        assert_eq!(queue.work.0.lock().unwrap().retained_xmp_bytes, 0);
        assert!(!queue.warming_batch_full());
        if let Some(bytes) = sidecar {
            let path = root.path().join(format!("{}.jpg", 2 * batch));
            loop {
                if let CoreEvent::MetadataProjectionUpdated(projection, _) =
                    events.recv_timeout(timeout).unwrap()
                    && projection.path == path
                    && projection.status != ResourceLoadStatus::Loading
                {
                    assert_eq!(projection.status, ResourceLoadStatus::Ready);
                    assert_eq!(projection.rating, Some(4));
                    break;
                }
            }

            // A reader can hold a packet even with nothing left in the queue.
            // Check both completion and shutdown while the gate is still held.
            for stop in [false, true] {
                let held = root.path().join(format!("held-{stop}.jpg"));
                std::fs::copy(&selected, &held).unwrap();
                std::fs::write(crate::files::sidecar_path(&held), bytes).unwrap();
                let (done, woke, _interest) = queue.with_path_gate(&held, || {
                    let done = claim_background(&held);
                    assert!(queue.work.0.lock().unwrap().pending.is_empty());
                    assert!(queue.warming_batch_full());
                    let (wake, woke) = mpsc::channel();
                    let interest = queue.defer_warming(move || wake.send(()).unwrap()).unwrap();
                    assert!(woke.try_recv().is_err());
                    if stop {
                        runtime.stop();
                        woke.recv_timeout(timeout).unwrap();
                    }
                    (done, woke, interest)
                });
                if !stop {
                    assert_eq!(done.recv_timeout(timeout).unwrap().details.asset.path, held);
                    woke.recv_timeout(timeout).unwrap();
                }
                assert!(woke.try_recv().is_err());
                assert!(!queue.warming_batch_full());
            }
        }
        assert!(runtime.shutdown(timeout));
        assert_eq!(queue.work.0.lock().unwrap().retained_xmp_bytes, 0);
    }

    #[test]
    fn invalidated_pending_details_are_reobserved_and_waiters_are_released() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("photo.jpg");
        image::RgbImage::new(8, 8).save(&path).unwrap();
        let runtime = CoreRuntime::default();
        let files = Arc::new(FsCatalog::default());
        let metadata = MetadataFacade::default();
        metadata
            .patch_metadata(
                &path,
                AssetKind::Jpeg,
                &crate::metadata::types::MetadataPatch {
                    rating: Some(Some(1)),
                    ..crate::metadata::types::MetadataPatch::default()
                },
            )
            .unwrap();
        let store = Arc::new(crate::storage::Store::in_memory().unwrap());
        let projections = Arc::new(ResourceProjections::new(Arc::clone(&store)));
        let queue = MetadataQueue::new(
            runtime.clone(),
            Arc::clone(&files),
            metadata.clone(),
            Arc::clone(&projections),
            Arc::new(Tags::new(store)),
            None,
        );
        let asset = files.get_asset(&path).unwrap();
        let key = RequestKey {
            path: path.clone(),
            source_revision: summary_metadata_source(&asset)
                .fingerprint
                .source_revision(),
            generation: 0,
            path_generation: 0,
        };
        let observation =
            metadata.observe_asset_at(&asset, projections.next_resource_revision().unwrap());
        metadata
            .patch_metadata(
                &path,
                AssetKind::Jpeg,
                &crate::metadata::types::MetadataPatch {
                    rating: Some(Some(5)),
                    ..crate::metadata::types::MetadataPatch::default()
                },
            )
            .unwrap();
        let (sender, receiver) = mpsc::channel();
        let window = EditRefreshWindow::new(&runtime, 1);
        let receipt = window.reserve(size_of::<MetadataProjection>()).unwrap();
        let outstanding = Arc::downgrade(&receipt);
        {
            let mut work = queue.work.0.lock().unwrap();
            work.push_pending(
                key,
                Request {
                    receipt: Some(receipt),
                    asset,
                    observation,
                    detail_waiters: vec![sender],
                    priority: MetadataRequestPriority::Selected,
                },
            );
            queue.invalidate_path(&path);
        }
        assert_eq!(queue.request_generation.load(Ordering::Relaxed), 0);
        queue.work.1.notify_one();
        let result = receiver
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        assert_eq!(result.details.metadata.rating, Some(5));
        assert_eq!(result.metadata_projection.rating, Some(5));
        assert!(runtime.shutdown(std::time::Duration::from_secs(3)));
        assert!(outstanding.upgrade().is_none());
    }

    #[test]
    fn summaries_import_sidecar_markings_and_tags_without_native_image_metadata() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("rated.HIF");
        std::fs::write(&path, b"unreadable image metadata").unwrap();
        let sidecar = directory.path().join("rated.xmp");
        let xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
          <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
            <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/"
              xmlns:dc="http://purl.org/dc/elements/1.1/"
              xmlns:lr="http://ns.adobe.com/lightroom/1.0/" xmp:Rating="3">
              <dc:subject><rdf:Bag><rdf:li>腋</rdf:li></rdf:Bag></dc:subject>
              <lr:hierarchicalSubject><rdf:Bag><rdf:li>xp|腋</rdf:li></rdf:Bag></lr:hierarchicalSubject>
            </rdf:Description>
          </rdf:RDF>
        </x:xmpmeta>"#;
        std::fs::write(&sidecar, xml).unwrap();
        let (runtime, events) = CoreRuntime::channel();
        let store = Arc::new(crate::storage::Store::in_memory().unwrap());
        let tags = Arc::new(Tags::new(store.clone()));
        let projections = Arc::new(ResourceProjections::new(store));
        let queue = MetadataQueue::new(
            runtime.clone(),
            Arc::new(FsCatalog::default()),
            MetadataFacade::default(),
            projections,
            tags.clone(),
            None,
        );
        queue
            .request_summaries(
                &runtime,
                vec![path.clone()],
                MetadataRequestPriority::Visible,
            )
            .unwrap();
        let mut imported = false;
        loop {
            match events
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap()
            {
                CoreEvent::AssetTagsUpdated(updated, _) => {
                    assert_eq!(updated, path);
                    imported = true;
                }
                CoreEvent::MetadataProjectionUpdated(projection, _)
                    if projection.status != ResourceLoadStatus::Loading =>
                {
                    assert_eq!(projection.status, ResourceLoadStatus::Ready);
                    assert_eq!(projection.rating, Some(3));
                    break;
                }
                _ => {}
            }
        }
        assert!(imported);
        let assignments = tags
            .asset_tag_assignments(std::slice::from_ref(&path))
            .unwrap();
        let assigned = assignments
            .iter()
            .filter(|item| item.assigned_count > 0)
            .collect::<Vec<_>>();
        assert_eq!(assigned.len(), 1);
        assert_eq!(assigned[0].tag.path, "xp|腋");
        let cached = queue
            .request_summaries(
                &runtime,
                vec![path.clone()],
                MetadataRequestPriority::Visible,
            )
            .unwrap();
        assert_eq!(cached[0].rating, Some(3));
        assert!(
            !events
                .try_iter()
                .any(|event| matches!(event, CoreEvent::AssetTagsUpdated(..)))
        );

        // Selecting the same file must retain its sidecar markings even when
        // the embedded capture metadata cannot be read.
        let details = queue
            .request_details(&runtime, path.clone(), MetadataRequestPriority::Selected)
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        assert_eq!(details.metadata_projection.rating, Some(3));
        assert_eq!(details.details.metadata.rating, Some(3));
        assert!(details.details.metadata_capability.readable);
        assert_eq!(std::fs::read_to_string(sidecar).unwrap(), xml);
        assert_eq!(std::fs::read(path).unwrap(), b"unreadable image metadata");
        assert!(runtime.shutdown(std::time::Duration::from_secs(3)));
    }

    #[test]
    fn cached_summary_still_imports_sidecar_tags() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("cached.HIF");
        std::fs::write(&path, b"source").unwrap();
        std::fs::write(directory.path().join("cached.xmp"),
            r#"<rdf:Description xmp:Rating="5"><dc:subject><rdf:Bag><rdf:li>cached tag</rdf:li></rdf:Bag></dc:subject></rdf:Description>"#).unwrap();
        let (runtime, events) = CoreRuntime::channel();
        let files = Arc::new(FsCatalog::default());
        let store = Arc::new(crate::storage::Store::in_memory().unwrap());
        let tags = Arc::new(Tags::new(store.clone()));
        let projections = Arc::new(ResourceProjections::new(store));
        let metadata = MetadataFacade::default();
        let observation = metadata.observe_asset(&files.get_asset(&path).unwrap());
        projections
            .accept_metadata_projection(metadata.read_summary_observation(&observation).unwrap())
            .unwrap();
        let queue = MetadataQueue::new(
            runtime.clone(),
            files,
            metadata,
            projections,
            tags.clone(),
            None,
        );
        let snapshots = queue
            .request_summaries(
                &runtime,
                vec![path.clone()],
                MetadataRequestPriority::Visible,
            )
            .unwrap();
        assert_eq!(snapshots[0].rating, Some(5));
        assert!(
            events
                .try_iter()
                .any(|event| matches!(event, CoreEvent::AssetTagsUpdated(..)))
        );
        assert!(
            tags.asset_tag_assignments(&[path])
                .unwrap()
                .iter()
                .any(|item| item.tag.name == "cached tag" && item.assigned_count == 1)
        );
        assert!(runtime.shutdown(std::time::Duration::from_secs(3)));
    }

    #[test]
    fn blocked_admission_does_not_hold_the_queue_or_delay_stop() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("waiting.jpg");
        std::fs::write(&path, b"source").unwrap();
        let runtime = CoreRuntime::default();
        let files = Arc::new(FsCatalog::default());
        let asset = files.get_asset(&path).unwrap();
        let store = Arc::new(crate::storage::Store::in_memory().unwrap());
        let projections = Arc::new(ResourceProjections::new(store.clone()));
        let queue = MetadataQueue::new(
            runtime.clone(),
            files,
            MetadataFacade::new(None),
            projections,
            Arc::new(Tags::new(store.clone())),
            None,
        );
        let writer = store.write();
        let admission_queue = queue.clone();
        let admission_runtime = runtime.clone();
        let (finished, result) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let source = summary_metadata_source(&asset);
            finished
                .send(admission_queue.enqueue(
                    &admission_runtime,
                    asset,
                    source,
                    MetadataRequestPriority::Selected,
                    None,
                ))
                .unwrap();
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            if queue
                .paths
                .try_lock()
                .is_ok_and(|paths| paths.values().any(|state| state.gate.strong_count() > 0))
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "admission did not start"
            );
            std::thread::yield_now();
        }
        // A worker may briefly hold the queue lock while entering its wait.
        // Admission must allow a snapshot while the writer remains blocked.
        while queue.debug_snapshot().is_none() {
            assert!(
                std::time::Instant::now() < deadline,
                "queue remained locked during admission"
            );
            std::thread::yield_now();
        }
        let stopping_runtime = runtime.clone();
        let (stopped, stop_complete) = mpsc::channel();
        let stopper = std::thread::spawn(move || {
            stopping_runtime.stop();
            stopped.send(()).unwrap();
        });
        stop_complete
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        drop(writer);
        assert!(
            result
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap()
                .is_err()
        );
        worker.join().unwrap();
        stopper.join().unwrap();
        assert!(runtime.shutdown(std::time::Duration::from_secs(2)));
    }

    #[test]
    fn asset_details_do_not_require_the_optional_exiftool_worker() {
        let (metadata, capability) = metadata_for_details(
            AssetKind::Heif,
            false,
            Err(crate::metadata::MetadataError::EmbeddedWorkerUnavailable),
        );

        assert_eq!(metadata, EditableMetadata::default());
        assert_eq!(capability.provider, MetadataProvider::Native);
        assert!(!capability.readable);
        assert!(capability.writable);
        assert!(capability.detail.is_some());
    }

    #[test]
    fn metadata_read_error_does_not_masquerade_as_missing_provider() {
        let (_, capability) = metadata_for_details(
            AssetKind::Heif,
            false,
            Err(crate::metadata::MetadataError::Read("invalid XMP".into())),
        );

        assert!(!capability.readable);
        assert!(capability.writable);
    }
}
