//! Application preview admission, delivery and explicit cache maintenance.
use super::{
    cache::CacheManager,
    preview::{PreviewIdentity, PreviewQueue, PreviewRequest, PreviewScheduleKey},
    types::{
        CacheSettings, ImageProjection, PreviewOmittedPolicy, PreviewScheduleIntent,
        SchedulePlacement,
    },
};
use crate::{events::CoreEvent, files::FsCatalog, runtime::CoreRuntime};
use oxy_media::types::{
    AssetKind, HeifCapabilities, PreviewPriority, RenderLevel, raw::RawDecoderStatus,
};
use std::{path::PathBuf, sync::Arc};

mod drag;
mod heif;
mod heif_base;
pub use heif_base::{HeifBase, ThumbnailLeaseOwner};
mod loupe;
pub use heif::{HeifFullInput, PreparedHeifFull};
pub use loupe::{LoupeOptions, LoupePreviews, LoupeRequest, LoupeTiffFull};

pub struct ResourceService {
    pub(crate) runtime: CoreRuntime,
    pub(crate) queue: PreviewQueue,
    pub(crate) cache: Arc<CacheManager>,
    pub(crate) files: Arc<FsCatalog>,
    pub(crate) heif: Arc<oxy_media::HeifDecodeService>,
    pub(crate) heif_bases: heif_base::HeifBases,
}

/// Consumer ownership is independent of queue order and artifact identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FullPurpose {
    Selected,
    Neighbor,
}

pub struct PreviewInput {
    pub request_id: String,
    pub path: PathBuf,
    pub level: RenderLevel,
    pub priority: PreviewPriority,
    pub rank: u32,
    pub cross_folder: bool,
}

/// Captures full selection before dispatching blocking admission work.
pub struct PreparedPreview {
    request: PreviewRequest,
    cross_folder: bool,
}

impl ResourceService {
    /// Speculative Loupe reads must never start a full decode or tile session.
    pub fn cached_full_neighbor(
        &self,
        path: &std::path::Path,
        request_id: &str,
        display_sharpening: bool,
    ) -> Result<Option<ImageProjection>, String> {
        if self.runtime.is_stopping() {
            return Err("application is shutting down".into());
        }
        let selection = self
            .queue
            .full_request_selection(path, FullPurpose::Neighbor)?;
        self.queue.check_full_selection(selection, request_id)?;
        let kind = self.files.get_asset(path).map_err(|e| e.to_string())?.kind;
        let dir = self.cache.preview_dir();
        if kind == AssetKind::Heif {
            let cached = self
                .queue
                .cached_heif_full_projection(path, &dir, display_sharpening)?;
            self.check_full_reply(selection, request_id, cached.as_ref())?;
            Ok(cached)
        } else {
            let cached = self.queue.cached_full_projection(path, &dir, kind)?;
            // Ordinary projections may share an active descriptor with a new
            // selection. A stale observer must not shorten its lease.
            self.queue.check_full_selection(selection, request_id)?;
            Ok(cached)
        }
    }

    fn check_full_reply(
        &self,
        selection: u64,
        request_id: &str,
        cached: Option<&ImageProjection>,
    ) -> Result<(), String> {
        self.queue
            .check_full_selection(selection, request_id)
            .inspect_err(|_| {
                if let Some(resource) = cached
                    .and_then(|p| p.result.as_ref())
                    .and_then(|r| r.resource.as_ref())
                {
                    oxy_media::shared_resource_registry().release(&resource.resource_id);
                }
            })
    }

    pub fn prepare_preview(&self, input: PreviewInput) -> Result<PreparedPreview, String> {
        self.prepare_preview_for(input, FullPurpose::Selected)
    }

    pub fn prepare_preview_for(
        &self,
        input: PreviewInput,
        purpose: FullPurpose,
    ) -> Result<PreparedPreview, String> {
        if self.runtime.is_stopping() {
            return Err("application is shutting down".into());
        }
        let selection = (input.level == RenderLevel::Full)
            .then(|| self.queue.full_request_selection(&input.path, purpose))
            .transpose()?;
        Ok(PreparedPreview {
            request: PreviewRequest {
                selection,
                request_id: input.request_id,
                path: input.path,
                preview_dir: self.cache.preview_dir(),
                level: input.level,
                priority: input.priority,
                rank: input.rank,
            },
            cross_folder: input.cross_folder,
        })
    }

    /// Run on a blocking executor; decode remains in the owned render queue.
    pub fn resolve_preview(&self, prepared: PreparedPreview) -> Result<ImageProjection, String> {
        let subscription = if prepared.cross_folder {
            self.queue.request_history(&self.runtime, prepared.request)
        } else {
            self.queue.request(&self.runtime, prepared.request)
        }?;
        self.receive_preview(subscription)
    }

    fn receive_preview(
        &self,
        (replay, receiver): super::preview::PreviewSubscription,
    ) -> Result<ImageProjection, String> {
        if let Some(initial) = replay {
            let _ = self
                .runtime
                .publish(CoreEvent::ImageProjectionUpdated(Box::new(initial)));
        }
        let projection = receiver
            .recv()
            .map_err(|e| format!("preview queue stopped: {e}"))??;
        if projection.result.is_none() {
            return Err("ready image projection has no artifact".into());
        }
        Ok(projection)
    }

    pub fn clear_preview_cache(&self) -> Result<CacheSettings, String> {
        let settings = self.cache.clear()?;
        self.queue.invalidate_all();
        Ok(settings)
    }

    pub fn cancel_preview(&self, path: PathBuf, level: RenderLevel, request_id: &str) -> bool {
        if level == RenderLevel::Full {
            self.heif_bases.cancel(request_id);
        }
        self.queue
            .cancel_request(PreviewIdentity { path, level }, request_id)
    }

    pub fn reconcile_schedule(
        &self,
        scope_id: String,
        epoch: u64,
        intents: Vec<PreviewScheduleIntent>,
        omitted: PreviewOmittedPolicy,
    ) -> Result<bool, String> {
        self.queue
            .reconcile_schedule(scope_id, epoch, intents, omitted)
    }

    pub fn upsert_schedule(
        &self,
        scope_id: String,
        epoch: u64,
        path: PathBuf,
        level: RenderLevel,
        priority: PreviewPriority,
        placement: SchedulePlacement,
    ) -> bool {
        self.queue.upsert_schedule(
            scope_id,
            epoch,
            PreviewScheduleKey { path, level },
            priority,
            placement,
        )
    }

    pub fn release_schedule(
        &self,
        scope_id: &str,
        epoch: u64,
        path: PathBuf,
        level: RenderLevel,
    ) -> bool {
        self.queue
            .release_schedule(scope_id, epoch, &PreviewScheduleKey { path, level })
    }

    pub fn heif_capabilities(&self) -> Vec<HeifCapabilities> {
        self.heif.capabilities()
    }

    pub fn cancel_heif(&self, session_id: &str) -> bool {
        self.heif.cancel(session_id)
    }

    pub fn raw_decoder_status(&self, path: Option<PathBuf>, refresh: bool) -> RawDecoderStatus {
        oxy_media::raw_decoder_status(path.as_deref(), refresh)
    }

    pub fn retry_raw_full(&self, path: PathBuf) -> Result<(), String> {
        if AssetKind::from_path(&path) != Some(AssetKind::Raw) {
            return Err("expected a RAW file".into());
        }
        oxy_media::request_raw_retry(&path).map_err(|error| error.to_string())?;
        self.queue.invalidate_preview(&path, RenderLevel::Full);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppPaths, OxyApp};
    use std::time::Duration;

    #[test]
    fn preview_announces_loading_once_and_replays_a_cached_result() {
        use crate::resources::types::ResourceLoadStatus::{Loading, Ready};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.png");
        image::RgbImage::new(8, 4).save(&path).unwrap();
        let (app, events) = OxyApp::open(AppPaths::from_roots(
            dir.path().join("data"),
            dir.path().join("cache"),
        ))
        .unwrap();
        let service = &app.resource_service;
        let request = |id: &str, cross_folder| {
            let prepared = service
                .prepare_preview(PreviewInput {
                    request_id: id.into(),
                    path: path.clone(),
                    level: RenderLevel::Full,
                    priority: PreviewPriority::Loupe,
                    rank: 0,
                    cross_folder,
                })
                .unwrap();
            service.resolve_preview(prepared).unwrap()
        };
        let statuses = |valid_at| {
            events
                .try_iter()
                .filter_map(|event| match event {
                    CoreEvent::ImageProjectionUpdated(p) if p.valid_at == valid_at => {
                        Some(p.status)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let first = request("first", false);
        let initial = statuses(first.valid_at);
        let cached = request("history", true);
        let replay = statuses(cached.valid_at);
        let resource = cached.result.unwrap().resource.unwrap();
        oxy_media::shared_resource_registry().release(&resource.resource_id);
        assert!(app.shutdown(Duration::from_secs(3)));
        assert_eq!(first.valid_at, cached.valid_at);
        assert_eq!(initial, [Loading, Ready]);
        assert_eq!(replay, [Ready]);
    }

    #[test]
    fn background_full_admission_preserves_selection_and_rejects_late_work() {
        let directory = tempfile::tempdir().unwrap();
        let (app, _) = OxyApp::open(AppPaths {
            data_dir: directory.path().join("data"),
            preview_dir: directory.path().join("previews"),
        })
        .unwrap();
        let selected = directory.path().join("selected.jpg");
        let neighbor = directory.path().join("neighbor.jpg");
        std::fs::write(&selected, b"selected source").unwrap();
        std::fs::write(&neighbor, b"neighbor source").unwrap();
        let input = |path, priority| PreviewInput {
            request_id: "request".into(),
            path,
            level: RenderLevel::Full,
            priority,
            rank: 0,
            cross_folder: false,
        };
        assert!(
            app.resource_service
                .prepare_preview_for(
                    input(neighbor.clone(), PreviewPriority::Preload),
                    FullPurpose::Neighbor
                )
                .is_err()
        );
        let foreground = app
            .resource_service
            .prepare_preview(input(selected.clone(), PreviewPriority::Loupe))
            .unwrap();
        // A cache-only miss must not attempt to decode even a corrupt source.
        assert!(
            app.resource_service
                .cached_full_neighbor(&neighbor, "miss", false)
                .unwrap()
                .is_none()
        );
        let background = app
            .resource_service
            .prepare_preview_for(
                input(neighbor.clone(), PreviewPriority::Preload),
                FullPurpose::Neighbor,
            )
            .unwrap();
        assert_eq!(foreground.request.selection, background.request.selection);
        assert_eq!(foreground.request.priority, PreviewPriority::Loupe);
        assert_eq!(background.request.priority, PreviewPriority::Preload);
        assert_eq!(background.request.level, RenderLevel::Full);
        assert_eq!(background.request.path, neighbor);
        for priority in [
            PreviewPriority::Nearby,
            PreviewPriority::Visible,
            PreviewPriority::Loupe,
        ] {
            let promoted = app
                .resource_service
                .prepare_preview_for(input(neighbor.clone(), priority), FullPurpose::Neighbor)
                .unwrap();
            assert_eq!(foreground.request.selection, promoted.request.selection);
            assert_eq!(promoted.request.priority, priority);
            let heif = app
                .resource_service
                .prepare_heif_full(HeifFullInput {
                    request_id: "promoted-heif".into(),
                    path: neighbor.clone(),
                    generation: 1,
                    display_sharpening: true,
                    priority,
                    purpose: FullPurpose::Neighbor,
                })
                .unwrap();
            assert_eq!(Some(heif.selection), foreground.request.selection);
        }
        let heif_background = app
            .resource_service
            .prepare_heif_full(HeifFullInput {
                request_id: "heif-background".into(),
                purpose: FullPurpose::Neighbor,
                path: neighbor.clone(),
                generation: 1,
                display_sharpening: true,
                priority: PreviewPriority::Preload,
            })
            .unwrap();
        // Preparing a HEIF neighbor must not replace the selected image either.
        let still_selected = app
            .resource_service
            .prepare_preview(input(selected.clone(), PreviewPriority::Loupe))
            .unwrap();
        assert_eq!(
            foreground.request.selection,
            still_selected.request.selection
        );
        let selected_b = app
            .resource_service
            .prepare_preview(input(neighbor, PreviewPriority::Preload))
            .unwrap();
        let return_a = app
            .resource_service
            .prepare_preview(input(selected, PreviewPriority::Loupe))
            .unwrap();
        assert_ne!(return_a.request.selection, foreground.request.selection);
        assert_ne!(return_a.request.selection, selected_b.request.selection);
        for stale in [foreground, selected_b] {
            assert!(
                app.resource_service
                    .resolve_preview(stale)
                    .unwrap_err()
                    .contains("selection")
            );
        }
        assert!(
            app.resource_service
                .resolve_preview(background)
                .unwrap_err()
                .contains("selection")
        );
        assert!(
            app.resource_service
                .resolve_heif_full(heif_background)
                .is_err()
        );
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn abandoned_work_never_opens_missing_sources_even_before_dispatch() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = OxyApp::open(AppPaths::from_roots(
            dir.path().join("data"),
            dir.path().join("cache"),
        ))
        .unwrap();
        let service = &app.resource_service;
        let path = dir.path().join("never-created.HIF");
        let prepare = |id: &str| {
            service
                .prepare_preview(PreviewInput {
                    request_id: id.into(),
                    path: path.clone(),
                    level: RenderLevel::Full,
                    priority: PreviewPriority::Loupe,
                    rank: 0,
                    cross_folder: false,
                })
                .unwrap()
        };
        let heif = |id: &str| {
            service
                .prepare_heif_full(HeifFullInput {
                    request_id: id.into(),
                    path: path.clone(),
                    purpose: FullPurpose::Selected,
                    generation: 1,
                    display_sharpening: true,
                    priority: PreviewPriority::Loupe,
                })
                .unwrap()
        };

        let image = prepare("image");
        let tiles = heif("tiles");
        for id in ["image", "tiles", "cached"] {
            service.cancel_preview(path.clone(), RenderLevel::Full, id);
        }
        assert!(
            service
                .resolve_preview(image)
                .unwrap_err()
                .contains("cancelled")
        );
        assert!(
            service
                .resolve_heif_full(tiles)
                .unwrap_err()
                .contains("cancelled")
        );
        assert!(
            service
                .cached_full_neighbor(&path, "cached", true)
                .unwrap_err()
                .contains("cancelled")
        );

        let image = prepare("late");
        let tiles = heif("late-tiles");
        service.clear_preview_cache().unwrap();
        assert!(
            service
                .resolve_preview(image)
                .unwrap_err()
                .contains("selection")
        );
        assert!(
            service
                .resolve_heif_full(tiles)
                .unwrap_err()
                .contains("selection")
        );
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn prepared_full_preview_keeps_selection_order_before_blocking_dispatch() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("first.jpg");
        let second = directory.path().join("second.jpg");
        std::fs::write(&first, b"first source").unwrap();
        std::fs::write(&second, b"second source").unwrap();
        let (app, _) = OxyApp::open(AppPaths {
            data_dir: directory.path().join("data"),
            preview_dir: directory.path().join("previews"),
        })
        .unwrap();
        let input = |path, id: &str| PreviewInput {
            request_id: id.into(),
            path,
            level: RenderLevel::Full,
            priority: PreviewPriority::Loupe,
            rank: 0,
            cross_folder: false,
        };
        let prepared = app
            .resource_service
            .prepare_preview(input(first, "first"))
            .unwrap();
        let _newer = app
            .resource_service
            .prepare_preview(input(second.clone(), "second"))
            .unwrap();
        assert!(
            app.resource_service
                .resolve_preview(prepared)
                .unwrap_err()
                .contains("selection")
        );
        assert!(app.shutdown(Duration::from_secs(3)));
        assert!(
            app.resource_service
                .prepare_preview(input(second, "after-stop"))
                .is_err()
        );
    }
}
