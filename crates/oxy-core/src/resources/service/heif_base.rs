//! Transient HEIF base layers shared by native and WebView Loupe selections.
//! A rendered grid image stays with its host. Never publish a smaller base
//! into the persistent Preview projection or wait for it before submitting Full.
use super::{PreparedHeifFull, PreviewInput, ResourceService, loupe::Lane};
use crate::jobs::CancellationToken;
use oxy_media::{
    ImageDimensions, SourceRevision,
    types::{AssetKind, PreviewPriority, RenderLevel},
};
use parking_lot::Mutex;
use std::{
    path::PathBuf,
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

#[derive(Default)]
pub(crate) struct HeifBases {
    warmed: AtomicBool,
    active: Mutex<Option<(String, CancellationToken)>>,
    medium: OnceLock<Result<Arc<Lane>, String>>,
    quick: OnceLock<Result<Arc<Lane>, String>>,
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
        let result = self.service.resolve_preview(input).ok()?.result?;
        let size = HeifBase::preview_display_size(&result);
        let key = result.resource?.resource_id;
        let registry = oxy_media::shared_resource_registry();
        let lease = owner.read(&registry, &key)?;
        let stale = || self.cancelled() || self.upgraded.load(Ordering::Acquire);
        if stale() {
            return None;
        }
        let bytes = registry.materialize(&lease).ok()?;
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
