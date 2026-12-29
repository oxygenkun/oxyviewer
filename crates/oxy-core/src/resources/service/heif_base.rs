//! Transient HEIF base layers shared by native and WebView Loupe selections.
//! A rendered grid image stays with its host. Never publish a smaller base
//! into the persistent Preview projection or wait for it before submitting Full.
use super::{PreparedHeifFull, PreparedPreview, PreviewInput, ResourceService, loupe::Lane};
use crate::jobs::CancellationToken;
use oxy_media::{
    ImageDimensions, ResourceReadLease, SourceRevision,
    types::{AssetKind, PreviewPriority, PreviewResult, RenderLevel},
};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// The native base always acquires its own read lease. A WebView also
/// receives the thumbnail projection independently of the base channel.
#[derive(Clone, Copy)]
pub enum ThumbnailLeaseOwner {
    NativeBase,
    WebView,
}

impl ThumbnailLeaseOwner {
    fn read(
        self,
        registry: &oxy_media::ResourceRegistry,
        key: &str,
    ) -> Option<oxy_media::ResourceReadLease> {
        let lease = registry.resolve(key);
        // Releasing a UI lease also ends its publication grace. The next
        // base can be registered before the WebView starts its protocol read.
        if matches!(self, Self::NativeBase) {
            registry.release(key);
        }
        lease
    }
}

pub struct HeifBase {
    pub pixels: image::RgbaImage,
    pub display_size: ImageDimensions,
    pub source_bytes: u64,
    pub elapsed: Duration,
}

impl HeifBase {
    /// Use the upright logical extent even when the decoded content has
    /// rounded edges or the thumbnail carries padding.
    pub fn preview_display_size(
        result: &oxy_media::types::PreviewResult,
    ) -> Option<ImageDimensions> {
        let size = if let Some(geometry) = result.geometry {
            (geometry.display_size.width, geometry.display_size.height).into()
        } else {
            result.image_facts.as_ref()?.detail.reference_dimensions.0
        };
        (size.width > 0 && size.height > 0).then_some(size)
    }

    /// Register only transient RGBA bytes. A slow WebView cannot block the
    /// decoder or retain a resource indefinitely if it disappears.
    pub fn publish_webview(
        self,
        registry: &oxy_media::ResourceRegistry,
        send: impl FnOnce(crate::contracts::HeifBaseReady) -> bool,
    ) {
        let (width, height) = self.pixels.dimensions();
        let Ok(handle) = registry.register_encoded(
            self.pixels.into_raw().into(),
            "application/octet-stream",
            (width, height).into(),
            oxy_media::ImageOrigin::EmbeddedPreview,
        ) else {
            return;
        };
        let descriptor = &handle.descriptor;
        if !send(crate::contracts::HeifBaseReady {
            width,
            height,
            display_size: self.display_size,
            resource: crate::contracts::MediaResourceDescriptor {
                resource_id: descriptor.resource_id.clone(),
                url: descriptor.url.clone(),
                media_type: descriptor.media_type.clone(),
            },
        }) {
            registry.release(&descriptor.resource_id);
        }
    }
}

pub(super) type Receive = Arc<dyn Fn(HeifBase) + Send + Sync>;

// The grid and quick base can receive one descriptor via a joined job
// or a cache hit. Either can finish reading before the other wakes up.
#[derive(Default)]
struct NativeThumbnails(Mutex<Vec<WaitingThumbnail>>);

struct WaitingThumbnail {
    path: Arc<Path>,
    pins: HashMap<String, Arc<ResourceReadLease>>,
}

struct ThumbnailWait<'a> {
    waiting: &'a NativeThumbnails,
    path: Arc<Path>,
}

impl NativeThumbnails {
    fn start(&self, path: &Path) -> ThumbnailWait<'_> {
        let path = Arc::from(path);
        self.0.lock().push(WaitingThumbnail {
            path: Arc::clone(&path),
            pins: HashMap::new(),
        });
        ThumbnailWait {
            waiting: self,
            path,
        }
    }
}

impl ThumbnailWait<'_> {
    // Keep the address alive only for existing waiters. They still resolve
    // their own result, even if the same path now names a different file.
    fn acquired(self, key: &str, lease: ResourceReadLease) -> Arc<ResourceReadLease> {
        let lease = Arc::new(lease);
        for other in self.waiting.0.lock().iter_mut() {
            if other.path == self.path && !Arc::ptr_eq(&other.path, &self.path) {
                other
                    .pins
                    .entry(key.to_owned())
                    .or_insert_with(|| Arc::clone(&lease));
            }
        }
        lease
    }
}

impl Drop for ThumbnailWait<'_> {
    fn drop(&mut self) {
        // Each registration has a distinct Arc, including repeated paths.
        // Drop any borrowed pins outside the lock, also on cancellation.
        let mut waiting = self.waiting.0.lock();
        let index = waiting
            .iter()
            .position(|w| Arc::ptr_eq(&w.path, &self.path))
            .unwrap();
        let retired = waiting.swap_remove(index);
        drop(waiting);
        drop(retired);
    }
}

#[derive(Default)]
pub(crate) struct HeifBases {
    warmed: AtomicBool,
    active: Mutex<Option<(String, CancellationToken)>>,
    medium: OnceLock<Result<Arc<Lane>, String>>,
    quick: OnceLock<Result<Arc<Lane>, String>>,
    native_thumbnails: NativeThumbnails,
}

impl HeifBases {
    pub(super) fn cancel(&self, id: &str) {
        let mut active = self.active.lock();
        if active.as_ref().is_some_and(|(key, _)| key == id)
            && let Some((_, token)) = active.take()
        {
            token.cancel();
        }
    }
}

pub(super) struct Selection {
    service: Arc<ResourceService>,
    request_id: String,
    path: PathBuf,
    epoch: u64,
    generation: u64,
    token: CancellationToken,
    receive: Receive,
    upgraded: AtomicBool,
}

impl ResourceService {
    /// Run on a native thumbnail worker. Only HEIF can also have a quick
    /// base waiting for this thumbnail. Other formats keep a single read.
    pub fn resolve_native_thumbnail(
        &self,
        input: PreparedPreview,
        cancelled: impl Fn() -> bool,
    ) -> Result<(PreviewResult, Vec<u8>), String> {
        if input.request.level != RenderLevel::Thumbnail {
            return Err("Expected a thumbnail request".into());
        }
        let waiting = (AssetKind::from_path(&input.request.path) == Some(AssetKind::Heif))
            .then(|| self.heif_bases.native_thumbnails.start(&input.request.path));
        let mut result = self.resolve_preview(input)?.result.ok_or("No thumbnail")?;
        let key = result
            .resource
            .take()
            .ok_or("Missing thumbnail resource")?
            .resource_id;
        let registry = oxy_media::shared_resource_registry();
        let lease = ThumbnailLeaseOwner::NativeBase
            .read(&registry, &key)
            .ok_or("Expired thumbnail")?;
        let bytes = match waiting {
            Some(wait) => registry.materialize_cancellable(&wait.acquired(&key, lease), cancelled),
            None => registry.materialize_cancellable(&lease, cancelled),
        }
        .map_err(|e| e.to_string())?;
        Ok((result, bytes))
    }

    /// Register after capturing the Full selection and before dispatching it.
    pub(super) fn register_heif_base(
        self: &Arc<Self>,
        prepared: &PreparedHeifFull,
        receive: Receive,
    ) -> Option<Arc<Selection>> {
        if prepared.input.purpose != super::FullPurpose::Selected
            || prepared.input.priority != PreviewPriority::Loupe
            || AssetKind::from_path(&prepared.input.path) != Some(AssetKind::Heif)
            || self.runtime.is_stopping()
        {
            return None;
        }
        let bases = &self.heif_bases;
        let request_id = prepared.input.request_id.clone();
        let token = CancellationToken::default();
        let generation = self.queue.loupe_generation();
        {
            // Concurrent commands may register their callbacks out of order.
            let mut active = bases.active.lock();
            if !self
                .queue
                .full_selection_current(prepared.selection, generation)
            {
                return None;
            }
            if let Some((_, old)) = active.replace((request_id.clone(), token.clone())) {
                old.cancel();
            }
        }
        Some(Arc::new(Selection {
            service: Arc::clone(self),
            request_id,
            path: prepared.input.path.clone(),
            epoch: prepared.selection,
            generation,
            token,
            receive,
            upgraded: AtomicBool::new(false),
        }))
    }

    pub fn start_heif_bases(
        self: &Arc<Self>,
        prepared: &PreparedHeifFull,
        has_thumbnail: bool,
        owner: ThumbnailLeaseOwner,
        receive: Receive,
    ) {
        if !cfg!(target_os = "macos") {
            return;
        }
        let Some(selection) = self.register_heif_base(prepared, receive) else {
            return;
        };
        let bases = &self.heif_bases;
        let token = selection.token.clone();
        let quick = needs_thumbnail(has_thumbnail, bases.warmed.load(Ordering::Acquire));
        if quick {
            selection.thumbnail(owner);
        }
        if let Ok(lane) = bases
            .medium
            .get_or_init(|| Lane::start(self, "oxy-heif-embedded", 1))
        {
            lane.submit_if(
                self,
                || !token.is_cancelled(),
                Box::new(move || {
                    if !selection.medium() && !has_thumbnail && !quick && !selection.cancelled() {
                        selection.thumbnail(owner);
                    }
                }),
            );
        } else if !quick && !has_thumbnail {
            selection.thumbnail(owner);
        }
    }
}

fn needs_thumbnail(available: bool, warmed: bool) -> bool {
    !available && !warmed
}

impl Selection {
    pub(super) fn cancelled(&self) -> bool {
        self.token.is_cancelled()
            || self.service.runtime.is_stopping()
            || !self
                .service
                .queue
                .full_selection_current(self.epoch, self.generation)
    }

    fn publish(
        &self,
        source: SourceRevision,
        pixels: image::RgbaImage,
        display_size: ImageDimensions,
        started: Instant,
        medium: bool,
    ) -> bool {
        if self.cancelled()
            || SourceRevision::observe(&self.path).as_ref().ok() != Some(&source)
            || self.cancelled()
        {
            return false;
        }
        if medium {
            self.service
                .heif_bases
                .warmed
                .store(true, Ordering::Release);
            self.upgraded.store(true, Ordering::Release);
        } else if self.upgraded.load(Ordering::Acquire) {
            return false;
        }
        (self.receive)(HeifBase {
            pixels,
            display_size,
            source_bytes: source.size_bytes,
            elapsed: started.elapsed(),
        });
        true
    }

    pub(super) fn medium(&self) -> bool {
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        if !self.cancelled() {
            let started = Instant::now();
            if let Ok(source) = SourceRevision::observe(&self.path)
                && let Ok(Some((pixels, size))) =
                    oxy_media::embedded_heif_base(&self.path, || self.cancelled())
            {
                return self.publish(source, pixels, size, started, true);
            }
        }
        false
    }

    fn thumbnail(self: &Arc<Self>, owner: ThumbnailLeaseOwner) {
        let service = &self.service;
        if let Ok(lane) = service
            .heif_bases
            .quick
            .get_or_init(|| Lane::start(service, "oxy-heif-thumbnail", 1))
        {
            let selected = Arc::clone(self);
            lane.submit_if(
                service,
                || !self.token.is_cancelled(),
                Box::new(move || {
                    selected.load_thumbnail(owner);
                }),
            );
        }
    }

    fn load_thumbnail(&self, owner: ThumbnailLeaseOwner) -> Option<()> {
        let started = Instant::now();
        if self.cancelled() || self.upgraded.load(Ordering::Acquire) {
            return None;
        }
        let source = SourceRevision::observe(&self.path).ok()?;
        let input = self
            .service
            .prepare_preview(PreviewInput {
                request_id: format!("base-{}", self.request_id),
                path: self.path.clone(),
                level: RenderLevel::Thumbnail,
                priority: PreviewPriority::Loupe,
                rank: 0,
                cross_folder: false,
            })
            .ok()?;
        let stale = || self.cancelled() || self.upgraded.load(Ordering::Acquire);
        let (result, bytes) = match owner {
            ThumbnailLeaseOwner::NativeBase => {
                self.service.resolve_native_thumbnail(input, stale).ok()?
            }
            ThumbnailLeaseOwner::WebView => {
                let result = self.service.resolve_preview(input).ok()?.result?;
                let registry = oxy_media::shared_resource_registry();
                let lease = owner.read(&registry, &result.resource.as_ref()?.resource_id)?;
                if stale() {
                    return None;
                }
                (result, registry.materialize(&lease).ok()?)
            }
        };
        let size = HeifBase::preview_display_size(&result);
        let pixels = oxy_media::preview_pixels_cancellable(&bytes, result.geometry, stale).ok()?;
        self.publish(source, pixels, size?, started, false);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_registration_cannot_cancel_the_new_selection() {
        use crate::{
            AppPaths, OxyApp,
            resources::service::{FullPurpose, HeifFullInput},
        };
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = OxyApp::open(AppPaths::from_roots(
            dir.path().join("data"),
            dir.path().join("cache"),
        ))
        .unwrap();
        let service = &app.resource_service;
        let prepare = |id: &str, purpose| {
            service
                .prepare_heif_full(HeifFullInput {
                    purpose,
                    request_id: id.into(),
                    path: dir.path().join(format!("{id}.HIF")),
                    generation: 1,
                    display_sharpening: false,
                    priority: PreviewPriority::Loupe,
                })
                .unwrap()
        };
        let old = prepare("old", FullPurpose::Selected);
        let current = prepare("current", FullPurpose::Selected);
        let selection = service
            .register_heif_base(&current, Arc::new(|_| {}))
            .unwrap();
        assert!(service.register_heif_base(&old, Arc::new(|_| {})).is_none());
        let promoted = prepare("neighbor", FullPurpose::Neighbor);
        assert_eq!(promoted.selection, current.selection);
        assert!(
            service
                .register_heif_base(&promoted, Arc::new(|_| {}))
                .is_none()
        );
        service.heif_bases.cancel("old");
        assert!(!selection.cancelled());
        service.heif_bases.cancel("current");
        assert!(selection.cancelled());
        assert!(app.shutdown(Duration::from_secs(5)));
    }

    #[test]
    fn only_a_cold_direct_open_needs_an_extra_thumbnail() {
        assert!(needs_thumbnail(false, false));
        assert!(!needs_thumbnail(false, true));
        assert!(!needs_thumbnail(true, false));
        assert!(!needs_thumbnail(true, true));
    }

    #[test]
    fn reading_a_shared_thumbnail_preserves_webview_handoff_and_renewal() {
        use oxy_media::{ImageOrigin, ResourceRegistry, ResourceRegistryLimits};
        for renewed in [false, true] {
            let registry = ResourceRegistry::new(ResourceRegistryLimits::new(2, 1024));
            let publish = || {
                registry
                    .register_encoded(
                        vec![1, 2, 3, 4].into(),
                        "image/jpeg",
                        (1, 1).into(),
                        ImageOrigin::EmbeddedPreview,
                    )
                    .unwrap()
                    .descriptor
                    .resource_id
            };
            let shared = publish();
            if renewed {
                assert!(registry.renew(&shared));
            }
            let lease = ThumbnailLeaseOwner::WebView
                .read(&registry, &shared)
                .unwrap();
            assert_eq!(registry.materialize(&lease).unwrap(), [1, 2, 3, 4]);
            drop(lease);
            // Publishing the transient base evicts expired descriptors.
            let native = publish();
            assert!(registry.renew(&shared), "lost thumbnail, renewed={renewed}");
            drop(
                ThumbnailLeaseOwner::NativeBase
                    .read(&registry, &native)
                    .unwrap(),
            );
            assert_eq!(registry.stats().ui_leased, 1);
            registry.release(&shared);
            let stats = registry.stats();
            assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
        }
    }

    #[test]
    fn native_thumbnail_pins_end_on_acquisition_or_cancellation() {
        use oxy_media::{ImageOrigin, ResourceRegistry, ResourceRegistryLimits};
        let registry = ResourceRegistry::new(ResourceRegistryLimits::new(3, 1024));
        let native = NativeThumbnails::default();
        let path = Path::new("shared.HIF");
        let publish = |color| {
            registry
                .register_encoded(
                    vec![color; 4].into(),
                    "image/jpeg",
                    (1, 1).into(),
                    ImageOrigin::EmbeddedPreview,
                )
                .unwrap()
                .descriptor
                .resource_id
        };
        let read = |wait: ThumbnailWait<'_>, key: &str| {
            let lease = ThumbnailLeaseOwner::NativeBase
                .read(&registry, key)
                .unwrap();
            wait.acquired(key, lease)
        };
        let counts = || {
            let stats = registry.stats();
            (native.0.lock().len(), stats.ui_leased, stats.read_leased)
        };

        // An unrelated waiter must not extend an exclusive read.
        let unrelated = native.start(Path::new("other.HIF"));
        drop(read(native.start(path), &publish(1)));
        assert_eq!(counts(), (1, 0, 0));
        drop(unrelated);
        assert_eq!(counts(), (0, 0, 0));

        let cancelled = native.start(path);
        drop(read(native.start(path), &publish(2)));
        assert_eq!(counts(), (1, 0, 1));
        drop(cancelled);
        assert_eq!(counts(), (0, 0, 0));

        let waiting = native.start(path);
        let shared = publish(5);
        drop(read(native.start(path), &shared));
        let other = publish(6);
        registry.release(&other);
        let late = read(waiting, &shared);
        assert_eq!(counts(), (0, 0, 1));
        assert_eq!(registry.materialize(&late).unwrap(), [5; 4]);
        drop(late);
        assert_eq!(counts(), (0, 0, 0));

        // A late reader can receive a replacement at the same path.
        let waiting = native.start(path);
        drop(read(native.start(path), &publish(3)));
        let replacement = read(waiting, &publish(4));
        assert_eq!(counts(), (0, 0, 1));
        assert_eq!(registry.materialize(&replacement).unwrap(), [4; 4]);
        drop(replacement);
        assert_eq!(counts(), (0, 0, 0));
    }

    #[test]
    #[ignore = "requires the local DSC00449.HIF camera fixture"]
    fn grid_can_read_the_shared_thumbnail_after_the_native_base_leaves() {
        use crate::{
            AppPaths, OxyApp,
            events::CoreEvent,
            resources::service::{FullPurpose, HeifFullInput},
        };
        let dir = tempfile::tempdir().unwrap();
        let (app, events) = OxyApp::open(AppPaths::from_roots(
            dir.path().join("data"),
            dir.path().join("cache"),
        ))
        .unwrap();
        let service = &app.resource_service;
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/DSC00449.HIF")
            .canonicalize()
            .unwrap();
        let prepared = service
            .prepare_heif_full(HeifFullInput {
                purpose: FullPurpose::Selected,
                request_id: "full-1".into(),
                path: path.clone(),
                generation: 1,
                display_sharpening: false,
                priority: PreviewPriority::Loupe,
            })
            .unwrap();
        let selection = service
            .register_heif_base(&prepared, Arc::new(|_| {}))
            .unwrap();
        // Suspend the grid between receiving Ready and acquiring its read.
        let input = service
            .prepare_preview(PreviewInput {
                request_id: "grid-0-1".into(),
                path: path.clone(),
                level: RenderLevel::Thumbnail,
                priority: PreviewPriority::Visible,
                rank: 0,
                cross_folder: false,
            })
            .unwrap();
        let waiting = service.heif_bases.native_thumbnails.start(&path);
        let grid = service.resolve_preview(input).unwrap().result.unwrap();
        let shared = grid.resource.unwrap().resource_id;
        events.try_iter().for_each(drop);
        selection
            .load_thumbnail(ThumbnailLeaseOwner::NativeBase)
            .unwrap();
        assert!(events.try_iter().any(|event| matches!(
            event,
            CoreEvent::ImageProjectionUpdated(p)
                if p.path == path && p.level == RenderLevel::Thumbnail
                    && p.result.as_ref().and_then(|r| r.resource.as_ref())
                        .is_some_and(|r| r.resource_id == shared)
        )));
        service.cancel_preview(path, RenderLevel::Full, "full-1");
        assert!(selection.cancelled());

        // Moving to another photo can publish a different thumbnail first.
        let registry = &app.media_resources;
        let other = registry
            .register_encoded(
                vec![1, 2, 3, 4].into(),
                "image/jpeg",
                (1, 1).into(),
                oxy_media::ImageOrigin::EmbeddedPreview,
            )
            .unwrap();
        registry.release(&other.descriptor.resource_id);
        drop(other);
        let lease = ThumbnailLeaseOwner::NativeBase
            .read(registry, &shared)
            .map(|read| waiting.acquired(&shared, read));
        let bytes = lease.and_then(|read| registry.materialize(&read).ok());
        assert!(service.heif_bases.native_thumbnails.0.lock().is_empty());
        assert!(app.shutdown(Duration::from_secs(5)));
        assert!(
            bytes.is_some_and(|data| !data.is_empty()),
            "expired grid thumbnail"
        );
    }

    #[test]
    #[ignore = "requires the local DSC00449.HIF camera fixture"]
    fn cold_heif_base_and_webview_can_read_the_same_thumbnail() {
        use crate::{
            AppPaths, OxyApp,
            events::CoreEvent,
            resources::service::{FullPurpose, HeifFullInput},
        };
        let dir = tempfile::tempdir().unwrap();
        let (app, events) = OxyApp::open(AppPaths::from_roots(
            dir.path().join("data"),
            dir.path().join("cache"),
        ))
        .unwrap();
        let service = &app.resource_service;
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/DSC00449.HIF")
            .canonicalize()
            .unwrap();
        let prepared = service
            .prepare_heif_full(HeifFullInput {
                purpose: FullPurpose::Selected,
                request_id: "cold".into(),
                path: path.clone(),
                generation: 1,
                display_sharpening: false,
                priority: PreviewPriority::Loupe,
            })
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let registry = app.media_resources.clone();
        let selection = service
            .register_heif_base(
                &prepared,
                Arc::new(move |frame| {
                    frame.publish_webview(&registry, |ready| tx.send(ready).is_ok());
                }),
            )
            .unwrap();
        selection
            .load_thumbnail(ThumbnailLeaseOwner::WebView)
            .unwrap();
        let frame = rx.try_recv().unwrap();
        let thumbnail = events
            .try_iter()
            .find_map(|event| match event {
                CoreEvent::ImageProjectionUpdated(p)
                    if p.path == path && p.level == RenderLevel::Thumbnail =>
                {
                    Some(p.result?.resource?.resource_id)
                }
                _ => None,
            })
            .unwrap();
        // The channel can be handled before the projection event. Renewing
        // the base performs an expiry sweep after the native reader left.
        let registry = &app.media_resources;
        assert!(registry.renew(&frame.resource.resource_id));
        assert!(registry.renew(&thumbnail));
        let lease = registry.resolve(&thumbnail).unwrap();
        assert!(!registry.materialize_protocol(&lease).unwrap().is_empty());
        drop(lease);
        registry.release(&thumbnail);
        registry.release(&frame.resource.resource_id);
        assert!(app.shutdown(Duration::from_secs(5)));
    }

    #[test]
    fn webview_receives_rgba_through_a_lease_and_failed_send_releases_it() {
        use oxy_media::{ResourceRegistry, ResourceRegistryLimits};
        let registry = ResourceRegistry::new(ResourceRegistryLimits::new(2, 1024));
        let frame = HeifBase {
            pixels: image::RgbaImage::from_pixel(2, 1, image::Rgba([10, 20, 30, 255])),
            display_size: (6000, 4000).into(),
            source_bytes: 100,
            elapsed: Duration::ZERO,
        };
        let mut delivered = false;
        frame.publish_webview(&registry, |ready| {
            assert_eq!(ready.display_size.width, 6000);
            assert_eq!((ready.width, ready.height), (2, 1));
            let lease = registry.resolve(&ready.resource.resource_id).unwrap();
            assert_eq!(
                registry.materialize_protocol(&lease).unwrap(),
                [10, 20, 30, 255].repeat(2)
            );
            delivered = true;
            false
        });
        assert!(delivered);
        let stats = registry.stats();
        assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
    }
}
