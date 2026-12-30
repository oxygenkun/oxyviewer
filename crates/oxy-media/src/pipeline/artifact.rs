//! Helpers shared by preview artifact pipelines.

use crate::publication::ArtifactDelivery;
use crate::types::{AssetKind, PreviewKind, PreviewResult, RenderLevel};
use crate::{
    MediaError,
    cache::{
        ArtifactPresentation, ArtifactRequirement, CacheColorState, CacheRequest,
        DetailRequirement, DiskMediaCache, ImageOrigin, MEDIA_CACHE_POLICY_REVISION, MediaCache,
        OrientationRequirement, OrientationState, PendingArtifact, PixelDimensions,
        PresentationRequirement, Satisfaction, SharpeningState, SourceRevision, VariantIdentity,
    },
};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ops::Deref,
    path::Path,
    sync::{Arc, Condvar, Mutex, OnceLock, mpsc::Receiver},
    time::{Duration, Instant},
};

thread_local! {
    static APP_PUBLICATION: Cell<bool> = const { Cell::new(false) };
    static APP_COMPLETIONS: RefCell<Vec<Receiver<crate::publication::PersistenceCompletion>>> =
        const { RefCell::new(Vec::new()) };
}

const MAX_RUNNING_WORK_RECORDS: usize = 64;
static RUNNING_WORK: OnceLock<Mutex<VecDeque<Arc<RunningWork>>>> = OnceLock::new();

struct RunningWork {
    key: String,
    cache_root: std::path::PathBuf,
    promise: CacheRequest,
    cache_generation: u64,
    #[cfg(any(target_os = "macos", windows))]
    staged_waiters: Mutex<StagedWaiters>,
    state: Mutex<RunningWorkState>,
    ready: Condvar,
}

enum RunningWorkState {
    Pending,
    Ready(Box<PreviewResult>),
    Failed,
}

enum WorkRole {
    Producer(Arc<RunningWork>),
    Waiter(Arc<RunningWork>),
    Uncoordinated,
}

// A failed record can outlive both calls. Only a live waiter owns its
// slot. A new prefetch must never claim the foreground receiver's slot.
#[cfg(any(target_os = "macos", windows))]
type StagedWaiter = Mutex<Option<StagedJpeg>>;

#[cfg(any(target_os = "macos", windows))]
#[derive(Default)]
struct StagedWaiters {
    foreground: Option<std::sync::Weak<StagedWaiter>>,
    raw_neighbor: std::sync::Weak<StagedWaiter>,
}

#[cfg(any(target_os = "macos", windows))]
pub(super) struct StagedJpeg {
    generation: u64,
    pub(super) output: BackendOutput,
    pub(super) trace_job: Option<u64>,
    pub(super) facts: Option<Box<crate::types::ArtifactFacts>>,
}

#[cfg(any(target_os = "macos", windows))]
pub(super) struct NativeStage {
    priority: crate::decode_control::DecodePriority,
    producer: std::cell::OnceCell<Arc<RunningWork>>,
    receiver: std::cell::OnceCell<Arc<StagedWaiter>>,
}

#[cfg(any(target_os = "macos", windows))]
impl NativeStage {
    pub(super) fn new(priority: crate::decode_control::DecodePriority) -> Self {
        Self {
            priority,
            producer: Default::default(),
            receiver: Default::default(),
        }
    }

    fn register(&self, role: &WorkRole, request: &CacheRequest, root: &Path) {
        use crate::decode_control::DecodePriority;
        // Both a quick return and advancing towards the same RAW can
        // overlap a cancelled native call for that exact development.
        let raw_full = !request.allow_interim
            && request.detail == DetailRequirement::NativeDetail
            && matches!(
                request.artifact,
                ArtifactRequirement::ExactVariant {
                    origin: ImageOrigin::RawSensor,
                    ..
                }
            );
        match (self.priority, role) {
            (priority, WorkRole::Producer(work))
                if priority == DecodePriority::Background
                    || (priority == DecodePriority::Foreground && raw_full) =>
            {
                self.producer.get_or_init(|| Arc::clone(work));
            }
            (priority, WorkRole::Waiter(work))
                if work.cache_root == root && work.promise == *request =>
            {
                let mut waiters = work
                    .staged_waiters
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let slot = || Arc::downgrade(self.receiver.get_or_init(Default::default));
                if priority == DecodePriority::Foreground
                    && waiters
                        .foreground
                        .as_ref()
                        .is_none_or(|slot| slot.strong_count() == 0)
                {
                    waiters.foreground = Some(slot());
                } else if priority == DecodePriority::Background && raw_full {
                    waiters.raw_neighbor = slot();
                }
            }
            _ => {}
        }
    }

    // Selection can retire a neighbor before its foreground request arrives.
    // Only a previously registered receiver can prove that handoff ended.
    #[cfg(any(target_os = "macos", test))]
    pub(super) fn receiver_left(&self) -> bool {
        self.producer.get().is_some_and(|work| {
            work.staged_waiters
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .foreground
                .as_ref()
                .is_some_and(|slot| slot.strong_count() == 0)
        })
    }

    fn recipient(&self, generation: u64) -> Option<Arc<StagedWaiter>> {
        let work = self
            .producer
            .get()
            .filter(|work| work.cache_generation == generation)?;
        {
            let waiters = work
                .staged_waiters
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let foreground = waiters
                .foreground
                .as_ref()
                .and_then(std::sync::Weak::upgrade);
            if foreground.is_none()
                && self.priority == crate::decode_control::DecodePriority::Background
            {
                waiters.raw_neighbor.upgrade()
            } else {
                foreground
            }
        }
    }

    // Never hold a strong reference while the WIC producer encodes. A waiter
    // leaving must still be able to cancel the remaining scanlines.
    #[cfg(any(windows, test))]
    pub(super) fn has_recipient(&self, generation: u64) -> bool {
        self.recipient(generation).is_some()
    }

    pub(super) fn offer(
        &self,
        generation: u64,
        output: BackendOutput,
        trace_job: Option<u64>,
        facts: Option<crate::types::ArtifactFacts>,
    ) {
        if let Some(slot) = self.recipient(generation) {
            let staged = StagedJpeg {
                facts: facts.map(Box::new),
                generation,
                output,
                trace_job,
            };
            *slot
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(staged);
        }
    }

    pub(super) fn take(&self, generation: u64) -> Option<StagedJpeg> {
        let staged = self
            .receiver
            .get()?
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()?;
        (staged.generation == generation).then_some(staged)
    }
}

struct RunningWorkProducerGuard {
    work: Arc<RunningWork>,
    finished: bool,
}

impl RunningWorkProducerGuard {
    fn new(work: Arc<RunningWork>) -> Self {
        Self {
            work,
            finished: false,
        }
    }

    fn finish(&mut self, outcome: &Result<PreviewResult, MediaError>) {
        let mut state = self
            .work
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *state = match outcome {
            Ok(result) => RunningWorkState::Ready(Box::new(result.clone())),
            Err(_) => RunningWorkState::Failed,
        };
        self.finished = true;
        self.work.ready.notify_all();
    }
}

impl Drop for RunningWorkProducerGuard {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        *self
            .work
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = RunningWorkState::Failed;
        self.work.ready.notify_all();
    }
}

pub(crate) fn with_app_publication<T>(
    operation: impl FnOnce() -> T,
) -> (T, Vec<Receiver<crate::publication::PersistenceCompletion>>) {
    APP_PUBLICATION.with(|mode| {
        let previous = mode.replace(true);
        APP_COMPLETIONS.with(|completions| completions.borrow_mut().clear());
        let result = operation();
        let completions =
            APP_COMPLETIONS.with(|completions| std::mem::take(&mut *completions.borrow_mut()));
        mode.set(previous);
        (result, completions)
    })
}

fn record_completion(completion: Option<Receiver<crate::publication::PersistenceCompletion>>) {
    if let Some(completion) = completion {
        APP_COMPLETIONS.with(|completions| completions.borrow_mut().push(completion));
    }
}

pub(crate) fn register_original_resource(
    path: &Path,
    result: PreviewResult,
    cancellation: &crate::control::CancellationToken,
) -> Result<PreviewResult, MediaError> {
    if !APP_PUBLICATION.with(Cell::get) {
        return Ok(result);
    }
    publish_original(
        &crate::publication::shared_resource_registry(),
        path,
        result,
        || cancellation.is_cancelled(),
    )
}

impl PreviewResult {
    /// Only for a dispatcher reply, before it enters a projection. A direct
    /// raster has no persistence job. Even a running-work waiter registers
    /// its own original. Only Skipped output can reuse a producer's ID.
    pub fn is_direct_original(&self, source: AssetKind) -> bool {
        self.kind == PreviewKind::Original
            && self.persistence == Some(crate::types::MediaPersistence::NotApplicable)
            && matches!(source, AssetKind::Jpeg | AssetKind::Png | AssetKind::Webp)
    }

    /// An embedded interim can be a fresh registration of a cached thumbnail.
    /// The consuming Full request must guard its handoff to the projection.
    pub fn is_guarded_embedded_full(&self, source: AssetKind) -> bool {
        self.render_level == RenderLevel::Full
            && self.kind == PreviewKind::Embedded
            && matches!(source, AssetKind::Raw | AssetKind::Tiff)
    }
}

impl crate::publication::ResourceRegistry {
    /// End only the dispatcher's initial grace when Core rejects a result.
    /// A concurrent active hit refreshes grace under the same lock.
    pub fn release_unpublished_preview(&self, kind: AssetKind, result: &PreviewResult) {
        use crate::types::MediaPersistence;
        // Backpressure-skipped output can go directly to another waiter
        // without passing through active_hit and refreshing the deadline.
        let embedded = result.is_guarded_embedded_full(kind)
            && matches!(
                result.persistence,
                Some(MediaPersistence::Pending | MediaPersistence::Persisted)
            );
        if (result.is_direct_original(kind) || embedded)
            && let Some(resource) = &result.resource
        {
            self.release_initial_grace(&resource.resource_id);
        }
    }
}

fn publish_original(
    registry: &crate::publication::ResourceRegistry,
    path: &Path,
    mut result: PreviewResult,
    cancelled: impl Fn() -> bool,
) -> Result<PreviewResult, MediaError> {
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    let media_type = match path
        .extension()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        _ => "application/octet-stream",
    };
    let resource = registry.register_file(
        path,
        media_type,
        PixelDimensions {
            width: result.width,
            height: result.height,
        },
        ImageOrigin::PrimaryImage,
    )?;
    // register_file observes the source and can block. Only this fresh ID
    // is still private here, before any waiter or projection can receive it.
    if cancelled() {
        registry.release(&resource.descriptor.resource_id);
        return Err(MediaError::Cancelled);
    }
    result.resource = Some(crate::types::MediaResourceDescriptor {
        resource_id: resource.descriptor.resource_id,
        url: resource.descriptor.url,
        media_type: resource.descriptor.media_type,
    });
    result.satisfaction = Some(crate::types::MediaSatisfaction::Satisfied);
    result.persistence = Some(crate::types::MediaPersistence::NotApplicable);
    Ok(result)
}

pub(crate) struct BackendOutput {
    encoding: ArtifactEncoding,
    path: tempfile::TempPath,
    _lease: crate::cache::ArtifactLease,
}

impl BackendOutput {
    fn into_parts(self) -> (tempfile::TempPath, crate::cache::ArtifactLease) {
        (self.path, self._lease)
    }
}

impl Deref for BackendOutput {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.path
    }
}

impl AsRef<Path> for BackendOutput {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

pub(crate) enum ArtifactPreparation {
    Cached(Box<PreviewResult>),
    Generate { cache_generation: u64 },
}

pub(crate) struct ArtifactCache {
    cache: DiskMediaCache,
    source: SourceRevision,
    async_publication: bool,
    publisher: Option<Arc<crate::publication::ArtifactPublisher>>,
}

#[derive(Clone, Copy)]
pub(crate) enum ArtifactEncoding {
    Jpeg,
    Png,
}

impl ArtifactEncoding {
    fn media_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
        }
    }
    fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
        }
    }
}

impl ArtifactCache {
    pub(crate) fn new(path: &Path, cache_dir: &Path) -> Result<Self, MediaError> {
        // A fresh observation already binds the canonical path, identity,
        // length and timestamp to one handle. Don't reopen a network file
        // just to repeat it. Externally supplied revisions still need proof.
        Self::from_observed(SourceRevision::observe(path)?, cache_dir)
    }

    pub(crate) fn for_source_revision(
        source: SourceRevision,
        cache_dir: &Path,
    ) -> Result<Self, MediaError> {
        if SourceRevision::observe(&source.canonical_path)? != source {
            return Err(MediaError::StaleSourceRevision);
        }
        Self::from_observed(source, cache_dir)
    }

    fn from_observed(source: SourceRevision, cache_dir: &Path) -> Result<Self, MediaError> {
        let async_publication = APP_PUBLICATION.with(Cell::get);
        let cache = DiskMediaCache::new(cache_dir, 256)?;
        let publisher = async_publication
            .then(|| {
                crate::publication::shared_publisher(cache.root().parent().unwrap_or(cache.root()))
            })
            .transpose()?;
        Ok(Self {
            cache,
            source,
            async_publication,
            publisher,
        })
    }

    pub(crate) fn source_revision_id(&self) -> &str {
        &self.source.revision_id
    }

    pub(super) fn publishes_to_app(&self) -> bool {
        self.async_publication
    }

    #[cfg(any(target_os = "macos", windows))]
    pub(super) fn check_generation(&self, expected: u64) -> Result<(), MediaError> {
        if self.cache.generation()? != expected {
            return Err(MediaError::StaleCacheGeneration);
        }
        Ok(())
    }

    pub(crate) fn source_lock_key(&self, lane: &str) -> String {
        format!("{}:{lane}", self.source.revision_id)
    }

    /// Shares a bounded decoder-running promise and its produced UI result.
    /// The handoff does not depend on persistence reservation or queue state.
    pub(crate) fn coordinate_work(
        &self,
        request: &CacheRequest,
        level: RenderLevel,
        lane: &str,
        cancelled: impl Fn() -> bool,
        produce: impl FnOnce(u64) -> Result<PreviewResult, MediaError>,
    ) -> Result<PreviewResult, MediaError> {
        self.coordinate_staged_work(
            request,
            level,
            lane,
            cancelled,
            #[cfg(any(target_os = "macos", windows))]
            None,
            produce,
        )
    }

    pub(super) fn coordinate_staged_work(
        &self,
        request: &CacheRequest,
        level: RenderLevel,
        lane: &str,
        cancelled: impl Fn() -> bool,
        #[cfg(any(target_os = "macos", windows))] stage: Option<&NativeStage>,
        produce: impl FnOnce(u64) -> Result<PreviewResult, MediaError>,
    ) -> Result<PreviewResult, MediaError> {
        if cancelled() {
            return Err(MediaError::Cancelled);
        }
        let cache_generation = match self.prepare(request, level)? {
            ArtifactPreparation::Cached(result) => return Ok(*result),
            ArtifactPreparation::Generate { cache_generation } => cache_generation,
        };
        let lock_key = self.source_lock_key(lane);
        let work_key = format!("{}:{}", lock_key, self.cache.root().display());
        let role = running_work_role(&work_key, self.cache.root(), request, cache_generation);
        #[cfg(any(target_os = "macos", windows))]
        if let Some(stage) = stage {
            stage.register(&role, request, self.cache.root());
        }
        match role {
            WorkRole::Waiter(work) => {
                let mut state = work
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                loop {
                    match &*state {
                        RunningWorkState::Ready(result)
                            if result.satisfaction
                                != Some(crate::types::MediaSatisfaction::Interim) =>
                        {
                            let mut handoff = (**result).clone();
                            handoff.render_level = level;
                            handoff.satisfaction = Some(crate::types::MediaSatisfaction::Satisfied);
                            drop(state);
                            // A staged/encoded result is displayable before its
                            // persistence finishes. Re-enter the normal lookup
                            // path so every app waiter subscribes to that
                            // completion (or observes the committed artifact).
                            // Only backpressure-skipped output has neither.
                            return match self.prepare(request, level)? {
                                ArtifactPreparation::Cached(result) => Ok(*result),
                                ArtifactPreparation::Generate {
                                    cache_generation: _,
                                } if handoff.persistence
                                    == Some(crate::types::MediaPersistence::Skipped) =>
                                {
                                    Ok(handoff)
                                }
                                ArtifactPreparation::Generate { cache_generation } => {
                                    produce(cache_generation)
                                }
                            };
                        }
                        RunningWorkState::Ready(_) | RunningWorkState::Failed => break,
                        RunningWorkState::Pending => {
                            if cancelled() {
                                return Err(MediaError::Cancelled);
                            }
                            state = work
                                .ready
                                .wait_timeout(state, Duration::from_millis(10))
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .0;
                        }
                    }
                }
                drop(state);
                let lock = crate::decode_control::file_lock(&lock_key);
                let _guard = crate::decode_control::acquire_file_lock(&lock, &cancelled)?;
                match self.prepare(request, level)? {
                    ArtifactPreparation::Cached(result) => Ok(*result),
                    ArtifactPreparation::Generate { cache_generation } => produce(cache_generation),
                }
            }
            WorkRole::Uncoordinated => {
                let lock = crate::decode_control::file_lock(&lock_key);
                let _guard = crate::decode_control::acquire_file_lock(&lock, &cancelled)?;
                match self.prepare(request, level)? {
                    ArtifactPreparation::Cached(result) => Ok(*result),
                    ArtifactPreparation::Generate { cache_generation } => produce(cache_generation),
                }
            }
            WorkRole::Producer(work) => {
                let mut completion = RunningWorkProducerGuard::new(work);
                let lock = crate::decode_control::file_lock(&lock_key);
                let outcome = (|| {
                    let _guard = crate::decode_control::acquire_file_lock(&lock, &cancelled)?;
                    if cancelled() {
                        return Err(MediaError::Cancelled);
                    }
                    match self.prepare(request, level)? {
                        ArtifactPreparation::Cached(result) => Ok(*result),
                        ArtifactPreparation::Generate { cache_generation } => {
                            produce(cache_generation)
                        }
                    }
                })();
                completion.finish(&outcome);
                outcome
            }
        }
    }

    pub(crate) fn temporary_jpeg(&self) -> Result<BackendOutput, MediaError> {
        self.temporary_output(ArtifactEncoding::Jpeg)
    }

    pub(crate) fn temporary_output(
        &self,
        encoding: ArtifactEncoding,
    ) -> Result<BackendOutput, MediaError> {
        let directory = self.cache.staging_directory()?;
        let temporary = tempfile::Builder::new()
            .suffix(&format!(".{}", encoding.extension()))
            .tempfile_in(directory)?
            .into_temp_path();
        let lease = self.cache.lease_path(&temporary)?;
        std::fs::remove_file(&temporary)?;
        Ok(BackendOutput {
            encoding,
            path: temporary,
            _lease: lease,
        })
    }

    pub(crate) fn request(
        &self,
        detail: DetailRequirement,
        artifact: ArtifactRequirement,
        presentation: PresentationRequirement,
        allow_interim: bool,
    ) -> CacheRequest {
        CacheRequest {
            source_revision: self.source.clone(),
            detail,
            artifact,
            presentation,
            policy_revision: MEDIA_CACHE_POLICY_REVISION,
            allow_interim,
        }
    }

    /// A thumbnail derived from an existing JPEG only needs its input bytes.
    /// Keep the cache lease through the read without publishing the large image.
    pub(super) fn read_derivation(
        &self,
        request: &CacheRequest,
    ) -> Result<Option<(Vec<u8>, crate::types::ArtifactFacts)>, MediaError> {
        if let Some(publisher) = &self.publisher
            && let Some(hit) = publisher.read_active(request)?
        {
            return Ok(Some(hit));
        }
        let Some(hit) = self.cache.lookup(request)? else {
            return Ok(None);
        };
        let crate::cache::ArtifactLocation::Managed(path) = &hit.artifact.location else {
            unreachable!("pipeline cache lookup contains managed artifacts")
        };
        let bytes = if let Some(publisher) = &self.publisher {
            publisher.registry().read_cached_file(path)?
        } else {
            std::fs::read(path)?
        };
        Ok(Some((bytes, hit.artifact.facts)))
    }

    pub(crate) fn lookup(
        &self,
        request: &CacheRequest,
        level: RenderLevel,
    ) -> Result<Option<PreviewResult>, MediaError> {
        if self.async_publication
            && let Some(result) = self.lookup_active(request, level, ArtifactDelivery::AnyMatch)?
        {
            return Ok(Some(result));
        }
        self.cache
            .lookup(request)?
            .map(|hit| self.preview_from_hit(hit, level))
            .transpose()
    }

    /// Performs the common final cache recheck and captures the generation
    /// fence immediately before format-specific production starts.
    pub(crate) fn prepare(
        &self,
        request: &CacheRequest,
        level: RenderLevel,
    ) -> Result<ArtifactPreparation, MediaError> {
        self.prepare_candidates(request, &[], level)
    }

    /// Inspect one manifest for ordered representations and keep the same
    /// generation fence on a miss. Call again after acquiring a producer lock.
    pub(crate) fn prepare_candidates(
        &self,
        request: &CacheRequest,
        alternatives: &[CacheRequest],
        level: RenderLevel,
    ) -> Result<ArtifactPreparation, MediaError> {
        self.prepare_for_delivery(request, alternatives, level, ArtifactDelivery::AnyMatch)
    }

    pub(super) fn prepare_for_delivery(
        &self,
        request: &CacheRequest,
        alternatives: &[CacheRequest],
        level: RenderLevel,
        delivery: ArtifactDelivery,
    ) -> Result<ArtifactPreparation, MediaError> {
        if self.async_publication
            && let Some(result) = self.lookup_active(request, level, delivery)?
        {
            return Ok(ArtifactPreparation::Cached(Box::new(result)));
        }
        match self.cache.lookup_candidates(request, alternatives)? {
            crate::cache::CacheLookup::Hit(hit) => {
                delivery.check(hit.satisfaction)?;
                Ok(ArtifactPreparation::Cached(Box::new(
                    self.preview_from_hit(*hit, level)?,
                )))
            }
            crate::cache::CacheLookup::Generate { cache_generation } => {
                if self.async_publication {
                    for candidate in alternatives {
                        if let Some(result) = self.lookup_active(candidate, level, delivery)? {
                            return Ok(ArtifactPreparation::Cached(Box::new(result)));
                        }
                    }
                }
                Ok(ArtifactPreparation::Generate { cache_generation })
            }
        }
    }

    fn lookup_active(
        &self,
        request: &CacheRequest,
        level: RenderLevel,
        delivery: ArtifactDelivery,
    ) -> Result<Option<PreviewResult>, MediaError> {
        let Some(hit) = self
            .publisher
            .as_ref()
            .expect("app publication cache has a publisher")
            .active_hit(request, Some(delivery))?
        else {
            return Ok(None);
        };
        record_completion(hit.completion);
        let crate::cache::ArtifactLocation::Managed(path) = hit.artifact.location else {
            unreachable!("active publication uses a managed or staged file fact")
        };
        Ok(Some(PreviewResult {
            image_facts: Some(hit.artifact.facts.clone()),
            geometry: hit.artifact.variant.presentation.geometry,
            path,
            width: hit.artifact.facts.display_dimensions.0.width,
            height: hit.artifact.facts.display_dimensions.0.height,
            kind: hit.artifact.facts.preview_kind(),
            render_level: level,
            resource: Some(crate::types::MediaResourceDescriptor {
                resource_id: hit.resource.resource_id,
                url: hit.resource.url,
                media_type: hit.resource.media_type,
            }),
            satisfaction: Some(domain_satisfaction(hit.satisfaction)),
            persistence: Some(match hit.persistence {
                crate::publication::PersistenceStatus::NotRequested => {
                    crate::types::MediaPersistence::NotApplicable
                }
                crate::publication::PersistenceStatus::Scheduled => {
                    crate::types::MediaPersistence::Pending
                }
                crate::publication::PersistenceStatus::Persisted => {
                    crate::types::MediaPersistence::Persisted
                }
                crate::publication::PersistenceStatus::SkippedBackpressure => {
                    crate::types::MediaPersistence::Skipped
                }
            }),
            diagnostics: None,
        }))
    }

    fn preview_from_hit(
        &self,
        hit: crate::cache::CacheHit,
        level: RenderLevel,
    ) -> Result<PreviewResult, MediaError> {
        let crate::cache::CacheHit {
            artifact,
            satisfaction,
            lease,
        } = hit;
        // Only expose the image formats produced by this pipeline, even if
        // the disk manifest contains an unexpected content type.
        let encoding = match artifact.media_type.as_str() {
            "image/png" => ArtifactEncoding::Png,
            _ => ArtifactEncoding::Jpeg,
        };
        let mut result = preview_result(artifact, satisfaction, level);
        if self.async_publication {
            let resource = crate::publication::shared_resource_registry()
                .register_file_with_lease(
                    &result.path,
                    encoding.media_type(),
                    PixelDimensions {
                        width: result.width,
                        height: result.height,
                    },
                    result
                        .image_facts
                        .as_ref()
                        .expect("cached artifact has facts")
                        .source
                        .origin,
                    Some(lease),
                )?;
            result.resource = Some(crate::types::MediaResourceDescriptor {
                resource_id: resource.descriptor.resource_id,
                url: resource.descriptor.url,
                media_type: resource.descriptor.media_type,
            });
        }
        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn publish(
        &self,
        bytes: Arc<[u8]>,
        facts: crate::types::ArtifactFacts,
        presentation: ArtifactPresentation,
        target: String,
        level: RenderLevel,
        generation: u64,
        request: &CacheRequest,
    ) -> Result<PreviewResult, MediaError> {
        self.publish_encoded(
            bytes,
            facts,
            presentation,
            target,
            level,
            generation,
            request,
            ArtifactEncoding::Jpeg,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn publish_encoded(
        &self,
        bytes: Arc<[u8]>,
        facts: crate::types::ArtifactFacts,
        presentation: ArtifactPresentation,
        target: String,
        level: RenderLevel,
        generation: u64,
        request: &CacheRequest,
        encoding: ArtifactEncoding,
    ) -> Result<PreviewResult, MediaError> {
        let mut facts = facts;
        crate::media_source::bind_facts(&mut facts, &self.source)?;
        let dimensions = facts.display_dimensions.0;
        let observed = SourceRevision::observe(&self.source.canonical_path)?;
        if observed != self.source {
            return Err(MediaError::StaleSourceRevision);
        }
        let pending = PendingArtifact {
            source_revision: self.source.clone(),
            variant: VariantIdentity {
                presentation,
                policy_revision: request.policy_revision,
                target,
            },
            facts: facts.clone(),
            media_type: encoding.media_type().into(),
            extension: encoding.extension().into(),
            bytes,
            cache_generation: generation,
        };
        let candidate = crate::cache::MediaArtifact {
            artifact_id: String::new(),
            source_revision: pending.source_revision.clone(),
            variant: pending.variant.clone(),
            facts: pending.facts.clone(),
            byte_size: pending.bytes.len() as u64,
            media_type: pending.media_type.clone(),
            location: crate::cache::ArtifactLocation::Managed(std::path::PathBuf::new()),
        };
        let satisfaction = crate::cache::satisfies(&candidate, request).ok_or_else(|| {
            MediaError::CacheArtifact("produced artifact is incompatible with its request".into())
        })?;
        if self.async_publication {
            let published = self
                .publisher
                .as_ref()
                .expect("app publication cache has a publisher")
                .publish(
                    crate::publication::ProducedArtifact {
                        source_revision: pending.source_revision.clone(),
                        variant: pending.variant.clone(),
                        facts: pending.facts.clone(),
                        cache_generation: pending.cache_generation,
                        payload: crate::publication::ProducedPayload::Encoded {
                            bytes: Arc::clone(&pending.bytes),
                            media_type: pending.media_type.clone(),
                            extension: pending.extension.clone(),
                        },
                    },
                    true,
                )?;
            let resource = crate::types::MediaResourceDescriptor {
                resource_id: published.resource.descriptor.resource_id.clone(),
                url: published.resource.descriptor.url.clone(),
                media_type: published.resource.descriptor.media_type.clone(),
            };
            record_completion(published.completion);
            return Ok(PreviewResult {
                image_facts: Some(facts.clone()),
                geometry: presentation.geometry,
                path: published.managed_path.unwrap_or_default(),
                width: dimensions.width,
                height: dimensions.height,
                kind: facts.preview_kind(),
                render_level: level,
                resource: Some(resource),
                satisfaction: Some(domain_satisfaction(satisfaction)),
                persistence: Some(match published.persistence {
                    crate::publication::PersistenceStatus::Scheduled => {
                        crate::types::MediaPersistence::Pending
                    }
                    crate::publication::PersistenceStatus::NotRequested => {
                        crate::types::MediaPersistence::NotApplicable
                    }
                    crate::publication::PersistenceStatus::Persisted => {
                        crate::types::MediaPersistence::Persisted
                    }
                    crate::publication::PersistenceStatus::SkippedBackpressure => {
                        crate::types::MediaPersistence::Skipped
                    }
                }),
                diagnostics: None,
            });
        }
        let publication = self.cache.publish(pending)?;
        Ok(preview_result(publication.artifact, satisfaction, level))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn publish_staged(
        &self,
        staged: BackendOutput,
        facts: crate::types::ArtifactFacts,
        presentation: ArtifactPresentation,
        target: String,
        level: RenderLevel,
        generation: u64,
        request: &CacheRequest,
    ) -> Result<PreviewResult, MediaError> {
        let mut facts = facts;
        crate::media_source::bind_facts(&mut facts, &self.source)?;
        let dimensions = facts.display_dimensions.0;
        let observed = SourceRevision::observe(&self.source.canonical_path)?;
        if observed != self.source {
            return Err(MediaError::StaleSourceRevision);
        }
        let encoding = staged.encoding;
        let (staged, _backend_lease) = staged.into_parts();
        if matches!(encoding, ArtifactEncoding::Jpeg) && presentation.color == CacheColorState::Srgb
        {
            crate::cache::ensure_srgb_icc(&staged)?;
        }
        let variant = VariantIdentity {
            presentation,
            policy_revision: request.policy_revision,
            target,
        };
        let candidate = crate::cache::MediaArtifact {
            artifact_id: String::new(),
            source_revision: self.source.clone(),
            variant: variant.clone(),
            facts: facts.clone(),
            byte_size: std::fs::metadata(&staged)?.len(),
            media_type: encoding.media_type().into(),
            location: crate::cache::ArtifactLocation::Managed(staged.to_path_buf()),
        };
        let satisfaction = crate::cache::satisfies(&candidate, request).ok_or_else(|| {
            MediaError::CacheArtifact("produced artifact is incompatible with its request".into())
        })?;
        if self.async_publication {
            let publisher = self
                .publisher
                .as_ref()
                .expect("app publication cache has a publisher");
            // Move the completed native output outside the cache-owned v2 tree
            // before registration. Cache clear may remove backend staging, but
            // the UI resource remains stable while persistence copies it.
            let staged_owner = publisher.adopt_staged_file(staged, encoding.extension())?;
            let staged_path = staged_owner.path().to_owned();
            let published = publisher.publish(
                crate::publication::ProducedArtifact {
                    source_revision: self.source.clone(),
                    variant,
                    facts: facts.clone(),
                    cache_generation: generation,
                    payload: crate::publication::ProducedPayload::StagedFile {
                        owner: staged_owner,
                        media_type: encoding.media_type().into(),
                        extension: encoding.extension().into(),
                    },
                },
                true,
            )?;
            let resource = crate::types::MediaResourceDescriptor {
                resource_id: published.resource.descriptor.resource_id.clone(),
                url: published.resource.descriptor.url.clone(),
                media_type: published.resource.descriptor.media_type.clone(),
            };
            record_completion(published.completion);
            return Ok(PreviewResult {
                image_facts: Some(facts.clone()),
                geometry: presentation.geometry,
                path: staged_path,
                width: dimensions.width,
                height: dimensions.height,
                kind: facts.preview_kind(),
                render_level: level,
                resource: Some(resource),
                satisfaction: Some(domain_satisfaction(satisfaction)),
                persistence: Some(match published.persistence {
                    crate::publication::PersistenceStatus::Scheduled => {
                        crate::types::MediaPersistence::Pending
                    }
                    crate::publication::PersistenceStatus::NotRequested => {
                        crate::types::MediaPersistence::NotApplicable
                    }
                    crate::publication::PersistenceStatus::Persisted => {
                        crate::types::MediaPersistence::Persisted
                    }
                    crate::publication::PersistenceStatus::SkippedBackpressure => {
                        crate::types::MediaPersistence::Skipped
                    }
                }),
                diagnostics: None,
            });
        }
        let staged_path = staged.keep().map_err(|error| MediaError::Io(error.error))?;
        let publication = self
            .cache
            .publish_staged(crate::cache::PendingStagedArtifact {
                source_revision: self.source.clone(),
                variant,
                facts,
                media_type: encoding.media_type().into(),
                extension: encoding.extension().into(),
                staged_path,
                cache_generation: generation,
            })?;
        Ok(preview_result(publication.artifact, satisfaction, level))
    }
}

fn running_work_role(
    key: &str,
    cache_root: &Path,
    request: &CacheRequest,
    cache_generation: u64,
) -> WorkRole {
    let records = RUNNING_WORK.get_or_init(|| Mutex::new(VecDeque::new()));
    let mut records = records
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    records.retain(|record| {
        if record.key != key || record.cache_generation == cache_generation {
            return true;
        }
        matches!(
            *record
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            RunningWorkState::Pending
        )
    });
    if let Some(record) = records.iter().find(|record| {
        record.key == key
            && record.cache_generation == cache_generation
            && promised_request_satisfies(&record.promise, request)
            && match &*record
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
            {
                RunningWorkState::Pending => true,
                RunningWorkState::Ready(result) => running_result_is_live(result),
                RunningWorkState::Failed => false,
            }
    }) {
        return WorkRole::Waiter(Arc::clone(record));
    }
    while records.len() >= MAX_RUNNING_WORK_RECORDS {
        let removable = records.iter().position(|record| {
            !matches!(
                *record
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
                RunningWorkState::Pending
            )
        });
        let Some(index) = removable else {
            return WorkRole::Uncoordinated;
        };
        records.remove(index);
    }
    let record = Arc::new(RunningWork {
        key: key.to_owned(),
        cache_root: cache_root.to_owned(),
        promise: request.clone(),
        cache_generation,
        #[cfg(any(target_os = "macos", windows))]
        staged_waiters: Mutex::default(),
        state: Mutex::new(RunningWorkState::Pending),
        ready: Condvar::new(),
    });
    records.push_back(Arc::clone(&record));
    WorkRole::Producer(record)
}

fn running_result_is_live(result: &PreviewResult) -> bool {
    result.resource.as_ref().map_or_else(
        || result.path.is_file(),
        |resource| crate::publication::shared_resource_registry().contains(&resource.resource_id),
    )
}

fn promised_request_satisfies(producer: &CacheRequest, waiter: &CacheRequest) -> bool {
    producer.source_revision == waiter.source_revision
        && producer.policy_revision == waiter.policy_revision
        && artifact_requirement_implies(&producer.artifact, &waiter.artifact)
        && presentation_requirement_implies(producer.presentation, waiter.presentation)
        && match (producer.detail, waiter.detail) {
            (
                DetailRequirement::NativeDetail,
                DetailRequirement::NativeDetail | DetailRequirement::Display { .. },
            ) => true,
            (
                DetailRequirement::MinimumDimensions {
                    min_long_edge: produced_long,
                    min_short_edge: produced_short,
                },
                DetailRequirement::MinimumDimensions {
                    min_long_edge: requested_long,
                    min_short_edge: requested_short,
                },
            ) => produced_long >= requested_long && produced_short >= requested_short,
            (
                DetailRequirement::MinimumDimensions {
                    min_long_edge: produced,
                    ..
                },
                DetailRequirement::Display {
                    min_long_edge: requested,
                },
            )
            | (
                DetailRequirement::Display {
                    min_long_edge: produced,
                },
                DetailRequirement::Display {
                    min_long_edge: requested,
                },
            ) => produced >= requested,
            _ => false,
        }
}

fn artifact_requirement_implies(
    producer: &ArtifactRequirement,
    waiter: &ArtifactRequirement,
) -> bool {
    match (producer, waiter) {
        (
            ArtifactRequirement::BoundedThumbnail { target: produced },
            ArtifactRequirement::BoundedThumbnail { target: requested },
        ) => produced == requested,
        (_, ArtifactRequirement::AnyDisplay) => true,
        (
            ArtifactRequirement::Target(produced)
            | ArtifactRequirement::ExactVariant {
                target: produced, ..
            },
            ArtifactRequirement::Target(requested),
        ) => produced == requested,
        (ArtifactRequirement::Exact(produced), ArtifactRequirement::Exact(requested)) => {
            produced == requested
        }
        (
            ArtifactRequirement::ExactVariant {
                origin: produced, ..
            },
            ArtifactRequirement::Exact(requested),
        ) => produced == requested,
        (
            ArtifactRequirement::ExactVariant {
                origin: produced,
                target: produced_target,
            },
            ArtifactRequirement::ExactVariant {
                origin: requested,
                target: requested_target,
            },
        ) => produced == requested && produced_target == requested_target,
        _ => false,
    }
}

fn presentation_requirement_implies(
    producer: PresentationRequirement,
    waiter: PresentationRequirement,
) -> bool {
    producer.sharpening == waiter.sharpening
        && match (producer.orientation, waiter.orientation) {
            (_, OrientationRequirement::DisplayCorrect) => true,
            (OrientationRequirement::Exact(produced), OrientationRequirement::Exact(requested)) => {
                produced == requested
            }
            (OrientationRequirement::DisplayCorrect, OrientationRequirement::Exact(_)) => false,
        }
        && match (producer.color, waiter.color) {
            (_, crate::cache::ColorRequirement::Any) => true,
            (crate::cache::ColorRequirement::Srgb, crate::cache::ColorRequirement::Srgb) => true,
            (crate::cache::ColorRequirement::Any, crate::cache::ColorRequirement::Srgb) => false,
        }
}

pub(crate) const fn applied_srgb() -> ArtifactPresentation {
    ArtifactPresentation {
        geometry: None,
        orientation: OrientationState::Applied,
        color: CacheColorState::Srgb,
        sharpening: SharpeningState::None,
    }
}

pub(crate) const fn applied_srgb_requirement() -> PresentationRequirement {
    PresentationRequirement {
        orientation: OrientationRequirement::Exact(OrientationState::Applied),
        color: crate::cache::ColorRequirement::Srgb,
        sharpening: SharpeningState::None,
    }
}

const fn domain_satisfaction(satisfaction: Satisfaction) -> crate::types::MediaSatisfaction {
    match satisfaction {
        Satisfaction::Satisfied => crate::types::MediaSatisfaction::Satisfied,
        Satisfaction::Interim => crate::types::MediaSatisfaction::Interim,
    }
}

fn preview_result(
    artifact: crate::cache::MediaArtifact,
    satisfaction: Satisfaction,
    level: RenderLevel,
) -> PreviewResult {
    let kind = artifact.facts.preview_kind();
    let crate::cache::ArtifactLocation::Managed(path) = artifact.location else {
        unreachable!("pipeline cache lookup contains managed artifacts")
    };
    PreviewResult {
        image_facts: Some(artifact.facts.clone()),
        geometry: artifact.variant.presentation.geometry,
        path,
        width: artifact.facts.display_dimensions.0.width,
        height: artifact.facts.display_dimensions.0.height,
        kind,
        render_level: level,
        resource: None,
        satisfaction: Some(domain_satisfaction(satisfaction)),
        persistence: Some(crate::types::MediaPersistence::Persisted),
        diagnostics: Some(crate::types::PreviewDiagnostics {
            backend: Some("cached artifact".into()),
            ..crate::types::PreviewDiagnostics::default()
        }),
    }
}

pub(crate) fn duration_ms(started: Instant) -> u64 {
    started.elapsed().as_millis().try_into().unwrap_or(u64::MAX)
}

/// Opportunistic handoff from an existing producer, independent of persistence.
/// Waiting is bounded and does not reserve a decoder slot or cancel the owner.
pub(crate) struct PixelHandoff {
    pub result: PreviewResult,
    pub lease: crate::ResourceReadLease,
    pub color: CacheColorState,
}

pub(crate) fn join_pixel_output(
    cache_root: &Path,
    request: &CacheRequest,
    generation: u64,
    cancellation: &crate::control::CancellationToken,
) -> Result<Option<PixelHandoff>, MediaError> {
    let records = RUNNING_WORK
        .get_or_init(|| Mutex::new(VecDeque::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .filter(|record| {
            record.cache_root == cache_root
                && record.promise.policy_revision == request.policy_revision
                && record.cache_generation == generation
                && record.promise.source_revision == request.source_revision
                && presentation_requirement_implies(
                    record.promise.presentation,
                    request.presentation,
                )
        })
        .cloned()
        .collect::<Vec<_>>();
    let deadline = Instant::now() + Duration::from_millis(50);
    for record in records {
        let mut state = record
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if cancellation.is_cancelled() {
                return Err(MediaError::Cancelled);
            }
            match &*state {
                RunningWorkState::Ready(result) => {
                    let Some(facts) = result.image_facts.as_ref() else {
                        break;
                    };
                    let frame = crate::MediaRequest {
                        max_size: 0,
                        detail: request.detail,
                        presentation: request.presentation,
                        allow_interim: false,
                    };
                    if result.geometry.is_some() || !frame.accepts(facts) {
                        break;
                    }
                    let Some(resource) = result.resource.as_ref().and_then(|resource| {
                        crate::shared_resource_registry().resolve(&resource.resource_id)
                    }) else {
                        break;
                    };
                    if !matches!(resource.media_type.as_str(), "image/jpeg" | "image/png") {
                        break;
                    }
                    let color =
                        if record.promise.presentation.color == crate::ColorRequirement::Srgb {
                            CacheColorState::Srgb
                        } else {
                            CacheColorState::EmbeddedOrUnknown
                        };
                    return Ok(Some(PixelHandoff {
                        result: (**result).clone(),
                        lease: resource,
                        color,
                    }));
                }
                RunningWorkState::Failed => break,
                RunningWorkState::Pending => {
                    // A promise which cannot prove the requested detail must not delay
                    // a cheaper input; a ready result can still qualify by its facts.
                    if !promised_request_satisfies(&record.promise, request)
                        || Instant::now() >= deadline
                    {
                        break;
                    }
                    state = record
                        .ready
                        .wait_timeout(state, Duration::from_millis(5))
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .0;
                }
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
pub(super) fn assert_foreground_during_staging<T: Send + 'static>(
    cache: &DiskMediaCache,
    produce: impl FnOnce(&crate::control::CancellationToken) -> Result<T, MediaError> + Send + 'static,
    foreground: impl FnOnce(&dyn Fn() -> bool) -> bool,
) {
    use crate::control::CancellationToken;
    use fs2::FileExt;
    use std::{
        fs,
        sync::atomic::{AtomicUsize, Ordering},
        thread,
    };
    let staging = cache.root().join(".backend-tmp");
    let token = CancellationToken::timed();
    let neighbor = token.clone();
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(cache.root().join(".cache.lock"))
        .unwrap();
    FileExt::try_lock_exclusive(&lock).unwrap();
    let worker = thread::spawn(move || produce(&neighbor));

    // The empty file exists between creation and acquisition of its
    // disk lease. The exclusive cache lock keeps this interval open.
    let deadline = Instant::now() + Duration::from_secs(2);
    let staged = loop {
        if fs::read_dir(&staging).is_ok_and(|mut entries| entries.next().is_some()) {
            break true;
        }
        if worker.is_finished() || Instant::now() >= deadline {
            break false;
        }
        thread::sleep(Duration::from_millis(1));
    };
    token.cancel();
    // Permit only the first admission attempt. Release both resources
    // before checking results, even when the neighbor owns the slot.
    let checks = AtomicUsize::new(0);
    let admitted = foreground(&|| checks.fetch_add(1, Ordering::Relaxed) > 0);
    drop(lock);
    let deadline = Instant::now() + Duration::from_secs(2);
    while !worker.is_finished() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(1));
    }
    assert!(
        worker.is_finished(),
        "neighbor did not stop after cache unlock"
    );
    let result = worker.join().unwrap();
    assert!(staged, "neighbor never reached staging");
    assert!(matches!(result, Err(MediaError::Cancelled)));
    assert!(token.decode_started_at().is_none());
    assert!(fs::read_dir(staging).unwrap().next().is_none());
    assert!(
        fs::read_dir(cache.root().join(".leases"))
            .unwrap()
            .next()
            .is_none()
    );
    assert!(
        admitted,
        "neighbor reserved capacity while awaiting its disk lease"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageFormat};
    use std::{
        io::Cursor,
        sync::{
            Arc, Condvar, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        thread,
        time::Duration,
    };

    fn jpeg() -> Arc<[u8]> {
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(16, 8)
            .write_to(&mut bytes, ImageFormat::Jpeg)
            .unwrap();
        Arc::from(bytes.into_inner())
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn native_stage_only_reuses_terminal_raw_sensor_output_between_neighbors() {
        use crate::decode_control::DecodePriority::{Background, Foreground};

        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.arw");
        std::fs::write(&source, b"source revision").unwrap();
        let artifacts = ArtifactCache::new(&source, directory.path()).unwrap();
        let root = artifacts.cache.root();
        let generation = artifacts.cache.generation().unwrap();
        let mut request = crate::pipeline::raw::planner::full_developed_request(&artifacts);
        for (origin, interim) in [
            (ImageOrigin::PrimaryImage, false),
            (ImageOrigin::RawSensor, true),
            (ImageOrigin::RawSensor, false),
        ] {
            let eligible = origin == ImageOrigin::RawSensor && !interim;
            request.allow_interim = interim;
            let ArtifactRequirement::ExactVariant { origin: kind, .. } = &mut request.artifact
            else {
                panic!("expected an exact RAW target");
            };
            *kind = origin;
            let role = running_work_role(
                &artifacts.source_lock_key("return"),
                root,
                &request,
                generation,
            );
            let WorkRole::Producer(work) = &role else {
                panic!("isolated cache must start with a producer");
            };
            let _guard = RunningWorkProducerGuard::new(Arc::clone(work));
            let owner = NativeStage::new(Foreground);
            owner.register(&role, &request, root);
            let waiter = NativeStage::new(Foreground);
            waiter.register(&WorkRole::Waiter(Arc::clone(work)), &request, root);
            assert_eq!(owner.has_recipient(generation), eligible);
            assert!(!owner.has_recipient(generation + 1));
            let output = artifacts.temporary_jpeg().unwrap();
            std::fs::write(&*output, jpeg()).unwrap();
            let path = output.to_path_buf();
            owner.offer(generation, output, Some(19), None);
            let job = waiter.take(generation).and_then(|file| file.trace_job);
            assert_eq!(job, eligible.then_some(19));
            assert!(!path.exists());
            drop(waiter);
            assert!(!owner.has_recipient(generation));

            let neighbor = NativeStage::new(Background);
            neighbor.register(&WorkRole::Waiter(Arc::clone(work)), &request, root);
            assert!(!owner.has_recipient(generation));
            owner.offer(
                generation,
                artifacts.temporary_jpeg().unwrap(),
                Some(23),
                None,
            );
            assert!(neighbor.take(generation).is_none());
            let preload = NativeStage::new(Background);
            preload.register(&role, &request, root);
            preload.offer(
                generation,
                artifacts.temporary_jpeg().unwrap(),
                Some(27),
                None,
            );
            let job = neighbor.take(generation).and_then(|file| file.trace_job);
            assert_eq!(job, eligible.then_some(27));
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn cancelled_native_stage_requires_a_live_exact_waiter() {
        use crate::decode_control::DecodePriority::{Background, Foreground};

        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.arw");
        std::fs::write(&source, b"source revision").unwrap();
        let artifacts = ArtifactCache::new(&source, directory.path()).unwrap();
        let request = crate::pipeline::raw::planner::full_developed_request(&artifacts);
        let root = artifacts.cache.root();
        let generation = artifacts.cache.generation().unwrap();
        let role = running_work_role(
            &artifacts.source_lock_key("stage"),
            root,
            &request,
            generation,
        );
        let WorkRole::Producer(work) = &role else {
            panic!("isolated cache must start with a producer");
        };
        let mut guard = RunningWorkProducerGuard::new(Arc::clone(work));
        let owner = NativeStage::new(Background);
        owner.register(&role, &request, root);
        let offer = |generation| {
            let output = artifacts.temporary_jpeg().unwrap();
            std::fs::write(&*output, jpeg()).unwrap();
            let path = output.to_path_buf();
            owner.offer(generation, output, None, None);
            path
        };
        let wait = |priority, request: &CacheRequest, root: &Path| {
            let waiter = NativeStage::new(priority);
            waiter.register(&WorkRole::Waiter(Arc::clone(work)), request, root);
            waiter
        };
        assert!(!offer(generation).exists());
        let mut changed = request.clone();
        changed.source_revision.revision_id.push('x');
        let stale = wait(Foreground, &changed, root);
        let elsewhere = wait(Foreground, &request, directory.path());
        let background = wait(Background, &changed, root);
        changed = request.clone();
        changed.artifact = ArtifactRequirement::AnyDisplay;
        let preview = wait(Foreground, &changed, root);
        assert!(!offer(generation).exists());
        for rejected in [stale, elsewhere, background, preview] {
            assert!(rejected.take(generation).is_none());
        }
        assert!(!owner.receiver_left());

        let neighbor = wait(Background, &request, root);
        let receiver = wait(Foreground, &request, root);
        assert!(!owner.receiver_left());
        let staged = offer(generation);
        assert!(neighbor.take(generation).is_none());
        let file = receiver.take(generation).unwrap();
        assert_eq!(file.output.as_ref(), staged.as_path());
        assert!(receiver.take(generation).is_none());
        drop(file);
        assert!(!staged.exists());
        drop(receiver);
        assert!(owner.receiver_left());

        let other = wait(Background, &request, root);
        let staged = offer(generation);
        assert!(neighbor.take(generation).is_none());
        assert!(staged.exists());
        drop(other);
        assert!(!staged.exists());

        let first = wait(Foreground, &request, root);
        assert!(!owner.receiver_left());
        let duplicate = wait(Foreground, &request, root);
        let staged = offer(generation);
        assert!(staged.is_file());
        assert!(duplicate.take(generation).is_none());
        drop(first);
        assert!(owner.receiver_left());
        assert!(!staged.exists());

        let current = wait(Foreground, &request, root);
        assert!(!owner.receiver_left());
        assert!(!offer(generation + 1).exists());
        let staged = offer(generation);
        guard.finish(&Err(MediaError::Cancelled));
        artifacts.cache.clear().unwrap();
        assert!(matches!(
            artifacts.check_generation(generation),
            Err(MediaError::StaleCacheGeneration)
        ));
        assert!(
            current
                .take(artifacts.cache.generation().unwrap())
                .is_none()
        );
        drop(current);
        assert!(!staged.exists(), "a failed record retained its staged file");
    }

    #[test]
    fn cancelled_original_does_not_leave_or_revoke_a_publication_lease() {
        use crate::publication::{ResourceRegistry, ResourceRegistryLimits};
        let registry = ResourceRegistry::new(ResourceRegistryLimits::new(4, 1024));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("original.jpg");
        std::fs::write(&path, jpeg()).unwrap();
        let result = crate::media_source::preview_result(
            path.clone(),
            PreviewKind::Original,
            RenderLevel::Full,
        )
        .unwrap();
        let live = publish_original(&registry, &path, result.clone(), || false).unwrap();
        assert!(matches!(
            publish_original(&registry, &path, result.clone(), || true),
            Err(MediaError::Cancelled)
        ));
        assert_eq!(registry.stats().entries, 1);

        let seen = Cell::new(false);
        assert!(matches!(
            publish_original(&registry, &path, result, || seen.replace(true)),
            Err(MediaError::Cancelled)
        ));
        let stats = registry.stats();
        assert_eq!(
            (stats.entries, stats.ui_leased, stats.read_leased),
            (2, 1, 0)
        );
        registry.release(&live.resource.unwrap().resource_id);
        assert_eq!(registry.stats().ui_leased, 0);
    }

    #[test]
    fn rejected_embedded_full_only_ends_its_unshared_publication_grace() {
        for source in [AssetKind::Raw, AssetKind::Tiff] {
            check_rejected_embedded_full(source);
        }
    }

    fn check_rejected_embedded_full(source: AssetKind) {
        use crate::{
            publication::{ResourceRegistry, ResourceRegistryLimits},
            types::{MediaPersistence, MediaResourceDescriptor},
        };
        for persistence in [MediaPersistence::Pending, MediaPersistence::Persisted] {
            let registry = ResourceRegistry::new(ResourceRegistryLimits::new(4, 4096));
            let embedded = || {
                let image = registry
                    .register_encoded(
                        jpeg(),
                        "image/jpeg",
                        (16, 8).into(),
                        ImageOrigin::EmbeddedPreview,
                    )
                    .unwrap();
                PreviewResult {
                    path: Default::default(),
                    kind: PreviewKind::Embedded,
                    render_level: RenderLevel::Full,
                    width: 16,
                    height: 8,
                    resource: Some(MediaResourceDescriptor {
                        resource_id: image.descriptor.resource_id,
                        media_type: image.descriptor.media_type,
                        url: image.descriptor.url,
                    }),
                    persistence: Some(persistence),
                    image_facts: None,
                    geometry: None,
                    satisfaction: None,
                    diagnostics: None,
                }
            };
            let mut rejected = embedded();
            let shared = embedded();
            let renewed = embedded();
            let live = &shared.resource.as_ref().unwrap().resource_id;
            let held = &renewed.resource.as_ref().unwrap().resource_id;
            assert!(registry.refresh_publication_grace(live));
            assert!(registry.renew(held));
            registry.release_unpublished_preview(source, &shared);
            registry.release_unpublished_preview(source, &renewed);
            registry.release_unpublished_preview(AssetKind::Heif, &rejected);
            rejected.render_level = RenderLevel::Preview;
            registry.release_unpublished_preview(source, &rejected);
            rejected.render_level = RenderLevel::Full;
            rejected.persistence = Some(MediaPersistence::Skipped);
            registry.release_unpublished_preview(source, &rejected);
            assert_eq!(registry.stats().ui_leased, 3);

            rejected.persistence = Some(persistence);
            let id = &rejected.resource.as_ref().unwrap().resource_id;
            let read = registry.resolve(id).unwrap();
            registry.release_unpublished_preview(source, &rejected);
            let stats = registry.stats();
            assert_eq!((stats.ui_leased, stats.read_leased), (2, 1));
            assert!(!registry.materialize(&read).unwrap().is_empty());
            drop(read);
            registry.release(live);
            registry.release(held);
            let stats = registry.stats();
            assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
        }
    }

    #[test]
    fn rejected_full_original_releases_only_its_fresh_registration() {
        use crate::publication::{ResourceRegistry, ResourceRegistryLimits};
        let registry = ResourceRegistry::new(ResourceRegistryLimits::new(4, 1024));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("original.jpg");
        std::fs::write(&path, jpeg()).unwrap();
        let result = crate::media_source::preview_result(
            path.clone(),
            PreviewKind::Original,
            RenderLevel::Full,
        )
        .unwrap();
        let mut live = publish_original(&registry, &path, result.clone(), || false).unwrap();
        let rejected = publish_original(&registry, &path, result, || false).unwrap();
        let read = registry
            .resolve(&rejected.resource.as_ref().unwrap().resource_id)
            .unwrap();
        assert_eq!(registry.stats().ui_leased, 2);
        // The dispatcher succeeded before the queue noticed cancellation.
        registry.release_unpublished_preview(AssetKind::Jpeg, &rejected);
        let stats = registry.stats();
        assert_eq!((stats.ui_leased, stats.read_leased), (1, 1));
        drop(read);

        // A persistence-skipped reply can share an ID. No caller can
        // treat that ID as its private registration.
        live.persistence = Some(crate::types::MediaPersistence::Skipped);
        for level in [RenderLevel::Thumbnail, RenderLevel::Preview] {
            live.render_level = level;
            registry.release_unpublished_preview(AssetKind::Jpeg, &live);
        }
        live.render_level = RenderLevel::Full;
        live.kind = PreviewKind::Embedded;
        registry.release_unpublished_preview(AssetKind::Jpeg, &live);
        assert_eq!(registry.stats().ui_leased, 1);
        registry.release(&live.resource.unwrap().resource_id);
        let stats = registry.stats();
        assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
    }

    #[test]
    fn a_qualified_raw_hit_skips_container_reads_but_still_rejects_source_changes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.arw");
        std::fs::write(&path, b"opaque source").unwrap();
        let selected = crate::MediaReadScope::for_path(&path).unwrap();
        let artifacts = ArtifactCache::new(&path, directory.path()).unwrap();
        let size = (16, 8).into();
        let frame = crate::MediaRequest::full_frame(size, 16);
        let request = artifacts.request(
            frame.detail,
            ArtifactRequirement::AnyDisplay,
            frame.presentation,
            false,
        );
        artifacts
            .publish(
                jpeg(),
                crate::media_source::test_facts(ImageOrigin::EmbeddedPreview, size, false),
                applied_srgb(),
                "camera".into(),
                RenderLevel::Preview,
                artifacts.cache.generation().unwrap(),
                &request,
            )
            .unwrap();
        let service = crate::pipeline::input::MediaService::new(directory.path()).unwrap();
        let read = || {
            service.prepare_pixels(
                &path,
                crate::types::AssetKind::Raw,
                &artifacts.source,
                frame,
                &crate::control::CancellationToken::default(),
            )
        };
        assert!(read().unwrap().cache_hit);
        assert_eq!(selected.content_opens(), 0);
        std::fs::write(&path, b"changed source").unwrap();
        assert!(matches!(read(), Err(MediaError::StaleSourceRevision)));
        assert!(matches!(
            ArtifactCache::for_source_revision(artifacts.source.clone(), directory.path()),
            Err(MediaError::StaleSourceRevision)
        ));
    }

    #[test]
    fn cached_video_poster_preserves_png_through_the_app_lease() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cached-poster.mp4");
        // Only the persisted poster is decodable. A hit must not open mpv.
        std::fs::write(&path, b"opaque source").unwrap();
        let artifacts = ArtifactCache::new(&path, dir.path()).unwrap();
        let mut png = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(320, 180)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let png: Arc<[u8]> = png.into_inner().into();
        let level = RenderLevel::Thumbnail;
        let target = crate::policy::VIDEO_POSTER;
        let request = artifacts.request(
            DetailRequirement::Display { min_long_edge: 320 },
            ArtifactRequirement::BoundedThumbnail { target },
            applied_srgb_requirement(),
            false,
        );
        artifacts
            .publish_encoded(
                png.clone(),
                crate::media_source::test_facts(ImageOrigin::PrimaryImage, (320, 180).into(), true),
                applied_srgb(),
                target.into(),
                level,
                artifacts.cache.generation().unwrap(),
                &request,
                ArtifactEncoding::Png,
            )
            .unwrap();
        let result = crate::preview_for_app(
            &path,
            dir.path(),
            level,
            crate::types::PreviewPriority::Visible,
            crate::types::AssetKind::Video,
            &Default::default(),
        )
        .unwrap();
        let resource = result.resource.unwrap();
        let registry = crate::publication::shared_resource_registry();
        let read = registry.resolve(&resource.resource_id).unwrap();
        registry.release(&resource.resource_id);
        assert_eq!(resource.media_type, "image/png");
        assert_eq!(read.media_type, resource.media_type);
        assert_eq!(registry.materialize(&read).unwrap(), png.as_ref());
    }

    #[test]
    fn disk_derivation_reads_under_budget_without_publishing_a_descriptor() {
        use crate::publication::{ArtifactPublisher, ResourceRegistry, ResourceRegistryLimits};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("source.arw");
        std::fs::write(&path, b"opaque source").unwrap();
        let mut artifacts = ArtifactCache::new(&path, dir.path()).unwrap();
        let size = (16, 8).into();
        let request = artifacts.request(
            DetailRequirement::Display { min_long_edge: 8 },
            ArtifactRequirement::AnyDisplay,
            applied_srgb_requirement(),
            false,
        );
        let expected = artifacts
            .publish(
                jpeg(),
                crate::media_source::test_facts(ImageOrigin::EmbeddedPreview, size, false),
                applied_srgb(),
                "camera".into(),
                RenderLevel::Preview,
                artifacts.cache.generation().unwrap(),
                &request,
            )
            .unwrap();
        artifacts.async_publication = true;
        for limit in [1, 1024 * 1024] {
            let mut limits = ResourceRegistryLimits::new(4, 1024 * 1024);
            limits.max_materialized_bytes = limit;
            let registry = ResourceRegistry::new(limits);
            artifacts.publisher = Some(Arc::new(ArtifactPublisher::new(
                registry.clone(),
                Arc::new(artifacts.cache.clone()),
                1,
                1024 * 1024,
                1,
            )));
            let result = artifacts.read_derivation(&request);
            if limit == 1 {
                assert!(matches!(
                    result,
                    Err(MediaError::ResourceBudgetExhausted { .. })
                ));
            } else {
                let (bytes, facts) = result.unwrap().unwrap();
                assert_eq!(bytes, jpeg().as_ref());
                assert_eq!(Some(facts), expected.image_facts);
            }
            let stats = registry.stats();
            assert_eq!(
                (
                    stats.entries,
                    stats.materialized_bytes,
                    stats.materialized_responses
                ),
                (0, 0, 0)
            );
        }
    }

    #[test]
    fn pixel_handoff_preserves_owner_cancellation_namespace_and_generation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.jpg");
        std::fs::write(&path, jpeg()).unwrap();
        let artifacts = ArtifactCache::new(&path, directory.path()).unwrap();
        let request = artifacts.request(
            DetailRequirement::MinimumDimensions {
                min_long_edge: 16,
                min_short_edge: 8,
            },
            ArtifactRequirement::AnyDisplay,
            crate::MediaRequest::unsharpened(),
            false,
        );
        let generation = artifacts.cache.generation().unwrap();
        let WorkRole::Producer(work) = running_work_role(
            &path.to_string_lossy(),
            artifacts.cache.root(),
            &request,
            generation,
        ) else {
            panic!("fresh source must own its producer");
        };
        let mut owner = RunningWorkProducerGuard::new(Arc::clone(&work));
        let cancelled = crate::control::CancellationToken::default();
        cancelled.cancel();
        assert!(matches!(
            join_pixel_output(artifacts.cache.root(), &request, generation, &cancelled),
            Err(MediaError::Cancelled)
        ));
        assert!(matches!(
            *work.state.lock().unwrap(),
            RunningWorkState::Pending
        ));
        let token = crate::control::CancellationToken::default();
        let (result, _) = with_app_publication(|| {
            register_original_resource(
                &path,
                crate::media_source::preview_result(
                    path.clone(),
                    PreviewKind::Original,
                    RenderLevel::Full,
                )
                .unwrap(),
                &token,
            )
        });
        owner.finish(&result);
        let handoff = join_pixel_output(artifacts.cache.root(), &request, generation, &token)
            .unwrap()
            .unwrap();
        assert_eq!(
            crate::shared_resource_registry()
                .materialize(&handoff.lease)
                .unwrap(),
            std::fs::read(&path).unwrap()
        );
        assert!(
            join_pixel_output(artifacts.cache.root(), &request, generation + 1, &token)
                .unwrap()
                .is_none()
        );
        assert!(
            join_pixel_output(directory.path(), &request, generation, &token)
                .unwrap()
                .is_none()
        );
        let mut different = request.clone();
        different.presentation.sharpening = SharpeningState::Display;
        assert!(
            join_pixel_output(artifacts.cache.root(), &different, generation, &token)
                .unwrap()
                .is_none()
        );
        different = request;
        different.detail = DetailRequirement::MinimumDimensions {
            min_long_edge: 1600,
            min_short_edge: 1000,
        };
        assert!(
            join_pixel_output(artifacts.cache.root(), &different, generation, &token)
                .unwrap()
                .is_none()
        );
    }

    fn wait_for_thread<T>(handle: &thread::JoinHandle<T>) {
        let deadline = Instant::now() + Duration::from_secs(2);
        while !handle.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            handle.is_finished(),
            "worker thread did not finish before timeout"
        );
    }

    fn join_with_timeout<T>(handle: thread::JoinHandle<T>) -> T {
        wait_for_thread(&handle);
        handle.join().unwrap()
    }

    fn wait_until_started(started: &Arc<(Mutex<bool>, Condvar)>) {
        let (started_lock, notify) = &**started;
        let did_start = started_lock.lock().unwrap();
        let (did_start, timeout) = notify
            .wait_timeout_while(did_start, Duration::from_secs(2), |started| !*started)
            .unwrap();
        assert!(
            *did_start,
            "producer did not start before timeout: {timeout:?}"
        );
    }

    struct OpenGateOnDrop(Arc<(Mutex<bool>, Condvar)>);

    impl Drop for OpenGateOnDrop {
        fn drop(&mut self) {
            let (open, notify) = &*self.0;
            *open
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
            notify.notify_all();
        }
    }

    struct DelayedStagedCache {
        inner: DiskMediaCache,
        gate: Arc<(Mutex<bool>, Condvar)>,
    }

    impl MediaCache for DelayedStagedCache {
        fn generation(&self) -> Result<u64, MediaError> {
            self.inner.generation()
        }

        fn lookup_or_generation(
            &self,
            request: &CacheRequest,
        ) -> Result<crate::cache::CacheLookup, MediaError> {
            self.inner.lookup_or_generation(request)
        }

        fn planned_location(
            &self,
            artifact: &PendingArtifact,
        ) -> Result<Option<std::path::PathBuf>, MediaError> {
            self.inner.planned_location(artifact)
        }

        fn publish(
            &self,
            artifact: PendingArtifact,
        ) -> Result<crate::cache::CachePublication, MediaError> {
            self.inner.publish(artifact)
        }

        fn clear(&self) -> Result<(), MediaError> {
            self.inner.clear()
        }

        fn publish_staged(
            &self,
            mut artifact: crate::cache::PendingStagedArtifact,
        ) -> Result<crate::cache::CachePublication, MediaError> {
            let (open, notify) = &*self.gate;
            let mut open = open.lock().unwrap();
            while !*open {
                open = notify.wait(open).unwrap();
            }
            let staging = self.inner.root().join(".backend-tmp");
            std::fs::create_dir_all(&staging)?;
            let imported = tempfile::Builder::new()
                .suffix(".jpg")
                .tempfile_in(staging)?
                .into_temp_path();
            std::fs::copy(&artifact.staged_path, &imported)?;
            artifact.staged_path = imported
                .keep()
                .map_err(|error| MediaError::Io(error.error))?;
            self.inner.publish_staged(artifact)
        }
    }

    #[test]
    fn dimension_promises_do_not_claim_native_detail_or_an_unselected_variant() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.jpg");
        std::fs::write(&source, jpeg()).unwrap();
        let artifacts = ArtifactCache::new(&source, directory.path()).unwrap();
        let producer = artifacts.request(
            DetailRequirement::MinimumDimensions {
                min_long_edge: 900,
                min_short_edge: 600,
            },
            ArtifactRequirement::ExactVariant {
                origin: ImageOrigin::EmbeddedPreview,
                target: "selected".into(),
            },
            applied_srgb_requirement(),
            false,
        );
        let mut waiter = producer.clone();
        assert!(promised_request_satisfies(&producer, &waiter));
        waiter.detail = DetailRequirement::NativeDetail;
        assert!(!promised_request_satisfies(&producer, &waiter));
        assert!(!promised_request_satisfies(&waiter, &producer));
        waiter.detail = DetailRequirement::Display { min_long_edge: 900 };
        waiter.artifact = ArtifactRequirement::Exact(ImageOrigin::EmbeddedPreview);
        assert!(promised_request_satisfies(&producer, &waiter));
        waiter.detail = DetailRequirement::Display { min_long_edge: 901 };
        assert!(!promised_request_satisfies(&producer, &waiter));
        waiter = producer.clone();
        waiter.detail = DetailRequirement::MinimumDimensions {
            min_long_edge: 900,
            min_short_edge: 601,
        };
        assert!(!promised_request_satisfies(&producer, &waiter));
        waiter = producer.clone();
        waiter.artifact = ArtifactRequirement::ExactVariant {
            origin: ImageOrigin::EmbeddedPreview,
            target: "different-selection".into(),
        };
        assert!(!promised_request_satisfies(&producer, &waiter));
        waiter.artifact = ArtifactRequirement::Exact(ImageOrigin::EmbeddedPreview);
        assert!(!promised_request_satisfies(&waiter, &producer));
    }

    #[test]
    fn raw_preview_waits_on_actual_running_full_request_and_reuses_its_result() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.jpg");
        DynamicImage::new_rgb8(16, 8).save(&source).unwrap();
        let started = Arc::new((Mutex::new(false), Condvar::new()));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let produced = Arc::new(AtomicUsize::new(0));
        let run = |wait: bool, detail: DetailRequirement, level: RenderLevel| {
            let source = source.clone();
            let cache_dir = directory.path().to_owned();
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            let produced = Arc::clone(&produced);
            thread::spawn(move || {
                let artifacts = ArtifactCache::new(&source, &cache_dir).unwrap();
                let request = if level == RenderLevel::Full {
                    crate::pipeline::raw::planner::full_developed_request(&artifacts)
                } else {
                    let DetailRequirement::Display { min_long_edge } = detail else {
                        panic!("RAW preview test requires display detail")
                    };
                    crate::pipeline::raw::planner::preview_request(&artifacts, min_long_edge, false)
                };
                artifacts
                    .coordinate_work(
                        &request,
                        level,
                        "test-development",
                        || false,
                        |generation| {
                            produced.fetch_add(1, Ordering::AcqRel);
                            if wait {
                                let (started_lock, notify) = &*started;
                                *started_lock.lock().unwrap() = true;
                                notify.notify_all();
                                let (release_lock, notify) = &*release;
                                let mut released = release_lock.lock().unwrap();
                                while !*released {
                                    released = notify.wait(released).unwrap();
                                }
                            }
                            artifacts.publish(
                                jpeg(),
                                crate::media_source::test_facts(
                                    ImageOrigin::RawSensor,
                                    PixelDimensions {
                                        width: 16,
                                        height: 8,
                                    },
                                    matches!(detail, DetailRequirement::NativeDetail),
                                ),
                                applied_srgb(),
                                match &request.artifact {
                                    ArtifactRequirement::ExactVariant { target, .. } => {
                                        target.clone()
                                    }
                                    _ => "test-development".into(),
                                },
                                level,
                                generation,
                                &request,
                            )
                        },
                    )
                    .unwrap()
            })
        };
        let first = run(true, DetailRequirement::NativeDetail, RenderLevel::Full);
        wait_until_started(&started);
        let second = run(
            false,
            DetailRequirement::Display { min_long_edge: 8 },
            RenderLevel::Preview,
        );
        thread::sleep(Duration::from_millis(25));
        let (release_lock, notify) = &*release;
        *release_lock.lock().unwrap() = true;
        notify.notify_all();
        let full = join_with_timeout(first);
        let preview = join_with_timeout(second);
        assert_eq!(full.render_level, RenderLevel::Full);
        assert_eq!(preview.render_level, RenderLevel::Preview);
        assert_eq!(produced.load(Ordering::Acquire), 1);
    }

    #[test]
    fn heif_preview_waits_on_actual_running_full_request_and_reuses_its_result() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.heif");
        std::fs::write(&source, jpeg()).unwrap();
        let started = Arc::new((Mutex::new(false), Condvar::new()));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let produced = Arc::new(AtomicUsize::new(0));
        let run = |wait: bool, detail: DetailRequirement, level: RenderLevel| {
            let source = source.clone();
            let cache_dir = directory.path().to_owned();
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            let produced = Arc::clone(&produced);
            thread::spawn(move || {
                let artifacts = ArtifactCache::new(&source, &cache_dir).unwrap();
                let request = if level == RenderLevel::Full {
                    crate::pipeline::heif::planner::full_decoded_request(&artifacts)
                } else {
                    crate::pipeline::heif::planner::preview_request(&artifacts, detail, false)
                };
                artifacts
                    .coordinate_work(
                        &request,
                        level,
                        "test-heif-source-decode",
                        || false,
                        |generation| {
                            produced.fetch_add(1, Ordering::AcqRel);
                            if wait {
                                let (started_lock, notify) = &*started;
                                *started_lock.lock().unwrap() = true;
                                notify.notify_all();
                                let (release_lock, notify) = &*release;
                                let mut released = release_lock.lock().unwrap();
                                while !*released {
                                    released = notify.wait(released).unwrap();
                                }
                            }
                            artifacts.publish(
                                jpeg(),
                                crate::media_source::test_facts(
                                    ImageOrigin::PrimaryImage,
                                    PixelDimensions {
                                        width: 16,
                                        height: 8,
                                    },
                                    matches!(detail, DetailRequirement::NativeDetail),
                                ),
                                ArtifactPresentation {
                                    geometry: None,
                                    orientation: OrientationState::Applied,
                                    color: CacheColorState::EmbeddedOrUnknown,
                                    sharpening: SharpeningState::None,
                                },
                                "test-heif-source-decode".into(),
                                level,
                                generation,
                                &request,
                            )
                        },
                    )
                    .unwrap()
            })
        };
        let full = run(true, DetailRequirement::NativeDetail, RenderLevel::Full);
        wait_until_started(&started);
        let preview = run(
            false,
            DetailRequirement::Display { min_long_edge: 8 },
            RenderLevel::Preview,
        );
        thread::sleep(Duration::from_millis(25));
        let (release_lock, notify) = &*release;
        *release_lock.lock().unwrap() = true;
        notify.notify_all();
        assert_eq!(join_with_timeout(full).render_level, RenderLevel::Full);
        assert_eq!(
            join_with_timeout(preview).render_level,
            RenderLevel::Preview
        );
        assert_eq!(produced.load(Ordering::Acquire), 1);
    }

    #[test]
    fn panicking_producer_marks_running_work_failed_and_wakes_waiter() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("panic-source.heif");
        std::fs::write(&source, jpeg()).unwrap();
        let started = Arc::new((Mutex::new(false), Condvar::new()));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let producer = {
            let source = source.clone();
            let cache_dir = directory.path().to_owned();
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            thread::spawn(move || {
                let artifacts = ArtifactCache::new(&source, &cache_dir).unwrap();
                let request = crate::pipeline::heif::planner::full_decoded_request(&artifacts);
                let _ = artifacts.coordinate_work(
                    &request,
                    RenderLevel::Full,
                    "panic-heif-source-decode",
                    || false,
                    |_| {
                        let (started_lock, notify) = &*started;
                        *started_lock.lock().unwrap() = true;
                        notify.notify_all();
                        let (release_lock, notify) = &*release;
                        let released = release_lock.lock().unwrap();
                        let _released = notify
                            .wait_timeout_while(released, Duration::from_secs(2), |open| !*open)
                            .unwrap();
                        panic!("intentional producer panic")
                    },
                );
            })
        };
        wait_until_started(&started);
        let waiter = {
            let cache_dir = directory.path().to_owned();
            thread::spawn(move || {
                let artifacts = ArtifactCache::new(&source, &cache_dir).unwrap();
                let request = crate::pipeline::heif::planner::preview_request(
                    &artifacts,
                    DetailRequirement::Display { min_long_edge: 8 },
                    false,
                );
                artifacts.coordinate_work(
                    &request,
                    RenderLevel::Preview,
                    "panic-heif-source-decode",
                    || false,
                    |generation| {
                        artifacts.publish(
                            jpeg(),
                            crate::media_source::test_facts(
                                ImageOrigin::PrimaryImage,
                                PixelDimensions {
                                    width: 16,
                                    height: 8,
                                },
                                true,
                            ),
                            ArtifactPresentation {
                                geometry: None,
                                orientation: OrientationState::Applied,
                                color: CacheColorState::EmbeddedOrUnknown,
                                sharpening: SharpeningState::None,
                            },
                            "panic-heif-source-decode".into(),
                            RenderLevel::Preview,
                            generation,
                            &request,
                        )
                    },
                )
            })
        };
        thread::sleep(Duration::from_millis(25));
        let (release_lock, notify) = &*release;
        *release_lock.lock().unwrap() = true;
        notify.notify_all();

        wait_for_thread(&producer);
        assert!(producer.join().is_err());
        assert_eq!(
            join_with_timeout(waiter).unwrap().render_level,
            RenderLevel::Preview
        );
    }

    #[test]
    fn queue_backpressure_does_not_break_running_result_handoff() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source-backpressure.jpg");
        DynamicImage::new_rgb8(16, 8).save(&source).unwrap();
        let publisher = Arc::new(crate::publication::ArtifactPublisher::new(
            crate::publication::ResourceRegistry::new(
                crate::publication::ResourceRegistryLimits::new(4, 1024 * 1024),
            ),
            Arc::new(DiskMediaCache::new(directory.path(), 8).unwrap()),
            1,
            0,
            1,
        ));
        let started = Arc::new((Mutex::new(false), Condvar::new()));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let produced = Arc::new(AtomicUsize::new(0));
        let run = |wait: bool, detail: DetailRequirement, level: RenderLevel| {
            let source = source.clone();
            let cache_dir = directory.path().to_owned();
            let publisher = Arc::clone(&publisher);
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            let produced = Arc::clone(&produced);
            thread::spawn(move || {
                let artifacts = ArtifactCache::new(&source, &cache_dir).unwrap();
                let request = artifacts.request(
                    detail,
                    ArtifactRequirement::Exact(ImageOrigin::RawSensor),
                    applied_srgb_requirement(),
                    false,
                );
                artifacts
                    .coordinate_work(
                        &request,
                        level,
                        "backpressure-development",
                        || false,
                        |_generation| {
                            produced.fetch_add(1, Ordering::AcqRel);
                            if wait {
                                let (started_lock, notify) = &*started;
                                *started_lock.lock().unwrap() = true;
                                notify.notify_all();
                                let (release_lock, notify) = &*release;
                                let mut released = release_lock.lock().unwrap();
                                while !*released {
                                    released = notify.wait(released).unwrap();
                                }
                            }
                            let published = publisher.publish(
                                crate::publication::ProducedArtifact {
                                    source_revision: request.source_revision.clone(),
                                    variant: VariantIdentity {
                                        presentation: applied_srgb(),
                                        policy_revision: MEDIA_CACHE_POLICY_REVISION,
                                        target: "backpressure-development".into(),
                                    },
                                    facts: crate::media_source::test_facts(
                                        ImageOrigin::RawSensor,
                                        PixelDimensions {
                                            width: 16,
                                            height: 8,
                                        },
                                        true,
                                    ),
                                    cache_generation: 0,
                                    payload: crate::publication::ProducedPayload::Encoded {
                                        bytes: jpeg(),
                                        media_type: "image/jpeg".into(),
                                        extension: "jpg".into(),
                                    },
                                },
                                true,
                            )?;
                            assert_eq!(
                                published.persistence,
                                crate::publication::PersistenceStatus::SkippedBackpressure
                            );
                            Ok(PreviewResult {
                                image_facts: None,
                                geometry: None,
                                path: std::path::PathBuf::new(),
                                width: 16,
                                height: 8,
                                kind: PreviewKind::Developed,
                                render_level: level,
                                resource: Some(crate::types::MediaResourceDescriptor {
                                    resource_id: published.resource.descriptor.resource_id.clone(),
                                    url: published.resource.descriptor.url.clone(),
                                    media_type: published.resource.descriptor.media_type,
                                }),
                                satisfaction: Some(crate::types::MediaSatisfaction::Satisfied),
                                persistence: Some(crate::types::MediaPersistence::Skipped),
                                diagnostics: None,
                            })
                        },
                    )
                    .unwrap()
            })
        };
        let full = run(true, DetailRequirement::NativeDetail, RenderLevel::Full);
        wait_until_started(&started);
        let preview = run(
            false,
            DetailRequirement::Display { min_long_edge: 8 },
            RenderLevel::Preview,
        );
        // Scheduling a thread does not prove it subscribed to the running
        // producer. Hold publication until that handoff is actually waiting.
        let cache_root = DiskMediaCache::new(directory.path(), 8)
            .unwrap()
            .root()
            .to_owned();
        let deadline = Instant::now() + Duration::from_secs(3);
        let subscribed = loop {
            let subscribed = RUNNING_WORK
                .get()
                .unwrap()
                .lock()
                .unwrap()
                .iter()
                .any(|work| work.cache_root == cache_root && Arc::strong_count(work) >= 3);
            if subscribed || Instant::now() >= deadline {
                break subscribed;
            }
            thread::sleep(Duration::from_millis(1));
        };
        let (release_lock, notify) = &*release;
        *release_lock.lock().unwrap() = true;
        notify.notify_all();
        assert!(
            subscribed,
            "preview did not subscribe to the running producer"
        );
        assert_eq!(
            join_with_timeout(full).persistence,
            Some(crate::types::MediaPersistence::Skipped)
        );
        assert_eq!(
            join_with_timeout(preview).render_level,
            RenderLevel::Preview
        );
        assert_eq!(produced.load(Ordering::Acquire), 1);
    }

    #[test]
    fn staged_running_handoff_subscribes_every_app_waiter_to_persistence() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source-staged.heif");
        std::fs::write(&source, jpeg()).unwrap();
        let started = Arc::new((Mutex::new(false), Condvar::new()));
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let persistence_gate = Arc::new((Mutex::new(false), Condvar::new()));
        let delayed_cache = Arc::new(DelayedStagedCache {
            inner: DiskMediaCache::new(directory.path(), 8).unwrap(),
            gate: Arc::clone(&persistence_gate),
        });
        let publisher = Arc::new(crate::publication::ArtifactPublisher::new(
            crate::publication::shared_resource_registry(),
            delayed_cache,
            2,
            1024 * 1024,
            1,
        ));
        let _open_gate_on_drop = OpenGateOnDrop(Arc::clone(&persistence_gate));
        let run = |producer: bool, level: RenderLevel| {
            let source = source.clone();
            let cache_dir = directory.path().to_owned();
            let started = Arc::clone(&started);
            let release = Arc::clone(&release);
            let publisher = Arc::clone(&publisher);
            thread::spawn(move || {
                with_app_publication(|| {
                    let mut artifacts = ArtifactCache::new(&source, &cache_dir).unwrap();
                    artifacts.publisher = Some(publisher);
                    let detail = if level == RenderLevel::Full {
                        DetailRequirement::NativeDetail
                    } else {
                        DetailRequirement::Display { min_long_edge: 8 }
                    };
                    let request = if level == RenderLevel::Full {
                        crate::pipeline::heif::planner::full_decoded_request(&artifacts)
                    } else {
                        crate::pipeline::heif::planner::preview_request(&artifacts, detail, false)
                    };
                    artifacts.coordinate_work(
                        &request,
                        level,
                        "staged-heif-source-decode",
                        || false,
                        |generation| {
                            assert!(producer, "waiter unexpectedly decoded the source");
                            let (started_lock, notify) = &*started;
                            *started_lock.lock().unwrap() = true;
                            notify.notify_all();
                            let (release_lock, notify) = &*release;
                            let mut released = release_lock.lock().unwrap();
                            while !*released {
                                released = notify.wait(released).unwrap();
                            }
                            drop(released);

                            let output = artifacts.temporary_jpeg().unwrap();
                            DynamicImage::new_rgb8(16, 8).save(&*output).unwrap();
                            artifacts.publish_staged(
                                output,
                                crate::media_source::test_facts(
                                    ImageOrigin::PrimaryImage,
                                    PixelDimensions {
                                        width: 16,
                                        height: 8,
                                    },
                                    true,
                                ),
                                ArtifactPresentation {
                                    geometry: None,
                                    orientation: OrientationState::Applied,
                                    color: CacheColorState::EmbeddedOrUnknown,
                                    sharpening: SharpeningState::None,
                                },
                                "staged-heif-source-decode".into(),
                                level,
                                generation,
                                &request,
                            )
                        },
                    )
                })
            })
        };

        let producer = run(true, RenderLevel::Full);
        wait_until_started(&started);
        let waiter = run(false, RenderLevel::Preview);
        thread::sleep(Duration::from_millis(25));
        let (release_lock, notify) = &*release;
        *release_lock.lock().unwrap() = true;
        notify.notify_all();

        let (producer_result, producer_completions) = join_with_timeout(producer);
        let (waiter_result, waiter_completions) = join_with_timeout(waiter);
        assert_eq!(
            producer_result.unwrap().persistence,
            Some(crate::types::MediaPersistence::Pending)
        );
        assert_eq!(
            waiter_result.unwrap().persistence,
            Some(crate::types::MediaPersistence::Pending)
        );
        assert_eq!(producer_completions.len(), 1);
        assert_eq!(waiter_completions.len(), 1);

        let (open, notify) = &*persistence_gate;
        *open.lock().unwrap() = true;
        notify.notify_all();
        for completion in producer_completions.into_iter().chain(waiter_completions) {
            let completion = completion.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(
                matches!(
                    completion,
                    crate::publication::PersistenceCompletion::Persisted { .. }
                ),
                "persistence unexpectedly failed: {completion:?}"
            );
        }
    }

    #[test]
    fn live_backend_output_survives_prune_and_clear_until_released() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source.jpg");
        DynamicImage::new_rgb8(16, 8).save(&source).unwrap();
        let artifacts = ArtifactCache::new(&source, directory.path()).unwrap();
        let output = artifacts.temporary_jpeg().unwrap();
        DynamicImage::new_rgb8(16, 8).save(&*output).unwrap();

        let maintenance = DiskMediaCache::new(directory.path(), 8).unwrap();
        maintenance.prune(0).unwrap();
        assert!(output.is_file());
        maintenance.clear().unwrap();
        assert!(output.is_file());

        let path = output.to_path_buf();
        drop(output);
        assert!(!path.exists());
    }
}
