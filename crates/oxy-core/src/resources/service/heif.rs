//! HEIF presentation policy and callbacks over the existing owned full queue.
use super::{FullPurpose, PreparedPreview, ResourceService};
use crate::{
    events::CoreEvent,
    resources::{
        preview::PreviewRequest,
        types::{HeifFullPresentation, HeifStatusEvent},
    },
};
use oxy_media::HeifTileAccess;
use oxy_media::types::{
    AssetKind, HeifDecodeSession, HeifDecodeStatus, HeifDiagnostics, PreviewPriority, RenderLevel,
};
use std::path::PathBuf;

pub struct HeifFullInput {
    pub purpose: FullPurpose,
    pub request_id: String,
    pub path: PathBuf,
    pub generation: u64,
    pub display_sharpening: bool,
    pub priority: PreviewPriority,
}

pub struct PreparedHeifFull {
    pub(super) input: HeifFullInput,
    pub(super) selection: u64,
    pub(super) upgrade: Option<std::sync::mpsc::Sender<bool>>,
}

impl ResourceService {
    /// Capture selection before dispatch; source inspection belongs to resolution.
    pub fn prepare_heif_full(&self, input: HeifFullInput) -> Result<PreparedHeifFull, String> {
        if self.runtime.is_stopping() {
            return Err("application is shutting down".into());
        }
        let selection = self
            .queue
            .full_request_selection(&input.path, input.purpose)?;
        Ok(PreparedHeifFull {
            input,
            selection,
            upgrade: None,
        })
    }

    /// Run on a blocking executor. Native decode runs in the owned full queue.
    pub fn resolve_heif_full(
        &self,
        prepared: PreparedHeifFull,
    ) -> Result<HeifFullPresentation, String> {
        self.resolve_heif_presentation(prepared, HeifTileAccess::Shared)
    }

    /// Native clients can consume published tiles directly, including on hosts
    /// that normally encode a full JPEG for their WebView. Keep source policy,
    /// selection, cancellation and the full queue identical.
    pub fn resolve_heif_tiles(
        &self,
        prepared: PreparedHeifFull,
    ) -> Result<HeifFullPresentation, String> {
        self.resolve_heif_presentation(prepared, HeifTileAccess::Take)
    }

    fn resolve_heif_presentation(
        &self,
        prepared: PreparedHeifFull,
        access: HeifTileAccess,
    ) -> Result<HeifFullPresentation, String> {
        let PreparedHeifFull {
            input,
            selection,
            mut upgrade,
        } = prepared;
        let HeifFullInput {
            purpose,
            request_id,
            path,
            generation,
            display_sharpening,
            priority,
        } = input;
        use crate::resources::preview::trace;
        trace::record(|| {
            format!(
                "event=heif_request id={} epoch={selection} generation={generation} purpose={purpose:?} priority={priority:?}",
                trace::id(&request_id)
            )
        });
        self.queue.check_full_selection(selection, &request_id)?;
        let asset = self.files.get_asset(&path).map_err(|e| e.to_string())?;
        if asset.kind != AssetKind::Heif {
            return Err("full-resolution HEIF presentation requires a HEIF asset".into());
        }
        let preview_dir = self.cache.preview_dir();
        let cached =
            self.queue
                .cached_heif_full_projection(&path, &preview_dir, display_sharpening)?;
        let use_artifact =
            if cached.is_some() || display_sharpening || access == HeifTileAccess::Take {
                false
            } else {
                oxy_media::full_uses_artifact(&path, &preview_dir, false)
                    .map_err(|e| e.to_string())?
            };
        self.check_full_reply(selection, &request_id, cached.as_ref())?;
        if let Some(projection) = cached {
            return Ok(HeifFullPresentation::Artifact {
                projection: Box::new(projection),
            });
        }
        if use_artifact {
            let projection = self.resolve_preview(PreparedPreview {
                request: PreviewRequest {
                    selection: Some(selection),
                    request_id,
                    path: asset.path,
                    preview_dir,
                    level: RenderLevel::Full,
                    priority,
                    rank: 0,
                },
                cross_folder: false,
            })?;
            return Ok(HeifFullPresentation::Artifact {
                projection: Box::new(projection),
            });
        }
        let service = self.heif.clone();
        let cache = self.cache.clone();
        let runtime = self.runtime.clone();
        let (sender, receiver) = std::sync::mpsc::channel();
        let trace_id = trace::session_id(&request_id);
        self.queue.enqueue_full_session(
            request_id,
            path.clone(),
            selection,
            move |cancellation| {
                let session = match service.begin_cancellable(
                    &path,
                    &preview_dir,
                    generation,
                    display_sharpening,
                    cancellation,
                ) {
                    Ok(session) => session,
                    Err(error) => {
                        let _ = sender.send(Err(error.to_string()));
                        return;
                    }
                };
                if let Some(id) = &trace_id {
                    trace::record(|| format!(
                        "event=heif_store id={id} session={} generation={generation} access={access:?}",
                        session.id
                    ));
                }
                if sender.send(Ok(session.clone())).is_err() {
                    service.cancel(&session.id);
                    return;
                }
                let mut first_tile = trace_id.as_deref();
                let result = service.decode_with_cache_path(
                    &session,
                    &preview_dir,
                    access,
                    |backend| {
                        use oxy_media::types::HeifBackendKind;
                        if let Some(id) = &trace_id {
                            trace::record(|| format!("event=heif_attempt id={id} backend={backend:?}"));
                        }
                        if !matches!(
                            backend,
                            HeifBackendKind::AppleImageIo | HeifBackendKind::CachedArtifact
                        ) && let Some(sender) = upgrade.take()
                        {
                            let _ = sender.send(true);
                        }
                    },
                    |tile| {
                        if let Some(id) = first_tile.take() {
                            trace::record(|| format!("event=heif_first_tile id={id} x={} y={}", tile.x, tile.y));
                        }
                        let _ = runtime.publish(CoreEvent::HeifTilePublished(Box::new(tile)));
                    },
                    |diagnostics| {
                        if let Some(id) = &trace_id {
                            trace::record(|| format!(
                                "event=heif_complete id={id} backend={:?} wait_ms={} decode_ms={} publish_ms={}",
                                diagnostics.backend, diagnostics.queue_wait_ms, diagnostics.decode_ms,
                                diagnostics.tile_publish_ms
                            ));
                        }
                        let event = status_event(
                            &session,
                            HeifDecodeStatus::Complete,
                            Some(diagnostics.clone()),
                            None,
                        );
                        let _ = runtime.publish(CoreEvent::HeifStatusUpdated(event));
                    },
                );
                let event = match result {
                    // A completed tile stream may skip its delayed write.
                    // Never reopen the source or register a UI lease just to prune.
                    Ok((_, cached)) => {
                        if let Some(path) = cached {
                            cache.schedule_prune(Some(path));
                        }
                        None
                    }
                    Err(oxy_media::MediaError::Cancelled) => Some(status_event(
                        &session,
                        HeifDecodeStatus::Cancelled,
                        None,
                        None,
                    )),
                    Err(error) => Some(status_event(
                        &session,
                        HeifDecodeStatus::Failed,
                        None,
                        Some(error.to_string()),
                    )),
                };
                if let Some(event) = event {
                    let _ = runtime.publish(CoreEvent::HeifStatusUpdated(event));
                }
            },
        )?;
        let session = receiver
            .recv()
            .map_err(|_| "full session cancelled before starting".to_owned())??;
        Ok(HeifFullPresentation::Tiles { session })
    }
}

fn status_event(
    session: &HeifDecodeSession,
    status: HeifDecodeStatus,
    diagnostics: Option<HeifDiagnostics>,
    message: Option<String>,
) -> HeifStatusEvent {
    HeifStatusEvent {
        session_id: session.id.clone(),
        generation: session.generation,
        status,
        diagnostics,
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppPaths, OxyApp};
    use std::time::{Duration, Instant};

    #[test]
    #[ignore = "requires OXY_HIF_FIXTURE and an installed native HEIF decoder"]
    fn cancelled_heif_dwell_releases_the_full_worker_while_cache_is_locked() {
        let path = PathBuf::from(std::env::var_os("OXY_HIF_FIXTURE").expect("set OXY_HIF_FIXTURE"));
        let directory = tempfile::tempdir().unwrap();
        let (app, events) = OxyApp::open(AppPaths {
            data_dir: directory.path().join("data"),
            preview_dir: directory.path().join("previews"),
        })
        .unwrap();
        let cache = oxy_media::DiskMediaCache::new(app.cache.preview_dir(), 8).unwrap();
        let service = &app.resource_service;
        let prepared = service
            .prepare_heif_full(HeifFullInput {
                purpose: FullPurpose::Selected,
                request_id: "full-1".into(),
                path,
                generation: 1,
                display_sharpening: false,
                priority: PreviewPriority::Loupe,
            })
            .unwrap();
        let HeifFullPresentation::Tiles { session } = service.resolve_heif_tiles(prepared).unwrap()
        else {
            panic!("expected tiles in a fresh profile");
        };
        let deadline = Instant::now() + Duration::from_secs(40);
        loop {
            if let CoreEvent::HeifStatusUpdated(event) = events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap()
                && event.session_id == session.id
            {
                assert_eq!(event.status, HeifDecodeStatus::Complete);
                break;
            }
        }

        // All tiles have been sent. A cancelled dwell produces no new
        // artifact, even if the next selection needs this worker immediately.
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(cache.root().join(".cache.lock"))
            .unwrap();
        fs2::FileExt::try_lock_exclusive(&lock).unwrap();
        let wait_for_active = |expected| {
            let deadline = Instant::now() + Duration::from_secs(1);
            // A busy queue may skip the snapshot. Only count an observed state.
            while Instant::now() < deadline {
                if service.queue.debug_snapshot()[0]
                    .as_ref()
                    .is_some_and(|q| q.active.iter().any(|entry| entry.key == "full-1") == expected)
                {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            false
        };
        assert!(wait_for_active(true));
        let start = Instant::now();
        assert!(service.cancel_heif(&session.id));
        let released = wait_for_active(false);
        eprintln!(
            "HEIF worker release while cache locked: {released} after {:?}",
            start.elapsed()
        );
        drop(lock);
        assert!(app.shutdown(Duration::from_secs(5)));
        assert!(released, "cancelled HEIF session waited for cache lookup");
    }

    #[test]
    #[ignore = "requires OXY_HIF_FIXTURE and an installed native HEIF decoder"]
    fn real_heif_use_case_publishes_tiles_and_reuses_cached_artifact() {
        let path = PathBuf::from(std::env::var_os("OXY_HIF_FIXTURE").expect("set OXY_HIF_FIXTURE"));
        let directory = tempfile::tempdir().unwrap();
        let (app, events) = OxyApp::open(AppPaths {
            data_dir: directory.path().join("data"),
            preview_dir: directory.path().join("previews"),
        })
        .unwrap();
        let input = |id: &str| HeifFullInput {
            purpose: FullPurpose::Selected,
            request_id: id.into(),
            path: path.clone(),
            generation: 77,
            display_sharpening: true,
            priority: PreviewPriority::Loupe,
        };
        let prepared = app
            .resource_service
            .prepare_heif_full(input("first"))
            .unwrap();
        let HeifFullPresentation::Tiles { session } =
            app.resource_service.resolve_heif_full(prepared).unwrap()
        else {
            panic!("an empty sharpened cache must start a native session");
        };
        let deadline = Instant::now() + Duration::from_secs(40);
        let mut tiles = 0;
        loop {
            match events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap()
            {
                CoreEvent::HeifTilePublished(tile) => {
                    assert_eq!(tile.session_id, session.id);
                    assert_eq!(tile.generation, 77);
                    assert!(tile.width > 0 && tile.height > 0);
                    tiles += 1;
                }
                CoreEvent::HeifStatusUpdated(status) if status.session_id == session.id => {
                    assert_eq!(
                        status.status,
                        HeifDecodeStatus::Complete,
                        "{:?}",
                        status.message
                    );
                    break;
                }
                _ => {}
            }
        }
        assert!(tiles > 0);
        let projection = loop {
            if let Some(projection) = app
                .resource_service
                .queue
                .cached_heif_full_projection(&path, &app.cache.preview_dir(), true)
                .unwrap()
            {
                break projection;
            }
            assert!(
                Instant::now() < deadline,
                "completed session did not persist its artifact"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        if let Some(resource) = projection.result.and_then(|artifact| artifact.resource) {
            app.media_resources.release(&resource.resource_id);
        }
        let prepared = app
            .resource_service
            .prepare_heif_full(input("cached"))
            .unwrap();
        let HeifFullPresentation::Artifact { projection } =
            app.resource_service.resolve_heif_full(prepared).unwrap()
        else {
            panic!("the completed session must be reused as an artifact");
        };
        let artifact = projection.result.expect("cached full result");
        assert!(artifact.path.is_file());
        if let Some(resource) = artifact.resource {
            app.media_resources.release(&resource.resource_id);
        }
        assert!(app.shutdown(Duration::from_secs(5)));
    }
}
