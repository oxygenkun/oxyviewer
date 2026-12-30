//! One CoreEvent consumer per application. Only the selected request receives
//! image upgrades. Metadata delivery is bounded independently of image loading.
use crate::app::preview::{self, Photo};
use crate::browsing::grid::{Thumbnail, thumbnail};
use crate::loupe::{region::CenteredActual, warm::recent};
use crate::shell::drag::IndexOutcome;
use async_channel::{Receiver, Sender};
use oxy_core::{
    OxyApp,
    contracts::{
        AssetDetailsResult, AssetKind, ImageProjection, MediaSatisfaction, MetadataProjection,
        PreviewPriority, RenderLevel,
    },
    events::CoreEvent,
    resources::diagnostics::LoupeStage,
    resources::neighbors::{Admission, MemoryPressure, admission},
    resources::service::{LoupeOptions, LoupePreviews},
    resources::thumbnails::THUMBNAIL_SLOTS,
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
};

pub use oxy_core::resources::service::LoupeRequest as Request;

#[derive(Debug)]
pub struct NeighborBatch {
    pub id: usize,
    pub candidates: Vec<(PathBuf, Option<oxy_media::ImageDimensions>)>,
    pub sharpen: bool,
    pub generation: u64,
}

#[derive(PartialEq, Eq)]
enum NeighborLookup {
    Waiting,
    Interim,
}

struct NeighborRequest {
    path: PathBuf,
    key: String,
    rank: usize,
    full: Option<NeighborLookup>,
}

impl NeighborRequest {
    fn cancel(self, app: &OxyApp) {
        app.resource_service
            .cancel_preview(self.path, RenderLevel::Full, &self.key);
    }
}

enum PinnedSource {
    // Either side of a joined HSP conversion can arrive first.
    Hsp(std::cell::OnceCell<String>),
    // A verified TIFF Preview always precedes its selected Full.
    Tiff(String),
}

struct Active {
    // Keep one lazy media mapping across thumbnail, preview and inspector work.
    media: Option<oxy_media::MediaReadScope>,
    request: Request,
    images: Option<mpsc::Sender<Box<ImageProjection>>>,
    revision: Option<u64>,
    overlap: Option<(recent::Identity, std::sync::Weak<Vec<u8>>)>,
    pinned_source: Option<PinnedSource>,
    full: Option<mpsc::Sender<CoreEvent>>,
    upgrade_view: Option<CenteredActual>,
    neighbor: Option<NeighborRequest>,
    detail_revision: u64,
}

impl Active {
    // The projection token includes the rendering variant. Compare the
    // underlying file revision across Preview, Interim and final Full.
    fn check_source(&self, projection: &ImageProjection) -> Result<(), String> {
        let Some(source) = &self.pinned_source else {
            return Ok(());
        };
        if self.request.path != projection.path {
            return Err("Image source changed during zoom".into());
        }
        let revision = projection
            .result
            .as_ref()
            .and_then(|result| result.image_facts.as_ref())
            .map(|facts| &facts.source.revision_id)
            .filter(|id| !id.is_empty())
            .ok_or("Missing image source revision")?;
        let expected = match source {
            PinnedSource::Hsp(slot) => slot.get_or_init(|| revision.clone()),
            PinnedSource::Tiff(expected) => expected,
        };
        if expected != revision {
            return Err("Image source changed during zoom".into());
        }
        Ok(())
    }

    // Remove the selection under the lock before retiring its subscriptions.
    // Dropping the senders also wakes a pending interim-upgrade wait.
    fn retire(self, app: &OxyApp) {
        LoupeStage::SelectionEnded.record(self.request.id);
        if let Some(neighbor) = self.neighbor {
            neighbor.cancel(app);
        }
        if self.full.is_some() {
            self.request.cancel_full(&app.resource_service);
        }
        if self.images.is_some() {
            self.request.cancel(&app.resource_service);
        }
    }
}

#[derive(Clone, Default)]
pub struct Selection(Arc<Mutex<Option<Active>>>);

impl Selection {
    pub(crate) fn upgrade_view(&self, id: usize) -> Option<CenteredActual> {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .filter(|active| active.request.id == id)
            .and_then(|active| active.upgrade_view)
    }

    pub fn current(&self, id: usize) -> bool {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|a| a.request.id == id)
    }

    // Only lend the helper to a centered zoom still waiting for Fit.
    // A prepared overlap can launch Full on the next draw. After it
    // consumes the hint, the Full receiver still identifies that work.
    pub(super) fn waiting_for_fit(&self, id: usize) -> bool {
        self.0.try_lock().is_ok_and(|slot| {
            slot.as_ref().is_some_and(|active| {
                active.request.id == id
                    && active.upgrade_view.is_some()
                    && active.overlap.is_none()
                    && active.full.is_none()
            })
        })
    }

    fn detail_revision(&self, id: usize) -> Option<u64> {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .filter(|a| a.request.id == id)
            .map(|a| a.detail_revision)
    }

    fn pending_details(
        &self,
        (id, revision, paths): DetailPreloads,
    ) -> impl Iterator<Item = PathBuf> {
        paths
            .into_iter()
            .take_while(move |_| self.detail_revision(id) == Some(revision))
            .filter(|path| !oxy_media::video::is_video_candidate(path))
    }

    // The single neighbor worker registers only its Core lookup. A selected
    // Full can take over the subsequent pixel decode independently.
    fn load_neighbor(
        &self,
        id: usize,
        rank: usize,
        path: PathBuf,
        key: String,
        admission: &Admission,
        load: impl FnOnce(PathBuf, String) -> Result<Option<ImageProjection>, String>,
    ) -> Result<Option<ImageProjection>, String> {
        {
            let mut slot = self.0.lock().unwrap();
            let Some(active) = slot.as_mut().filter(|a| a.request.id == id) else {
                return Ok(None);
            };
            active.neighbor = Some(NeighborRequest {
                path: path.clone(),
                key: key.clone(),
                rank,
                full: (*admission == Admission::Full).then_some(NeighborLookup::Waiting),
            });
        }
        let result = load(path, key);
        // Core keeps the same subscriber while upgrading an interim Full.
        // This ends the neighbor batch. Keep its cancellation handle in
        // place unless a new selection or a prefetch reset already took it.
        let interim = matches!(&result, Ok(Some(projection))
            if projection.result.as_ref().and_then(|p| p.satisfaction)
                == Some(MediaSatisfaction::Interim));
        let mut slot = self.0.lock().unwrap();
        if let Some(active) = slot.as_mut().filter(|a| a.request.id == id) {
            if !interim {
                active.neighbor = None;
            } else if let Some(request) = &mut active.neighbor {
                request.full = Some(NeighborLookup::Interim);
            }
        }
        result
    }

    // Between batches only an Interim reply can leave a subscription.
    // Pressure can recover while the worker drops pixels outside the cache
    // lock. Check the current level even if new admissions are still limited.
    fn withdraw_idle_interim(&self, app: &OxyApp, cache: &crate::loupe::warm::Warm) {
        if cache.pressure_level() != MemoryPressure::Normal {
            self.withdraw_distant(app, NeighborLookup::Interim);
        }
    }

    fn withdraw_distant(&self, app: &OxyApp, lookup: NeighborLookup) {
        let neighbor = self.0.lock().unwrap().as_mut().and_then(|active| {
            active
                .neighbor
                .take_if(|n| n.rank > 0 && n.full == Some(lookup))
        });
        if let Some(neighbor) = neighbor {
            neighbor.cancel(app);
        }
    }

    // Both routes must agree on the selected file. Only an original JPEG
    // may lend its still-live bytes to Full. RAW gets a source check only.
    pub fn prepare_zoom(
        &self,
        id: usize,
        key: recent::Identity,
        original: Option<&Arc<Vec<u8>>>,
    ) -> bool {
        let mut slot = self.0.lock().unwrap();
        let Some(active) = slot.as_mut().filter(|a| a.request.id == id) else {
            return false;
        };
        active.overlap = Some((key, original.map_or_default(Arc::downgrade)));
        true
    }

    pub(super) fn check_base(&self, id: usize, projection: &ImageProjection) -> Result<(), String> {
        let mut slot = self.0.lock().unwrap();
        let active = slot
            .as_mut()
            .filter(|active| active.request.id == id)
            .ok_or("Selection superseded")?;
        // Runs before a recent Fit hit can return without decoding again.
        if active.pinned_source.is_none()
            && active.request.level == RenderLevel::Preview
            && projection.level == RenderLevel::Preview
            && projection.status == oxy_core::contracts::ResourceLoadStatus::Ready
            && AssetKind::from_path(&active.request.path) == Some(AssetKind::Tiff)
            && let Some(revision) = projection
                .result
                .as_ref()
                .and_then(oxy_media::TiffFull::preview_revision)
        {
            if active.request.path != projection.path {
                return Err("Image source changed during zoom".into());
            }
            active.pinned_source = Some(PinnedSource::Tiff(revision.to_owned()));
        }
        active.check_source(projection)
    }

    pub fn take_original(
        &self,
        id: usize,
        projection: &ImageProjection,
    ) -> Result<Option<Arc<Vec<u8>>>, String> {
        let pending = {
            let mut slot = self.0.lock().unwrap();
            let Some(active) = slot.as_mut().filter(|a| a.request.id == id) else {
                return Ok(None);
            };
            active.check_source(projection)?;
            active.overlap.take()
        };
        let Some((key, bytes)) = pending else {
            return Ok(None);
        };
        // A replacement at the same path cannot supply tiles over the
        // pending fitted image, even if both photos have the same aspect.
        if !key.same_source(projection) {
            return Err("Image source changed during zoom".into());
        }
        Ok(bytes
            .upgrade()
            .filter(|_| recent::Identity::from_projection(projection).as_ref() == Some(&key)))
    }

    fn replace(
        &self,
        app: &OxyApp,
        request: Request,
        images: Option<mpsc::Sender<Box<ImageProjection>>>,
    ) -> bool {
        let media = oxy_media::MediaReadScope::for_path(&request.path);
        let mut slot = self.0.lock().unwrap();
        // Opening a deferred grid preview reuses the visit. A reset during
        // that visit must still invalidate the interrupted metadata batch.
        let detail_revision = slot
            .as_ref()
            .filter(|a| a.request.id == request.id)
            .map_or(0, |a| a.detail_revision);
        let join_hsp = slot
            .as_ref()
            .and_then(|active| active.neighbor.as_ref())
            .is_some_and(|n| {
                n.full == Some(NeighborLookup::Waiting) && request.can_join_hsp(&n.path)
            });
        let old = slot.replace(Active {
            media,
            request,
            images,
            revision: None,
            overlap: None,
            pinned_source: join_hsp.then(|| PinnedSource::Hsp(Default::default())),
            full: None,
            upgrade_view: None,
            neighbor: None,
            detail_revision,
        });
        drop(slot);
        if let Some(old) = old {
            old.retire(app);
        }
        join_hsp
    }

    fn forward(
        &self,
        events: impl IntoIterator<Item = CoreEvent>,
        updates: Sender<(usize, MetadataProjection)>,
        inbox: crate::inspector::management::Inbox,
    ) {
        for event in events {
            match event {
                CoreEvent::Shutdown => break,
                CoreEvent::InputConfigChanged => inbox.progress(),
                CoreEvent::HeifTilePublished(_) | CoreEvent::HeifStatusUpdated(_) => {
                    if let Some(tx) = self.0.lock().unwrap().as_ref().and_then(|v| v.full.clone()) {
                        let _ = tx.send(event);
                    }
                }
                CoreEvent::LibraryDirectoriesIndexed(_) => inbox.indexed(None),
                CoreEvent::LibraryDirectoryIndexFailed(update) => {
                    inbox.indexed(Some((update.root_path, IndexOutcome::Failed)));
                }
                CoreEvent::LibraryIndexed(update) => {
                    inbox.indexed(Some((
                        update.root_path,
                        IndexOutcome::Complete(update.asset_count),
                    )));
                }
                CoreEvent::DirectoryTreeUpdated(tree) => inbox.tree(tree),
                CoreEvent::DirectoryTreeLoadFailed {
                    session_id,
                    directory,
                } => {
                    inbox.tree_failed(session_id, directory);
                }
                CoreEvent::DirectoryBrowseProgress(progress) if progress.stage == "updated" => {
                    if let Some(revision) = progress.replaced_snapshot_revision {
                        inbox.directory_updated(progress.session_id, progress.directory, revision);
                    }
                }
                CoreEvent::ImageProjectionUpdated(value) => {
                    let slot = self.0.lock().unwrap();
                    if let Some(active) = slot.as_ref()
                        && value.path == active.request.path
                        && value.level == RenderLevel::Full
                        && let Some(full) = &active.full
                    {
                        let _ = full.send(CoreEvent::ImageProjectionUpdated(value));
                        continue;
                    }
                    if let Some(active) = slot.as_ref()
                        && value.path == active.request.path
                        && value.level == active.request.level
                        && let Some(images) = &active.images
                    {
                        let _ = images.send(value);
                    }
                }
                CoreEvent::EmbeddedSyncProgress(p) => inbox.sync(p),
                CoreEvent::TagAssignmentsScanned(directory) => inbox.scanned(directory),
                CoreEvent::TagSyncStatusChanged(status) => inbox.tag_status(status),
                CoreEvent::TagScanProgress(_) => inbox.scan_progress(),
                CoreEvent::AssetTagsUpdated(path, receipt) => inbox.tags_changed(path, receipt),
                CoreEvent::MetadataProjectionUpdated(value, receipt) => {
                    let mut slot = self.0.lock().unwrap();
                    let selected = slot
                        .as_mut()
                        .filter(|active| {
                            value.path == active.request.path
                                && active.revision.is_none_or(|rev| value.state_revision > rev)
                        })
                        .map(|active| {
                            active.revision = Some(value.state_revision);
                            (active.request.id, value.clone())
                        });
                    drop(slot);
                    inbox.projection(value, receipt);
                    if let Some(update) = selected {
                        let _ = updates.force_send(update);
                    }
                }
                _ => {}
            }
        }
        self.0.lock().unwrap().take();
    }
}

// One consumer and one replaceable pending item per lane. Navigation cannot
// create an unbounded backlog of native reads or retain discarded textures.
fn lane<T: Send + 'static>(
    app: &OxyApp,
    name: &str,
    work: impl Fn(T) + Clone + Send + 'static,
) -> Result<Sender<T>, String> {
    workers(app, name, 1, work)
}

// A slow filesystem call can outlive a selection. Bound the active reads
// independently of the one replaceable pending request.
fn workers<T: Send + 'static>(
    app: &OxyApp,
    name: &str,
    count: usize,
    work: impl Fn(T) + Clone + Send + 'static,
) -> Result<Sender<T>, String> {
    let (tx, rx) = async_channel::bounded(1);
    start_workers(app, name, count, &rx, work)?;
    Ok(tx)
}

fn start_workers<T: Send + 'static>(
    app: &OxyApp,
    name: &str,
    count: usize,
    rx: &Receiver<T>,
    work: impl Fn(T) + Clone + Send + 'static,
) -> Result<(), String> {
    let stop = rx.clone();
    app.runtime.on_stop(move || {
        stop.close();
        // Drop queued reply senders even if a worker is still inside native I/O.
        while stop.try_recv().is_ok() {}
    });
    for _ in 0..count {
        let rx = rx.clone();
        let work = work.clone();
        let runtime = app.runtime.clone();
        app.runtime
            .spawn_named(name.into(), move || {
                while let Ok(item) = rx.recv_blocking() {
                    if runtime.is_stopping() {
                        break;
                    }
                    work(item);
                }
            })
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

type DetailsJob = (Request, Sender<Result<AssetDetailsResult, String>>);
type DetailPreloads = (usize, u64, Vec<PathBuf>);
type ThumbnailJob = (
    PathBuf,
    String,
    PreviewPriority,
    Sender<Result<Thumbnail, String>>,
);

pub struct Display {
    pub page: Option<Receiver<preview::EarlyPage>>,
    pub base: Receiver<Result<Photo, String>>,
    pub full: Option<Receiver<crate::loupe::full::Update>>,
}

pub struct Services {
    pub core: Arc<OxyApp>,
    #[cfg(any(target_os = "macos", windows))]
    pub(super) thumbnail_pressure: Receiver<MemoryPressure>,
    #[cfg(any(target_os = "macos", windows))]
    pressure_tx: Sender<MemoryPressure>,
    pub changes: Receiver<()>,
    pub inbox: crate::inspector::management::Inbox,
    pub edit_refreshes: oxy_core::metadata::EditRefreshWindow,
    pub pages: Sender<crate::browsing::library::PageJob>,
    thumbnails: Sender<ThumbnailJob>,
    pending_thumbnails: Receiver<ThumbnailJob>,
    selected: Selection,
    previews: Arc<LoupePreviews>,
    details: Sender<DetailsJob>,
    detail_preloads: Sender<DetailPreloads>,
    pub warm: crate::loupe::warm::Warm,
    regions: Option<Sender<crate::loupe::region::Job>>,
    pub neighbors: Sender<Option<NeighborBatch>>,
}

impl Services {
    #[cfg(any(target_os = "macos", windows, test))]
    pub(super) fn pressure_handler(&self) -> impl Fn(MemoryPressure) + Send + Sync + 'static {
        #[cfg(any(target_os = "macos", windows))]
        let thumbnails = self.pressure_tx.clone();
        let warm = self.warm.clone();
        let neighbors = self.neighbors.clone();
        let selected = self.selected.clone();
        let core = Arc::downgrade(&self.core);
        move |level| {
            oxy_core::resources::diagnostics::PressureEvent::Signal(level).record();
            // The UI needs only the latest level, even across a long frame.
            #[cfg(any(target_os = "macos", windows))]
            let _ = thumbnails.force_send(level);
            warm.pressure_changed(level);
            if level != MemoryPressure::Normal {
                // The worker cannot handle a wake while blocked in resolve_preview.
                // Drop the selection lock before cancelling its exact Core ID.
                if let Some(app) = core.upgrade() {
                    selected.withdraw_distant(&app, NeighborLookup::Waiting);
                }
                // A queued or replacement batch also checks for the request.
                // Never overwrite real work to wake the single consumer.
                let _ = neighbors.try_send(None);
            }
        }
    }

    pub fn start(
        core: Arc<OxyApp>,
        events: impl IntoIterator<Item = CoreEvent> + Send + 'static,
        updates: Sender<(usize, MetadataProjection)>,
    ) -> Result<Self, String> {
        let app = Arc::clone(&core);
        let pages = workers(
            &core,
            "gpui-library",
            2,
            move |job: crate::browsing::library::PageJob| job.run(&app),
        )?;
        // A new folder can submit all its slots while cancelled reads unwind.
        // These consumers wait for Core previews, so they must stay independent
        // of the workers that actually decode them.
        let app = Arc::clone(&core);
        let (thumbnails, pending_thumbnails) = async_channel::bounded(THUMBNAIL_SLOTS);
        start_workers(
            &core,
            "gpui-thumbnail",
            THUMBNAIL_SLOTS,
            &pending_thumbnails,
            move |(path, id, priority, reply): ThumbnailJob| {
                if !reply.is_closed() {
                    let result = thumbnail(&app, path, id, priority, || {
                        reply.is_closed() || app.runtime.is_stopping()
                    });
                    let _ = reply.try_send(result);
                }
            },
        )?;
        let selected = Selection::default();
        let listener = selected.clone();
        let (change_tx, changes) = async_channel::bounded(1);
        let inbox = crate::inspector::management::Inbox::new(change_tx);
        let events_inbox = inbox.clone();
        core.runtime
            .spawn_named("gpui-events".into(), move || {
                listener.forward(events, updates, events_inbox);
            })
            .map_err(|e| e.to_string())?;
        let previews = LoupePreviews::start(Arc::clone(&core.resource_service))?;
        let metadata = Arc::clone(&core.metadata_service);
        let metadata_selection = selected.clone();
        let details = workers(
            &core,
            "gpui-details",
            2,
            move |(request, result): DetailsJob| {
                if !result.is_closed() && metadata_selection.current(request.id) {
                    let value = metadata.details(request.path);
                    if metadata_selection.current(request.id) {
                        let _ = result.try_send(value);
                    }
                }
            },
        )?;
        let metadata = Arc::clone(&core.metadata_service);
        let selection = selected.clone();
        let runtime = core.runtime.clone();
        let detail_preloads = lane(&core, "gpui-detail-preloads", move |batch| {
            for path in selection.pending_details(batch) {
                if runtime.is_stopping() {
                    break;
                }
                let _ = metadata.preload_details(path);
            }
        })?;
        // One background request at a time. Never change foreground full selection.
        let neighbor_selection = selected.clone();
        let app = Arc::clone(&core);
        let warm = crate::loupe::warm::Warm::default();
        let cache = warm.clone();
        let trace = std::env::var_os("OXY_PREVIEW_TRACE").as_deref() == Some("1".as_ref());
        let neighbors = lane(
            &core,
            "gpui-neighbors",
            move |batch: Option<NeighborBatch>| {
                use oxy_core::resources::service::PreviewInput;
                cache.trim_idle();
                neighbor_selection.withdraw_idle_interim(&app, &cache);
                let Some(NeighborBatch {
                    id,
                    candidates,
                    sharpen,
                    generation,
                }) = batch
                else {
                    return;
                };
                for (rank, (path, hint)) in candidates.into_iter().enumerate() {
                    if !neighbor_selection.current(id) || app.runtime.is_stopping() {
                        break;
                    }
                    let Some(free) = cache.available_for(generation, rank) else {
                        break;
                    };
                    let Some(kind) = AssetKind::from_path(&path) else {
                        continue;
                    };
                    let plan = admission(kind, rank, hint, free, 0);
                    if trace {
                        println!("selection={id} neighbor={rank} plan={plan:?} warm_free={free}");
                    }
                    if plan == Admission::Skip || cache.contains(&path) {
                        continue;
                    }
                    let request_id = format!("neighbor-{id}-{rank}-{generation}");
                    let service = &app.resource_service;
                    let permitted = |size| cache.permits_in_flight(generation, kind, rank, size);
                    let result = neighbor_selection.load_neighbor(
                        id,
                        rank,
                        path,
                        request_id,
                        &plan,
                        |path, request_id| {
                            // Register first. A reset before registration invalidates
                            // this generation, a later one cancels the registered ID.
                            if !permitted(hint) {
                                return Ok(None);
                            }
                            if plan == Admission::CachedOnly {
                                return service.cached_full_neighbor(&path, &request_id, sharpen);
                            }
                            let input = service.prepare_preview_for(
                                PreviewInput {
                                    request_id,
                                    path,
                                    level: RenderLevel::Full,
                                    priority: PreviewPriority::Preload,
                                    rank: rank as u32,
                                    cross_folder: false,
                                },
                                oxy_core::resources::service::FullPurpose::Neighbor,
                            )?;
                            if !neighbor_selection.current(id) || !permitted(hint) {
                                return Ok(None);
                            }
                            service.resolve_preview(input).map(Some)
                        },
                    );
                    let projection = match result {
                        Ok(Some(projection)) => projection,
                        Ok(None) => continue,
                        Err(_) => break,
                    };
                    let key = recent::Identity::for_decode(&projection);
                    let Some(mut result) = projection.result else {
                        break;
                    };
                    let Some(resource) = result.resource.take() else {
                        break;
                    };
                    let registry = &app.media_resources;
                    let lease = registry.resolve(&resource.resource_id);
                    registry.release(&resource.resource_id);
                    if result.satisfaction == Some(MediaSatisfaction::Interim)
                        || !neighbor_selection.current(id)
                    {
                        break;
                    }
                    let Some(free) = cache.available_for(generation, rank) else {
                        break;
                    };
                    let size = (result.width, result.height).into();
                    if admission(kind, rank, Some(size), free, 0) == Admission::Skip {
                        continue;
                    }
                    let Some(lease) = lease else { break };
                    let speculative = || neighbor_selection.current(id) && permitted(Some(size));
                    let Ok(bytes) = registry.materialize_cancellable(&lease, || {
                        app.runtime.is_stopping() || !speculative()
                    }) else {
                        break;
                    };
                    drop(lease);
                    if !neighbor_selection.current(id) || app.runtime.is_stopping() {
                        break;
                    }
                    if !cache.can_decode_neighbor(generation, kind, rank, size, bytes.capacity()) {
                        continue;
                    }
                    let start = trace.then(std::time::Instant::now);
                    let bytes = Arc::new(bytes);
                    let decoding = key.and_then(|key| cache.decoding(generation, key, &bytes));
                    // A selected Full may claim these bytes during native decode.
                    // Only lend the JPEG helper to a current centered zoom.
                    let zooming = || {
                        decoding
                            .as_ref()
                            .and_then(|d| d.zoom_owner())
                            .is_some_and(|owner| neighbor_selection.current(owner))
                    };
                    let source = oxy_media::zoom_artifact_source(&bytes, &result, zooming, || {
                        app.runtime.is_stopping()
                            || !(speculative()
                                || decoding
                                    .as_ref()
                                    .and_then(|d| d.owner())
                                    .is_some_and(|owner| neighbor_selection.current(owner)))
                    });
                    // Stop accepting claims before preparing speculative frames.
                    let nearest_jpeg = rank == 0 && decoding.is_some() && kind == AssetKind::Jpeg;
                    let consumer = decoding.and_then(|d| d.finish());
                    let source_len = bytes.len();
                    let mut bytes = bytes;
                    let claimed = consumer.is_some();
                    let mut handed_to = None;
                    let mut pending = None;
                    let mut preparation = trace.then(crate::loupe::warm::PreparationTrace::default);
                    let pixels = source.and_then(|pixels| {
                        if let Some((owner, tx)) = consumer {
                            if !app.runtime.is_stopping()
                                && neighbor_selection.current(owner)
                                && tx.send(pixels).is_ok()
                            {
                                handed_to = Some(owner);
                            }
                            return Ok(None);
                        }
                        if nearest_jpeg && !matches!(pixels, oxy_media::NativePixels::Rgba(_)) {
                            let (w, h) = pixels.dimensions();
                            let Some(mut entry) = cache.publishing(
                                generation,
                                rank,
                                projection.path.clone(),
                                (w, h),
                                true,
                            ) else {
                                return Ok(None);
                            };
                            if !entry.release_input(&mut bytes, w as usize * h as usize * 4, || {
                                (!app.runtime.is_stopping()).then(|| neighbor_selection.current(id))
                            }) {
                                return Ok(None);
                            }
                            pending = Some(entry);
                        }
                        crate::loupe::warm::Pixels::prepare_with_trace(
                            pixels,
                            kind,
                            rank,
                            bytes.capacity(),
                            preparation.as_mut(),
                            || {
                                if app.runtime.is_stopping() {
                                    return None;
                                }
                                let current = neighbor_selection.current(id);
                                match &pending {
                                    Some(entry) => entry.available(current),
                                    None if current => cache.available_for(generation, rank),
                                    None => None,
                                }
                            },
                        )
                    });
                    if let Some(start) = start {
                        let decode_us = start.elapsed().as_micros();
                        let handoff = handed_to
                            .map_or_else(String::new, |owner| format!(" handed_to={owner}"));
                        let prepared = preparation.map_or_else(String::new, |p| p.fields(&pixels));
                        println!(
                            "selection={id} neighbor={rank} decode_us={decode_us} source_bytes={} pixel_bytes={} current={}{handoff}{prepared}",
                            source_len,
                            pixels
                                .as_ref()
                                .ok()
                                .and_then(Option::as_ref)
                                .map_or(0, crate::loupe::warm::Pixels::storage_bytes),
                            neighbor_selection.current(id)
                        );
                    }
                    let pixels = match pixels {
                        Ok(Some(pixels)) => pixels,
                        Ok(None) if !claimed => continue,
                        _ => break,
                    };
                    if app.runtime.is_stopping() {
                        break;
                    }
                    // Register before checking the selection. A new Full can
                    // revoke us even while hashing the source.
                    let pending = pending.or_else(|| {
                        cache.publishing(
                            generation,
                            rank,
                            projection.path,
                            pixels.dimensions(),
                            false,
                        )
                    });
                    if let Some(entry) = pending
                        && entry.available(neighbor_selection.current(id)).is_some()
                    {
                        entry.publish(&bytes, result.geometry, pixels, || {
                            app.runtime.is_stopping()
                        });
                    }
                }
            },
        )?;
        #[cfg(any(target_os = "macos", windows))]
        let (pressure_tx, thumbnail_pressure) = async_channel::bounded(1);
        Ok(Self {
            changes,
            #[cfg(any(target_os = "macos", windows))]
            thumbnail_pressure,
            #[cfg(any(target_os = "macos", windows))]
            pressure_tx,
            pages,
            thumbnails,
            pending_thumbnails,
            inbox,
            edit_refreshes: crate::inspector::management::edit_refresh_window(&core),
            core,
            regions: None,
            neighbors,
            warm,
            selected,
            previews,
            details,
            detail_preloads,
        })
    }

    // Start at most one worker, only after opening an oversized image.
    // One queued region can replace another as the viewport moves.
    pub fn request_region(&mut self, job: crate::loupe::region::Job) -> Result<(), String> {
        if self.regions.is_none() {
            let selected = self.selected.clone();
            let runtime = self.core.runtime.clone();
            self.regions = Some(lane(
                &self.core,
                "gpui-loupe-region",
                move |job: crate::loupe::region::Job| {
                    let id = job.id;
                    job.run(|| runtime.is_stopping() || !selected.current(id));
                },
            )?);
        }
        job.enqueue(self.regions.as_ref().unwrap(), |id, revision| {
            oxy_core::resources::diagnostics::LoupeRegionStage::Cancelled.record(id, revision);
        })
    }

    pub fn discard_pending_thumbnails(&self) {
        while self.pending_thumbnails.try_recv().is_ok() {}
    }

    pub fn request_thumbnail(
        &self,
        path: PathBuf,
        id: String,
        priority: PreviewPriority,
    ) -> Result<Receiver<Result<Thumbnail, String>>, String> {
        let (tx, rx) = async_channel::bounded(1);
        self.thumbnails
            .try_send((path, id, priority, tx))
            .map_err(|error| error.to_string())?;
        Ok(rx)
    }

    #[cfg(test)]
    pub fn full(&self) -> async_channel::Receiver<crate::loupe::full::Update> {
        self.full_with(LoupeOptions::default(), None)
    }

    pub(crate) fn prepare_raw_zoom(&self, id: usize, hint: preview::RawZoom) -> bool {
        hint.bytes <= hint.recent.available() && self.selected.prepare_zoom(id, hint.source, None)
    }

    pub(crate) fn waiting_for_fit(&self, id: usize) -> bool {
        self.selected.waiting_for_fit(id)
    }

    // RAW and TIFF upgrades can start before zoom. A draw must never
    // wait for the worker in order to suggest a tile order.
    pub(crate) fn update_upgrade_view(&self, id: usize, view: Option<CenteredActual>) {
        if let Ok(mut slot) = self.selected.0.try_lock()
            && let Some(active) = slot.as_mut().filter(|a| a.request.id == id)
        {
            active.upgrade_view = view;
        }
    }

    pub fn full_with(
        &self,
        options: LoupeOptions,
        initial: Option<CenteredActual>,
    ) -> async_channel::Receiver<crate::loupe::full::Update> {
        let (job, rx) = self.full_receiver(initial);
        if let Some(mut job) = job {
            let app = Arc::clone(&self.core);
            let selected = self.selected.clone();
            if let Some(revision) = job.tiff_revision.take() {
                self.previews
                    .submit_tiff_full(job.request.clone(), revision, move |delivery| {
                        job.present_tiff(&app, &selected, delivery);
                    });
            } else {
                self.previews
                    .submit_full(job.request.clone(), options, move |delivery| {
                        job.present(&app, &selected, delivery);
                    });
            }
        }
        rx
    }

    fn full_receiver(
        &self,
        initial: Option<CenteredActual>,
    ) -> (
        Option<crate::loupe::full::Job>,
        Receiver<crate::loupe::full::Update>,
    ) {
        let (output, rx) = async_channel::bounded(crate::loupe::full::SMALL_TILE_SLOTS);
        let (tx, events) = mpsc::channel();
        let selection_generation = self.warm.selection_generation();
        let job = self.selected.0.lock().unwrap().as_mut().map(|active| {
            active.full = Some(tx);
            crate::loupe::full::Job {
                initial,
                tiff_revision: match &active.pinned_source {
                    Some(PinnedSource::Tiff(revision)) => Some(revision.clone()),
                    _ => None,
                },
                warm: self.warm.clone(),
                selection_generation,
                request: active.request.clone(),
                events,
                output,
            }
        });
        (job, rx)
    }

    /// Changing the prefetch count leaves the selected photo and its details
    /// alone. Stop issuing work from both old neighbor batches.
    pub fn reset_prefetch(&self) {
        self.warm.begin(&[]);
        let neighbor = {
            let mut slot = self.selected.0.lock().unwrap();
            let Some(active) = slot.as_mut() else {
                return;
            };
            active.detail_revision = active.detail_revision.wrapping_add(1);
            active.neighbor.take()
        };
        if let Some(neighbor) = neighbor {
            neighbor.cancel(&self.core);
        }
    }

    pub fn cancel(&self) {
        self.warm.clear();
        let previous = self.selected.0.lock().unwrap().take();
        if let Some(active) = previous {
            active.retire(&self.core);
        }
    }

    fn select(&self, request: Request, loupe: bool) -> (recent::Selection, bool) {
        // Invalidate the old Fit worker before replacing its request. It can
        // still be packing pixels when a grid or video selection skips Fit.
        let (recent, wake) = self.warm.select_and_check_trim(&request.path, loupe);
        let join_hsp = self.selected.replace(&self.core, request, None);
        if wake {
            // A pending batch rechecks the latest path before running.
            let _ = self.neighbors.try_send(None);
        }
        (recent, join_hsp)
    }

    pub fn select_grid(&self, request: Request) {
        self.select(request, false);
    }

    #[cfg(any(test, feature = "quality-check"))]
    pub fn preview(&self, request: Request) -> Receiver<Result<Photo, String>> {
        self.open(request, None).base
    }

    pub fn open(&self, request: Request, options: Option<LoupeOptions>) -> Display {
        let (recent, join_hsp) = self.select(request.clone(), true);
        let full_recent = recent.clone();
        let (result, base) = async_channel::bounded(3);
        let (page_tx, page) = if let Some(options) = options
            && match (AssetKind::from_path(&request.path), request.level) {
                (Some(AssetKind::Jpeg), RenderLevel::Full) => true,
                (Some(AssetKind::Raw), RenderLevel::Preview) => {
                    !options.has_thumbnail && !options.standalone
                }
                _ => false,
            } {
            let (tx, rx) = async_channel::bounded(1);
            (
                Some(preview::PageRequest {
                    tx,
                    needs_base: !options.has_thumbnail,
                    standalone: options.standalone,
                }),
                Some(rx),
            )
        } else {
            (None, None)
        };
        let frames = result.clone();
        let selection = self.selected.clone();
        let app = Arc::clone(&self.core);
        let load = move |request: Request, prepared: Result<_, String>| {
            let id = request.id;
            let (tx, images) = mpsc::channel();
            {
                let mut slot = selection.0.lock().unwrap();
                let Some(active) = slot.as_mut().filter(|a| a.request.id == id) else {
                    return;
                };
                active.request.level = request.level;
                active.images = Some(tx);
            }
            let photo = prepared.and_then(|input| {
                preview::load(&app, &images, &request, &selection, input, recent, page_tx)
            });
            let mut slot = selection.0.lock().unwrap();
            if let Some(active) = slot.as_mut().filter(|a| a.request.id == id) {
                active.images = None;
                drop(slot);
                let _ = result.try_send(photo);
            }
        };
        if let Some(options) = options.filter(|_| request.parallel_full()) {
            let (job, full) = self.full_receiver(None);
            let app = Arc::clone(&self.core);
            let selected = self.selected.clone();
            let current = selected.clone();
            let id = request.id;
            self.previews.open(
                request,
                options,
                load,
                move |frame| {
                    if !current.current(id) || frames.is_closed() {
                        return;
                    }
                    let started = std::time::Instant::now();
                    let _ = frames.try_send(Ok(Photo {
                        size: frame.pixels.dimensions(),
                        display_size: Some(frame.display_size),
                        image: preview::drawable(frame.pixels),
                        bytes: frame.source_bytes,
                        ready: frame.elapsed,
                        pixels: started.elapsed(),
                        reused: false,
                        #[cfg(feature = "quality-check")]
                        diagnostics: None,
                    }));
                },
                move |delivery| {
                    job.is_some_and(|job| {
                        // Native HEIF can deliver Full without ever loading Fit.
                        full_recent.prepare_load();
                        job.present(&app, &selected, delivery)
                    })
                },
            );
            Display {
                page,
                base,
                full: Some(full),
            }
        } else {
            self.previews.submit(request, load);
            // A speculative HSP transcode can occupy the conversion budget
            // until the decoder returns. Register the selected waiter before Fit
            // finishes, but only with a thumbnail already on screen.
            let full = options
                .filter(|options| join_hsp && options.has_thumbnail)
                .map(|options| self.full_with(options, None));
            Display { page, base, full }
        }
    }

    pub fn selected_media_opens(&self) -> Option<usize> {
        let active = self.selected.0.lock().unwrap();
        active
            .as_ref()?
            .media
            .as_ref()
            .map(oxy_media::MediaReadScope::content_opens)
    }

    pub fn preload_details(&self, id: usize, paths: Vec<PathBuf>) {
        if !paths.is_empty()
            && let Some(revision) = self.selected.detail_revision(id)
        {
            let _ = self.detail_preloads.force_send((id, revision, paths));
        }
    }

    pub fn details(&self, request: Request) -> Receiver<Result<AssetDetailsResult, String>> {
        let (tx, rx) = async_channel::bounded(1);
        let _ = self.details.force_send((request, tx));
        rx
    }
}

// OxyApp profiles share a process-wide media registry. Keep other tests from
// publishing previews while a test checks for outstanding leases at shutdown.
#[cfg(test)]
pub(crate) fn isolate_preview_registry() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxy_core::contracts::ResourceLoadStatus;
    use std::time::Duration;

    #[test]
    fn jpeg_fit_helper_yields_to_prepared_and_active_full() {
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        let selected = &services.selected;
        let projection = recent::tests::projection();
        let key = recent::Identity::from_projection(&projection).unwrap();
        services.select_grid(Request::new(1, projection.path.clone()));
        let target = CenteredActual::new((880., 640.), 2.);
        assert!(!selected.waiting_for_fit(1));
        services.update_upgrade_view(1, target);
        assert!(selected.waiting_for_fit(1));
        services.update_upgrade_view(1, None);
        assert!(!selected.waiting_for_fit(1));
        services.update_upgrade_view(1, target);
        assert!(selected.waiting_for_fit(1));
        {
            let _busy = selected.0.lock().unwrap();
            assert!(!selected.waiting_for_fit(1));
        }
        assert!(selected.prepare_zoom(1, key, None));
        assert!(!selected.waiting_for_fit(1));
        let _full = services.full_receiver(None);
        assert!(selected.take_original(1, &projection).unwrap().is_none());
        assert!(!selected.waiting_for_fit(1));
        services.select_grid(Request::new(2, projection.path));
        assert!(!selected.waiting_for_fit(1));
        assert!(!selected.waiting_for_fit(2));
        assert!(services.core.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn verified_tiff_preview_pins_only_the_selected_file_across_full_variants() {
        use oxy_media::types::{DisplayDimensions, EncodedDimensions};

        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        let path = profile.paths().data_dir.join("selected.tif");
        services.select_grid(Request::new(1, path.clone()));
        let selected = &services.selected;
        let revision = || services.full_receiver(None).0.unwrap().tiff_revision;
        let mut base = recent::tests::projection();
        base.path = path.clone();
        // An ordinary embedded preview must not enable the strip reader.
        selected.check_base(1, &base).unwrap();
        assert!(revision().is_none());

        let result = base.result.as_mut().unwrap();
        (result.width, result.height) = (1620, 1080);
        let facts = result.image_facts.as_mut().unwrap();
        facts.source.candidate_id = "nikon-tiff-preview".into();
        facts.encoded_dimensions = EncodedDimensions((1620, 1080).into());
        facts.source.encoded_dimensions = Some(facts.encoded_dimensions);
        facts.display_dimensions = DisplayDimensions((1620, 1080).into());
        facts.source.display_dimensions = facts.display_dimensions;
        facts.detail.sampled_dimensions = facts.display_dimensions;
        facts.detail.reference_dimensions = DisplayDimensions((8256, 5504).into());
        facts.detail.region.width = 8256;
        facts.detail.region.height = 5504;
        base.path = path.with_file_name("wrong.tif");
        assert!(selected.check_base(1, &base).is_err());
        assert!(revision().is_none());
        base.path = path.clone();
        selected.check_base(1, &base).unwrap();
        assert_eq!(revision().as_deref(), Some("source"));

        let mut full = base.clone();
        full.level = RenderLevel::Full;
        full.source_revision = "other-variant".into();
        full.result.as_mut().unwrap().render_level = RenderLevel::Full;
        assert!(selected.take_original(1, &full).unwrap().is_none());
        full.result
            .as_mut()
            .unwrap()
            .image_facts
            .as_mut()
            .unwrap()
            .source
            .revision_id = "replacement".into();
        assert!(selected.take_original(1, &full).is_err());
        assert_eq!(revision().as_deref(), Some("source"));

        services.select_grid(Request::new(2, path));
        assert!(selected.check_base(1, &base).is_err());
        assert!(revision().is_none());
        assert!(services.core.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn raw_upgrade_uses_only_the_last_draw_of_the_current_selection() {
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        let path = profile.paths().data_dir.join("same.arw");
        let target = CenteredActual::new((880., 640.), 2.);
        services.select(Request::new(1, path.clone()), true);
        assert!(services.selected.upgrade_view(1).is_none());
        // A busy selection is skipped without blocking the draw.
        {
            let _busy = services.selected.0.lock().unwrap();
            services.update_upgrade_view(1, target);
        }
        assert!(services.selected.upgrade_view(1).is_none());
        services.update_upgrade_view(1, target);
        assert!(services.selected.upgrade_view(1).is_some());
        services.update_upgrade_view(1, None);
        assert!(services.selected.upgrade_view(1).is_none());
        services.update_upgrade_view(1, target);
        services.select(Request::new(2, path), true);
        services.update_upgrade_view(1, target);
        assert!(services.selected.upgrade_view(1).is_none());
        assert!(services.selected.upgrade_view(2).is_none());
        assert!(services.core.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn blocked_reads_bound_workers_and_shutdown_releases_queued_replies() {
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, _events) = OxyApp::open(profile.paths()).unwrap();
        let (tx, rx) = async_channel::bounded(THUMBNAIL_SLOTS);
        let (resume, paused) = async_channel::bounded(THUMBNAIL_SLOTS);
        let (started, observed) = mpsc::channel();
        start_workers(
            &app,
            "test-reads",
            THUMBNAIL_SLOTS,
            &rx,
            move |reply: mpsc::Sender<()>| {
                started.send(std::thread::current().id()).unwrap();
                let _ = paused.recv_blocking();
                let _ = reply.send(());
            },
        )
        .unwrap();
        let timeout = Duration::from_secs(3);
        let wave = || {
            let (reply, completed) = mpsc::channel();
            for _ in 0..THUMBNAIL_SLOTS {
                tx.try_send(reply.clone()).unwrap();
            }
            completed
        };
        let active = || {
            (0..THUMBNAIL_SLOTS)
                .map(|_| observed.recv_timeout(timeout).unwrap())
                .collect::<std::collections::HashSet<_>>()
        };
        let first = wave();
        let threads = active();
        assert_eq!(threads.len(), THUMBNAIL_SLOTS);
        for _ in 0..THUMBNAIL_SLOTS {
            resume.try_send(()).unwrap();
        }
        for _ in 0..THUMBNAIL_SLOTS {
            first.recv_timeout(timeout).unwrap();
        }
        let _second = wave();
        assert_eq!(active(), threads);
        let queued = wave();
        assert!(tx.is_full());
        app.runtime.stop();
        assert_eq!(
            queued.recv_timeout(timeout),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        drop(resume);
        assert!(app.shutdown(timeout));
    }

    #[test]
    fn idle_pressure_trims_distant_pixels_without_waiting_for_another_selection() {
        use crate::loupe::warm::Pixels;
        use std::time::Instant;

        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        let paths =
            ["near.jpg", "far.jpg", "current.jpg"].map(|name| profile.paths().data_dir.join(name));
        let warm = &services.warm;
        let generation = warm.begin(&paths);
        for (rank, path) in paths.iter().enumerate() {
            let rgba = oxy_media::NativePixels::Rgba(image::RgbaImage::new(8, 8));
            warm.publishing(generation, rank, path.clone(), (8, 8), false)
                .unwrap()
                .put(b"pixels", None, Pixels::Source(rgba));
        }
        // A notification can arrive before Full has taken its prefetched
        // pixels. Protect that path even when it was the last candidate.
        services.select(Request::new(1, paths[2].clone()), true);
        let pressure = services.pressure_handler();
        pressure(MemoryPressure::Warning);
        warm.trim_idle();
        assert_eq!(warm.pressure_level(), MemoryPressure::Warning);
        assert!(warm.contains(&paths[1]));
        pressure(MemoryPressure::Critical);
        let deadline = Instant::now() + Duration::from_secs(2);
        while warm.contains(&paths[1]) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        let retained = paths.each_ref().map(|path| warm.contains(path));
        assert!(services.core.shutdown(Duration::from_secs(2)));
        assert_eq!(retained, [true, false, true]);
    }

    #[test]
    fn idle_pressure_rechecks_a_grid_selection_after_the_first_trim() {
        use std::time::Instant;

        let _registry = isolate_preview_registry();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        let recent = || services.warm.retained_sample().0.0;
        let wait_for_trim = |before| {
            let deadline = Instant::now() + Duration::from_secs(2);
            while recent() == before && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            recent()
        };
        for id in 1..=3 {
            let path = profile.paths().data_dir.join(format!("{id}.jpg"));
            image::RgbImage::new(80, 60).save(&path).unwrap();
            services
                .preview(Request::new(id, path))
                .recv_blocking()
                .unwrap()
                .unwrap();
        }
        // Removing the oldest Fit proves the first wake already ran. The
        // selected photo and its comparison partner are still protected.
        let before = recent();
        services.pressure_handler()(MemoryPressure::Critical);
        let pair = wait_for_trim(before);
        assert!(pair > 0 && pair < before);

        // No second pressure signal or foreground load follows this change.
        services.select_grid(Request::new(4, profile.paths().data_dir.join("other.jpg")));
        let remaining = wait_for_trim(pair);
        assert!(services.core.shutdown(Duration::from_secs(3)));
        assert_eq!(remaining, 0);
    }

    #[test]
    #[ignore = "requires the local camera JPEGs"]
    fn idle_pressure_preserves_the_nearest_camera_predecode() {
        use std::time::Instant;
        let _registry = isolate_preview_registry();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras")
            .canonicalize()
            .unwrap();
        let paths = [fixture.join("nikon_z50.JPG"), fixture.join("sony_fx3.JPG")];
        let current = services
            .preview(Request::new(1, fixture.join("canon_eos_r6.JPG")))
            .recv_blocking()
            .unwrap()
            .unwrap();
        let warm = &services.warm;
        let generation = warm.begin(&paths);
        services
            .neighbors
            .try_send(Some(NeighborBatch {
                id: 1,
                candidates: paths.iter().map(|path| (path.clone(), None)).collect(),
                sharpen: false,
                generation,
            }))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !warm.contains(&paths[1]) {
            assert!(
                Instant::now() < deadline,
                "second predecode did not complete"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        let (before, _) = warm.retained_sample();
        let pressure = services.pressure_handler();
        pressure(MemoryPressure::Critical);
        let deadline = Instant::now() + Duration::from_secs(2);
        while warm.contains(&paths[1]) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        let (after, _) = warm.retained_sample();
        let [near, far] = paths.each_ref().map(|path| {
            let (w, h) = image::image_dimensions(path).unwrap();
            w as usize * h as usize * 4
        });
        assert_eq!(before.1, near + far);
        assert!(before.0 > 0);
        assert_eq!(after, (before.0, near));
        drop(current);
        services
            .preview(Request::new(2, paths[0].clone()))
            .recv_blocking()
            .unwrap()
            .unwrap();
        let full = services.full();
        loop {
            if let crate::loupe::full::Update::Finished(result) = full.recv_blocking().unwrap() {
                result.unwrap();
                break;
            }
        }
        assert_eq!(warm.hits(), 1);
        services.cancel();
        assert!(services.core.shutdown(Duration::from_secs(3)));
        let stats = services.core.media_resources.stats();
        assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
        eprintln!("idle pressure, retained (recent, neighbors) in bytes {before:?} -> {after:?}");
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn hsp_selection_joins_only_the_matching_producer_with_a_drawable_base() {
        let _registry = isolate_preview_registry();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        let root = profile.paths().data_dir;
        for (i, (next, selected, plan, has_thumbnail, reset, join)) in [
            ("a.HSP", "a.HSP", Admission::Full, true, false, true),
            ("a.hsp", "a.hsp", Admission::Full, true, false, true),
            ("a.hsp", "a.hsp", Admission::Full, false, false, false),
            ("a.hsp", "b.hsp", Admission::Full, true, false, false),
            ("a.tif", "a.tif", Admission::Full, true, false, false),
            ("a.HSP", "a.HSP", Admission::CachedOnly, true, false, false),
            ("a.HSP", "a.HSP", Admission::Full, true, true, false),
        ]
        .into_iter()
        .enumerate()
        {
            // Replace a selection exactly while its neighbor is registered.
            // This checks admission only. Neither path needs a real file.
            let id = 2 * i + 1;
            services.select_grid(Request::new(id, root.join("first.jpg")));
            services
                .selected
                .load_neighbor(
                    id,
                    0,
                    root.join(next),
                    format!("neighbor-{id}-0-1"),
                    &plan,
                    |_, _| {
                        if reset {
                            services.reset_prefetch();
                        }
                        let options = LoupeOptions {
                            has_thumbnail,
                            ..Default::default()
                        };
                        let display =
                            services.open(Request::new(id + 1, root.join(selected)), Some(options));
                        assert_eq!(display.full.is_some(), join, "case {i}");
                        assert!(services.selected.current(id + 1));
                        if join {
                            // Supply the same file facts in both orders, then
                            // simulate a replacement at the identical path.
                            let mut projection = recent::tests::projection();
                            projection.path = root.join(selected);
                            let base =
                                |p: &ImageProjection| services.selected.check_base(id + 1, p);
                            let full =
                                |p: &ImageProjection| services.selected.take_original(id + 1, p);
                            if i == 0 {
                                base(&projection).unwrap();
                            } else {
                                full(&projection).unwrap();
                            }
                            projection.source_revision = "other-variant".into();
                            base(&projection).unwrap();
                            full(&projection).unwrap();
                            let facts = projection
                                .result
                                .as_mut()
                                .unwrap()
                                .image_facts
                                .as_mut()
                                .unwrap();
                            facts.source.revision_id = "replacement".into();
                            assert!(full(&projection).is_err());
                            assert!(base(&projection).is_err());
                        }
                        Ok(None)
                    },
                )
                .unwrap();
        }
        services.cancel();
        assert!(services.core.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn pressure_withdraws_only_a_distant_full_before_the_worker_can_handle_its_wake() {
        use oxy_core::resources::neighbors::MemoryPressure::{Critical, Normal, Warning};
        use oxy_core::resources::service::{FullPurpose, PreviewInput};

        let _registry = isolate_preview_registry();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let mut services =
            Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        // Hold the wake until the lookup returns, as on the single neighbor lane.
        let (tx, wake) = async_channel::bounded(1);
        services.neighbors = tx;
        let pressure = services.pressure_handler();
        let selected = profile.paths().data_dir.join("selected.jpg");
        let path = selected.with_file_name("neighbor.jpg");
        for file in [&selected, &path] {
            image::RgbImage::new(80, 60).save(file).unwrap();
        }
        services
            .preview(Request::new(1, selected))
            .recv_blocking()
            .unwrap()
            .unwrap();
        let service = &services.core.resource_service;
        for (i, (rank, level)) in [(1, Warning), (1, Critical), (0, Critical)]
            .into_iter()
            .enumerate()
        {
            let reply = services.selected.load_neighbor(
                1,
                rank,
                path.clone(),
                format!("neighbor-1-{rank}-{i}"),
                &Admission::Full,
                |path, request_id| {
                    let input = service.prepare_preview_for(
                        PreviewInput {
                            request_id,
                            path,
                            level: RenderLevel::Full,
                            priority: PreviewPriority::Preload,
                            rank: rank as u32,
                            cross_folder: false,
                        },
                        FullPurpose::Neighbor,
                    )?;
                    // Last in-flight check passed. Core has yet to admit the ID.
                    pressure(level);
                    service.resolve_preview(input).map(Some)
                },
            );
            assert!(wake.try_recv().unwrap().is_none());
            assert!(services.selected.current(1));
            if let Ok(Some(p)) = &reply {
                let resource = p.result.as_ref().unwrap().resource.as_ref().unwrap();
                services.core.media_resources.release(&resource.resource_id);
            }
            if rank == 0 {
                assert!(reply.unwrap().is_some());
            } else {
                assert!(
                    matches!(reply, Err(ref e) if e.contains("cancelled before admission")),
                    "distant Full reached Core under {level:?}"
                );
            }
            pressure(Normal);
        }
        assert!(services.core.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn opening_the_deferred_grid_preview_preserves_a_prefetch_reset() {
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        let root = profile.paths().data_dir;
        let request = Request::new(1, root.join("selected.jpg"));
        services.select_grid(request.clone());
        let selection = &services.selected;
        let pending = || {
            let revision = selection.detail_revision(1).unwrap();
            selection.pending_details((
                1,
                revision,
                vec![root.join("one.jpg"), root.join("two.jpg")],
            ))
        };
        let mut stale = pending();
        assert_eq!(stale.next(), Some(root.join("one.jpg")));
        services.reset_prefetch();
        let mut current = pending();

        // The grid deferred its preview. Opening it keeps the same visit ID.
        services.select(request, true);
        assert_eq!(stale.next(), None);
        assert_eq!(current.next(), Some(root.join("one.jpg")));
        services.select_grid(Request::new(2, root.join("other.jpg")));
        assert_eq!(current.next(), None);
        assert!(services.core.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn resetting_prefetch_withdraws_only_the_speculative_requests() {
        use oxy_core::resources::neighbors::MemoryPressure::{Critical, Normal, Warning};
        use oxy_core::resources::service::{FullPurpose, PreviewInput};
        let _registry = isolate_preview_registry();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        let selected = profile.paths().data_dir.join("selected.jpg");
        let neighbor = selected.with_file_name("neighbor.jpg");
        for path in [&selected, &neighbor] {
            image::RgbImage::new(80, 60).save(path).unwrap();
        }
        let visit = |id| Request::new(id, selected.clone());
        services.preview(visit(1)).recv_blocking().unwrap().unwrap();
        let generation = services.warm.begin(std::slice::from_ref(&neighbor));
        let selection = &services.selected;
        let revision = selection.detail_revision(1).unwrap();
        let mut pending =
            selection.pending_details((1, revision, vec![neighbor.clone(), "later.jpg".into()]));
        assert_eq!(pending.next(), Some(neighbor.clone()));

        // Pause after preparation, just before the Core admission check.
        let service = &services.core.resource_service;
        let prepare = |request_id, path, rank| {
            service
                .prepare_preview_for(
                    PreviewInput {
                        request_id,
                        path,
                        level: RenderLevel::Full,
                        priority: PreviewPriority::Preload,
                        rank,
                        cross_folder: false,
                    },
                    FullPurpose::Neighbor,
                )
                .unwrap()
        };
        let other = prepare("other".into(), neighbor.clone(), 0);
        let result = selection.load_neighbor(
            1,
            0,
            neighbor,
            "neighbor-1-0-1".into(),
            &Admission::Full,
            |path, key| {
                let input = prepare(key, path, 0);
                services.reset_prefetch();
                service.resolve_preview(input).map(Some)
            },
        );
        assert!(result.unwrap_err().contains("cancelled before admission"));
        assert!(services.warm.available(generation).is_none());
        assert_eq!(pending.next(), None);
        assert!(selection.current(1));
        let mut projection = service.resolve_preview(other).unwrap();
        let result = projection.result.as_mut().unwrap();
        let resource = result.resource.as_ref().unwrap();
        services.core.media_resources.release(&resource.resource_id);

        // Simulate the interim reply. Use a prepared request as a probe
        // for withdrawal of that ID, independently of the native decoder.
        result.satisfaction = Some(MediaSatisfaction::Interim);
        let simulate = |rank, generation| {
            let path = projection.path.clone();
            let key = format!("neighbor-1-{rank}-{generation}");
            let upgrade = prepare(key.clone(), path.clone(), rank as u32);
            selection
                .load_neighbor(1, rank, path, key, &Admission::Full, |_, _| {
                    Ok(Some(projection.clone()))
                })
                .unwrap()
                .unwrap();
            upgrade
        };
        let other = prepare("still-wanted".into(), projection.path.clone(), 1);
        let warm = &services.warm;
        let withdraw = || selection.withdraw_idle_interim(&services.core, warm);
        let pending_rank = || {
            let slot = selection.0.lock().unwrap();
            slot.as_ref().unwrap().neighbor.as_ref().map(|n| n.rank)
        };
        let cached = selected.with_file_name("cached.jpg");
        let generation = warm.begin(&[
            selected.with_file_name("near.jpg"),
            projection.path.clone(),
            cached.clone(),
        ]);
        let pixels = oxy_media::NativePixels::Rgba(image::RgbaImage::new(8, 8));
        warm.publishing(generation, 2, cached.clone(), (8, 8), false)
            .unwrap()
            .put(b"pixels", None, crate::loupe::warm::Pixels::Source(pixels));
        assert!(warm.contains(&cached));
        for (level, batch) in [(Warning, generation), (Critical, generation + 1)] {
            let far = simulate(1, batch);
            // A delayed wake must use current pressure. Admission during
            // recovery still allows only the first slot.
            warm.pressure_changed(level);
            warm.pressure_changed(Normal);
            warm.trim_idle();
            withdraw();
            assert_eq!(pending_rank(), Some(1));

            // Recovery can also arrive after the trim has taken its snapshot
            // and released the cache lock, before withdrawing the Core ID.
            warm.pressure_changed(level);
            warm.trim_idle();
            assert_eq!(warm.contains(&cached), level == Warning);
            warm.pressure_changed(Normal);
            withdraw();
            assert_eq!(pending_rank(), Some(1));

            warm.pressure_changed(level);
            warm.trim_idle();
            withdraw();
            let error = service.resolve_preview(far).unwrap_err();
            assert!(error.contains("cancelled before admission"));
            warm.pressure_changed(Normal);
        }
        let near = simulate(0, generation + 2);
        for level in [Warning, Critical] {
            warm.pressure_changed(level);
            warm.trim_idle();
            withdraw();
            assert_eq!(pending_rank(), Some(0));
        }
        warm.pressure_changed(Normal);
        services.reset_prefetch();
        let error = service.resolve_preview(near).unwrap_err();
        assert!(error.contains("cancelled before admission"));
        let projection = service.resolve_preview(other).unwrap();
        let resource = projection.result.unwrap().resource.unwrap();
        services.core.media_resources.release(&resource.resource_id);

        let details = services.details(visit(1)).recv_blocking().unwrap().unwrap();
        assert_eq!(details.metadata_projection.path, selected);
        assert!(
            services
                .preview(visit(2))
                .recv_blocking()
                .unwrap()
                .unwrap()
                .reused
        );
        assert!(services.core.shutdown(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "requires cameras/2043.ARW and RAW development"]
    fn switching_after_raw_neighbor_interim_preserves_another_full_subscriber() {
        shared_raw_upgrade(NeighborLookup::Interim, |services, raw| {
            // A Preview-only selection does not change Core's Full epoch.
            services.select_grid(Request::new(2, raw.with_file_name("next.ARW")));
        });
    }

    #[test]
    #[ignore = "requires cameras/2043.ARW and RAW development"]
    fn pressure_after_raw_neighbor_interim_preserves_another_full_subscriber() {
        shared_raw_upgrade(NeighborLookup::Interim, |services, _| {
            services.pressure_handler()(MemoryPressure::Critical);
            assert!(services.selected.current(1));
        });
    }

    #[test]
    #[ignore = "requires cameras/2043.ARW and RAW development"]
    fn warning_after_raw_neighbor_interim_preserves_another_full_subscriber() {
        shared_raw_upgrade(NeighborLookup::Interim, |services, _| {
            services.pressure_handler()(MemoryPressure::Warning);
            assert!(services.selected.current(1));
        });
    }

    #[test]
    #[ignore = "requires cameras/2043.ARW and RAW development"]
    fn warning_while_neighbor_waits_for_shared_raw_preserves_other_readers() {
        shared_raw_upgrade(NeighborLookup::Waiting, |services, _| {
            services.pressure_handler()(MemoryPressure::Warning);
            assert!(services.selected.current(1));
        });
    }

    fn shared_raw_upgrade(
        lookup: NeighborLookup,
        withdraw: impl FnOnce(&Services, &std::path::Path),
    ) {
        use oxy_core::resources::service::{FullPurpose, PreviewInput};
        use std::time::Instant;

        let _registry = isolate_preview_registry();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        let selected = profile.paths().data_dir.join("selected.jpg");
        image::RgbImage::new(80, 60).save(&selected).unwrap();
        services
            .preview(Request::new(1, selected))
            .recv_blocking()
            .unwrap()
            .unwrap();
        let raw = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/2043.ARW")
            .canonicalize()
            .unwrap();
        let service = &services.core.resource_service;
        let load = |path, request_id| {
            let input = service.prepare_preview_for(
                PreviewInput {
                    request_id,
                    path,
                    level: RenderLevel::Full,
                    priority: PreviewPriority::Preload,
                    rank: 1,
                    cross_folder: false,
                },
                FullPurpose::Neighbor,
            )?;
            service.resolve_preview(input)
        };
        assert!(
            service
                .cached_full_neighbor(&raw, "cache-only", false)
                .unwrap()
                .is_none()
        );
        let initial = match lookup {
            NeighborLookup::Interim => services
                .selected
                .load_neighbor(
                    1,
                    1,
                    raw.clone(),
                    "neighbor-1-1-1".into(),
                    &Admission::Full,
                    |path, key| load(path, key).map(Some),
                )
                .unwrap()
                .unwrap(),
            NeighborLookup::Waiting => load(raw.clone(), "first".into()).unwrap(),
        };
        let result = initial.result.unwrap();
        assert_eq!(result.satisfaction, Some(MediaSatisfaction::Interim));
        services
            .core
            .media_resources
            .release(&result.resource.unwrap().resource_id);
        let expected = match lookup {
            NeighborLookup::Interim => 2,
            NeighborLookup::Waiting => {
                // The first reader got Interim. The neighbor now joins its
                // ongoing upgrade from the real, single worker with no replay.
                let near = raw.with_file_name("skip.mp4");
                let generation = services.warm.begin(&[near.clone(), raw.clone()]);
                services
                    .neighbors
                    .try_send(Some(NeighborBatch {
                        id: 1,
                        generation,
                        sharpen: false,
                        candidates: vec![(near, None), (raw.clone(), Some((7952, 5304).into()))],
                    }))
                    .unwrap();
                3
            }
        };
        let consumers = || {
            let snapshot = services
                .core
                .queue_diagnostics
                .collect(Instant::now())
                .unwrap();
            if snapshot.stale_queues.iter().any(|q| q == "loupe") {
                return None;
            }
            let queue = snapshot.queues.iter().find(|q| q.name == "loupe")?;
            Some(
                queue
                    .active
                    .iter()
                    .find(|item| item.path.as_ref() == Some(&raw))
                    .map_or(0, |item| item.consumers),
            )
        };
        let terminal = std::thread::scope(|scope| {
            let other = scope.spawn(|| load(raw.clone(), "other".into()));
            let deadline = Instant::now() + Duration::from_secs(10);
            while consumers() != Some(expected) {
                assert!(
                    !other.is_finished() && Instant::now() < deadline,
                    "missed the shared RAW upgrade"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            let start = Instant::now();
            withdraw(&services, &raw);
            loop {
                let remaining = consumers();
                if remaining == Some(expected - 1) {
                    eprintln!(
                        "RAW upgrade subscribers {expected} -> {} in {:?}",
                        expected - 1,
                        start.elapsed()
                    );
                    break;
                }
                assert!(
                    !other.is_finished() && Instant::now() < deadline,
                    "distant subscription survived until completion, last count {remaining:?}"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            other.join().unwrap().unwrap()
        });
        assert_eq!(terminal.valid_at, initial.valid_at);
        let result = terminal.result.unwrap();
        assert_eq!(result.satisfaction, Some(MediaSatisfaction::Satisfied));
        services
            .core
            .media_resources
            .release(&result.resource.unwrap().resource_id);
        assert!(services.core.shutdown(Duration::from_secs(8)));
        let stats = services.core.media_resources.stats();
        assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
    }

    #[test]
    fn grid_selection_invalidates_pending_fit_and_keeps_cached_visits() {
        let _registry = isolate_preview_registry();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let (tx, _updates) = async_channel::bounded(1);
        let services = Services::start(Arc::new(app), events, tx).unwrap();
        let path = profile.paths().data_dir.join("visited.jpg");
        image::RgbImage::new(80, 60).save(&path).unwrap();
        let visit = |id| {
            services
                .preview(Request::new(id, path.clone()))
                .recv_blocking()
                .unwrap()
                .unwrap()
        };
        assert!(!visit(1).reused);
        let neighbors = services.warm.begin(std::slice::from_ref(&path));
        let (pending, _) =
            services.select(Request::new(2, path.with_file_name("packing.jpg")), true);
        assert!(pending.current());
        services.select_grid(Request::new(3, path.with_file_name("other.jpg")));
        assert!(!pending.current());
        assert!(services.warm.available(neighbors).is_some());
        assert!(visit(4).reused);
        assert!(services.core.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn grid_workers_deliver_multiple_batches_and_release_leases() {
        let _registry = isolate_preview_registry();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let (tx, _updates) = async_channel::bounded(1);
        let services = Services::start(Arc::new(app), events, tx).unwrap();
        for batch in 0..3 {
            let mut replies = Vec::new();
            for i in 0..THUMBNAIL_SLOTS {
                let id = format!("batch-{batch}-{i}");
                let path = profile.paths().data_dir.join(format!("{id}.jpg"));
                image::RgbImage::new(80, 60).save(&path).unwrap();
                replies.push(
                    services
                        .request_thumbnail(path, id, PreviewPriority::Visible)
                        .unwrap(),
                );
            }
            for reply in replies {
                reply.recv_blocking().unwrap().unwrap();
            }
        }
        assert!(services.core.shutdown(Duration::from_secs(3)));
        assert_eq!(services.core.runtime.active_workers(), 0);
        let stats = services.core.media_resources.stats();
        assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
    }

    #[test]
    fn switch_disconnects_old_waiter_and_filters_late_events() {
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let selected = Selection::default();
        let (tx, old) = mpsc::channel();
        selected.replace(&app, Request::new(1, "old.jpg".into()), Some(tx));
        let (tx, current) = mpsc::channel();
        selected.replace(&app, Request::new(2, "current.jpg".into()), Some(tx));
        assert!(matches!(
            old.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
        let (tx, rx) = async_channel::bounded(1);
        let listener = selected.clone();
        app.runtime
            .spawn_named("test-events".into(), move || {
                listener.forward(
                    events,
                    tx,
                    crate::inspector::management::Inbox::new(async_channel::bounded(1).0),
                );
            })
            .unwrap();
        for (path, rev) in [("current.jpg", 2), ("old.jpg", 8), ("current.jpg", 1)] {
            app.runtime
                .publish(CoreEvent::MetadataProjectionUpdated(
                    MetadataProjection {
                        path: path.into(),
                        source_revision: "source".into(),
                        state_revision: rev,
                        valid_at: 7,
                        status: ResourceLoadStatus::Ready,
                        rating: None,
                        color_label: None,
                        pick_label: None,
                        error: None,
                    },
                    None,
                ))
                .unwrap();
        }
        assert!(app.shutdown(Duration::from_secs(3)));
        assert!(current.recv().is_err());
        assert!(!selected.current(2));
        let (id, update) = rx.recv_blocking().unwrap();
        assert_eq!((id, update.state_revision), (2, 2));
        assert!(rx.recv_blocking().is_err());
    }

    #[test]
    fn rapid_navigation_finishes_on_latest_asset_and_releases_workers() {
        let _registry = crate::app::services::isolate_preview_registry();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let (tx, updates) = async_channel::bounded(1);
        let services = Services::start(Arc::new(app), events, tx).unwrap();
        let first = profile.paths().data_dir.join("first.jpg");
        let last = first.with_file_name("last.jpg");
        image::RgbImage::new(320, 200).save(&first).unwrap();
        image::RgbImage::new(80, 60).save(&last).unwrap();
        for id in 1..40 {
            drop(services.preview(Request::new(id, first.clone())));
        }
        let request = Request::new(40, last.clone());
        let photo = services
            .preview(request.clone())
            .recv_blocking()
            .unwrap()
            .unwrap();
        assert_eq!(photo.size, (80, 60));
        let details = services.details(request).recv_blocking().unwrap().unwrap();
        assert_eq!(details.details.asset.path, last);
        assert_eq!(details.metadata_projection.path, last);
        assert!(services.core.shutdown(Duration::from_secs(3)));
        assert_eq!(services.core.runtime.active_workers(), 0);
        let stats = services.core.media_resources.stats();
        assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
        let (id, value) = updates.recv_blocking().unwrap();
        assert_eq!(id, 40);
        assert_eq!(value.path, last);
        assert_eq!(value.status, ResourceLoadStatus::Ready);
    }
}
