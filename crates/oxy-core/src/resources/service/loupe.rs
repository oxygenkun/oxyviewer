//! Native Loupe admission. Capture the selection before blocking source reads,
//! so a late worker cannot select an older Full request over a newer one.
use super::{HeifFullInput, PreparedPreview, PreviewInput, ResourceService};
use crate::jobs::loupe_worker_count;
use crate::resources::types::{HeifFullPresentation, ImageProjection};
use oxy_media::types::{AssetKind, MediaSatisfaction, PreviewPriority, RenderLevel};
use parking_lot::{Condvar, Mutex};
use std::{
    path::PathBuf,
    sync::{Arc, mpsc::Receiver},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct LoupeRequest {
    pub id: usize,
    pub path: PathBuf,
    pub level: RenderLevel,
}

impl LoupeRequest {
    pub fn new(id: usize, path: PathBuf) -> Self {
        let level = match AssetKind::from_path(&path) {
            Some(AssetKind::Jpeg | AssetKind::Png | AssetKind::Webp) => RenderLevel::Full,
            _ => RenderLevel::Preview,
        };
        Self { id, path, level }
    }

    fn key(&self) -> String {
        format!("loupe-{}", self.id)
    }

    pub fn cancel(&self, service: &ResourceService) {
        service.cancel_preview(self.path.clone(), self.level, &self.key());
    }

    fn prepare(&self, service: &ResourceService) -> Result<PreparedPreview, String> {
        service.prepare_preview(PreviewInput {
            request_id: self.key(),
            path: self.path.clone(),
            level: self.level,
            priority: PreviewPriority::Loupe,
            rank: 0,
            cross_folder: false,
        })
    }
}

/// A native client supplies its display preferences and registers both
/// receivers before submitting the selection. No source probing on the UI thread.
#[derive(Clone, Copy)]
pub struct LoupeOptions {
    pub native_tiles: bool,
    pub display_sharpening: bool,
}

impl Default for LoupeOptions {
    fn default() -> Self {
        Self {
            native_tiles: cfg!(target_os = "macos"),
            display_sharpening: true,
        }
    }
}

impl LoupeRequest {
    pub fn parallel_full(&self) -> bool {
        AssetKind::from_path(&self.path) == Some(AssetKind::Heif)
    }

    fn base_level(&self, options: LoupeOptions, macos: bool) -> RenderLevel {
        if macos && self.parallel_full() && (options.native_tiles || options.display_sharpening) {
            RenderLevel::Thumbnail
        } else {
            self.level
        }
    }

    pub fn cancel_full(&self, service: &ResourceService) {
        service.cancel_preview(
            self.path.clone(),
            RenderLevel::Full,
            &format!("full-{}", self.id),
        );
    }
}

type Load = Box<dyn FnOnce() + Send>;

/// Each lane admits one replaceable pending job. A slow preview must never
/// occupy the worker that starts a tile session (or vice versa).
#[derive(Default)]
struct Lane {
    pending: Mutex<Option<Load>>,
    ready: Condvar,
}

impl Lane {
    fn start(service: &ResourceService, name: &str, workers: usize) -> Result<Arc<Self>, String> {
        let queue = Arc::new(Self::default());
        let runtime = &service.runtime;
        let stop = Arc::downgrade(&queue);
        runtime.on_stop(move || {
            if let Some(queue) = stop.upgrade() {
                let abandoned = queue.pending.lock().take();
                queue.ready.notify_all();
                drop(abandoned);
            }
        });
        for _ in 0..workers {
            let worker = Arc::clone(&queue);
            let running = runtime.clone();
            runtime
                .spawn_named(name.into(), move || {
                    loop {
                        let mut pending = worker.pending.lock();
                        while pending.is_none() && !running.is_stopping() {
                            worker.ready.wait(&mut pending);
                        }
                        if running.is_stopping() {
                            break;
                        }
                        let load = pending.take().expect("pending loupe job");
                        drop(pending);
                        load();
                    }
                })
                .map_err(|error| error.to_string())?;
        }
        Ok(queue)
    }

    fn submit(&self, service: &ResourceService, load: Load) {
        let mut pending = self.pending.lock();
        if service.runtime.is_stopping() {
            return;
        }
        let previous = pending.replace(load);
        drop(pending);
        self.ready.notify_one();
        drop(previous);
    }
}

pub struct LoupePreviews {
    service: Arc<ResourceService>,
    previews: Arc<Lane>,
    full: Arc<Lane>,
}

impl LoupePreviews {
    pub fn start(service: Arc<ResourceService>) -> Result<Arc<Self>, String> {
        Ok(Arc::new(Self {
            previews: Lane::start(&service, "oxy-loupe-preview", loupe_worker_count())?,
            full: Lane::start(&service, "oxy-loupe-full", 1)?,
            service,
        }))
    }

    pub fn submit(
        &self,
        request: LoupeRequest,
        load: impl FnOnce(LoupeRequest, Result<PreparedPreview, String>) + Send + 'static,
    ) {
        let prepared = request.prepare(&self.service);
        self.previews
            .submit(&self.service, Box::new(move || load(request, prepared)));
    }

    /// Capture selection in submission order before dispatch to a worker.
    pub fn submit_full(
        &self,
        request: LoupeRequest,
        options: LoupeOptions,
        present: impl FnOnce(Result<HeifFullPresentation, String>) + Send + 'static,
    ) {
        self.start_full(request, options, None, present);
    }

    fn start_full(
        &self,
        request: LoupeRequest,
        options: LoupeOptions,
        upgrade: Option<std::sync::mpsc::Sender<bool>>,
        present: impl FnOnce(Result<HeifFullPresentation, String>) + Send + 'static,
    ) {
        let service = Arc::clone(&self.service);
        let request_id = format!("full-{}", request.id);
        let priority = PreviewPriority::Loupe;
        let load: Load = if request.parallel_full() {
            let prepared = service.prepare_heif_full(HeifFullInput {
                request_id,
                path: request.path,
                generation: request.id as u64,
                priority,
                display_sharpening: options.display_sharpening,
            });
            Box::new(move || {
                present(prepared.and_then(|mut input| {
                    input.upgrade = upgrade;
                    if options.native_tiles {
                        service.resolve_heif_tiles(input)
                    } else {
                        service.resolve_heif_full(input)
                    }
                }));
            })
        } else {
            let prepared = service.prepare_preview(PreviewInput {
                request_id,
                path: request.path,
                level: RenderLevel::Full,
                priority,
                rank: 0,
                cross_folder: false,
            });
            Box::new(move || {
                present(
                    prepared
                        .and_then(|input| service.resolve_preview(input))
                        .map(|projection| HeifFullPresentation::Artifact {
                            projection: Box::new(projection),
                        }),
                );
            })
        };
        self.full.submit(&self.service, load);
    }

    /// Start both lanes in the same admission. On macOS the thumbnail is
    /// sufficient while ImageIO produces native tiles. Upgrade it for a
    /// compatibility backend or a failed full image, without restarting Full.
    pub fn open(
        &self,
        request: LoupeRequest,
        options: LoupeOptions,
        mut base: impl FnMut(LoupeRequest, Result<PreparedPreview, String>) + Send + 'static,
        present: impl FnOnce(Result<HeifFullPresentation, String>) -> bool + Send + 'static,
    ) {
        if !request.parallel_full() {
            self.submit(request, base);
            return;
        }
        let mut initial = request.clone();
        initial.level = request.base_level(options, cfg!(target_os = "macos"));
        if initial.level != RenderLevel::Thumbnail {
            self.submit(initial, base);
            self.submit_full(request, options, move |result| {
                present(result);
            });
            return;
        }
        let (upgrade, decision) = std::sync::mpsc::channel();
        let service = Arc::clone(&self.service);
        let fallback = request.clone();
        self.submit(initial, move |req, input| {
            base(req, input);
            // Only the quick base waits for a possible upgrade. Neither the
            // decoder nor the full consumer waits for preview delivery.
            while !service.runtime.is_stopping() {
                match decision.recv_timeout(Duration::from_millis(50)) {
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Ok(true) => {
                        let prepared = fallback.prepare(&service);
                        base(fallback, prepared);
                    }
                    _ => {}
                }
                break;
            }
        });
        self.start_full(request, options, Some(upgrade.clone()), move |delivery| {
            let usable = present(delivery);
            let _ = upgrade.send(!usable);
        });
    }
}

impl ResourceService {
    /// Thumbnail Interim is terminal. Other levels must be upgraded against
    /// the exact same projection before handing the lease to the renderer.
    pub fn resolve_loupe_base(
        &self,
        request: &LoupeRequest,
        prepared: PreparedPreview,
        events: &Receiver<Box<ImageProjection>>,
    ) -> Result<ImageProjection, String> {
        let projection = self.resolve_preview(prepared)?;
        let result = projection.result.as_ref().ok_or("Missing preview")?;
        if request.level != RenderLevel::Thumbnail
            && result.satisfaction == Some(MediaSatisfaction::Interim)
        {
            if let Some(resource) = &result.resource {
                oxy_media::shared_resource_registry().release(&resource.resource_id);
            }
            return await_upgrade(events, &projection)
                .inspect_err(|_| {
                    request.cancel(self);
                })
                .map(|p| *p);
        }
        Ok(projection)
    }
}

fn await_upgrade(
    events: &Receiver<Box<ImageProjection>>,
    first: &ImageProjection,
) -> Result<Box<ImageProjection>, String> {
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let projection = events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|e| format!("Waiting for stable preview: {e}"))?;
        if projection.path != first.path
            || projection.level != first.level
            || projection.source_revision != first.source_revision
            || projection.valid_at != first.valid_at
            || projection.state_revision <= first.state_revision
        {
            continue;
        }
        if let Some(error) = projection.error {
            return Err(error);
        }
        if projection
            .result
            .as_ref()
            .is_some_and(|result| result.satisfaction == Some(MediaSatisfaction::Satisfied))
        {
            return Ok(projection);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppPaths, OxyApp};
    use std::sync::mpsc;

    #[test]
    fn a_replacement_bypasses_one_blocked_preview_and_only_the_latest_waits() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = OxyApp::open(AppPaths::from_roots(
            dir.path().join("data"),
            dir.path().join("cache"),
        ))
        .unwrap();
        let queue = LoupePreviews::start(Arc::clone(&app.resource_service)).unwrap();
        let timeout = Duration::from_secs(5);
        let request = |id| LoupeRequest::new(id, format!("{id}.ARW").into());
        let (tx, rx) = mpsc::channel();
        let mut gates = Vec::new();
        for id in 1..=2 {
            let (release, hold) = mpsc::channel();
            gates.push(release);
            let tx = tx.clone();
            queue.submit(request(id), move |req, prepared| {
                let input = prepared.unwrap().request;
                assert_eq!(input.priority, PreviewPriority::Loupe);
                assert_eq!(input.level, RenderLevel::Preview);
                tx.send(req.id).unwrap();
                let _ = hold.recv_timeout(timeout);
            });
            assert_eq!(rx.recv_timeout(timeout).unwrap(), id);
        }
        let (stale, discarded) = mpsc::channel();
        queue.submit(request(3), move |_, _| {
            let _ = stale.send(());
        });
        queue.submit(
            LoupeRequest::new(4, "last.jpg".into()),
            move |req, prepared| {
                assert_eq!(prepared.unwrap().request.level, RenderLevel::Full);
                tx.send(req.id).unwrap();
            },
        );
        assert_eq!(
            discarded.recv_timeout(timeout),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        gates.pop().unwrap().send(()).unwrap();
        assert_eq!(rx.recv_timeout(timeout).unwrap(), 4);
        drop(gates);
        assert!(app.shutdown(timeout));
        let (tx, rx) = mpsc::channel();
        queue.submit(request(5), move |_, _| {
            let _ = tx.send(());
        });
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
    #[test]
    fn upgrade_ignores_other_sources_and_old_revisions() {
        use crate::resources::types::ResourceLoadStatus;
        let first = ImageProjection {
            path: "photo.HIF".into(),
            source_revision: "current".into(),
            state_revision: 10,
            valid_at: 7,
            status: ResourceLoadStatus::Ready,
            level: RenderLevel::Preview,
            result: None,
            error: None,
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let send = |revision, valid_at, source: &str, error: &str| {
            tx.send(Box::new(ImageProjection {
                state_revision: revision,
                source_revision: source.into(),
                valid_at,
                status: ResourceLoadStatus::Error,
                error: Some(error.into()),
                ..first.clone()
            }))
            .unwrap();
        };
        send(11, 6, "current", "old request");
        send(12, 7, "other", "old source");
        send(9, 7, "current", "old state");
        send(13, 7, "current", "current error");
        assert_eq!(await_upgrade(&rx, &first).unwrap_err(), "current error");
    }

    #[test]
    fn only_native_mac_heif_uses_a_quick_base() {
        let heif = LoupeRequest::new(1, "camera.HIF".into());
        let options = LoupeOptions {
            native_tiles: true,
            display_sharpening: false,
        };
        assert!(heif.parallel_full());
        assert_eq!(heif.base_level(options, true), RenderLevel::Thumbnail);
        assert_eq!(heif.base_level(options, false), RenderLevel::Preview);
        assert_eq!(
            heif.base_level(
                LoupeOptions {
                    native_tiles: false,
                    ..options
                },
                true
            ),
            RenderLevel::Preview
        );
        let raw = LoupeRequest::new(2, "camera.ARW".into());
        assert!(!raw.parallel_full());
        assert_eq!(raw.base_level(options, true), RenderLevel::Preview);
    }

    #[test]
    fn preview_and_full_can_each_start_before_the_other_returns() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = OxyApp::open(AppPaths::from_roots(
            dir.path().join("data"),
            dir.path().join("cache"),
        ))
        .unwrap();
        let queue = LoupePreviews::start(Arc::clone(&app.resource_service)).unwrap();
        let timeout = Duration::from_secs(5);
        let (tx, rx) = mpsc::channel();
        let full = tx.clone();
        let (release, hold) = mpsc::channel();
        let (release_full, hold_full) = mpsc::channel();
        // Exercise the Preview + Full policy on any host. A missing file
        // makes full resolution deterministic without requiring a codec.
        queue.open(
            LoupeRequest::new(1, dir.path().join("missing.HIF")),
            LoupeOptions {
                native_tiles: false,
                display_sharpening: false,
            },
            move |req, input| {
                assert_eq!(req.level, RenderLevel::Preview);
                assert!(input.is_ok());
                tx.send("preview").unwrap();
                let _ = hold.recv_timeout(timeout);
            },
            move |delivery| {
                assert!(delivery.is_err());
                full.send("full").unwrap();
                let _ = hold_full.recv_timeout(timeout);
                false
            },
        );
        let a = rx.recv_timeout(timeout).unwrap();
        let b = rx.recv_timeout(timeout).unwrap();
        assert_ne!(a, b);
        release.send(()).unwrap();
        release_full.send(()).unwrap();
        assert!(app.shutdown(timeout));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn failed_native_full_upgrades_the_thumbnail_once() {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = OxyApp::open(AppPaths::from_roots(
            dir.path().join("data"),
            dir.path().join("cache"),
        ))
        .unwrap();
        let queue = LoupePreviews::start(Arc::clone(&app.resource_service)).unwrap();
        let (tx, rx) = mpsc::channel();
        queue.open(
            LoupeRequest::new(1, dir.path().join("missing.HIF")),
            LoupeOptions::default(),
            move |req, _| tx.send(req.level).unwrap(),
            |delivery| delivery.is_ok(),
        );
        let timeout = Duration::from_secs(5);
        assert_eq!(rx.recv_timeout(timeout).unwrap(), RenderLevel::Thumbnail);
        assert_eq!(rx.recv_timeout(timeout).unwrap(), RenderLevel::Preview);
        assert_eq!(
            rx.recv_timeout(timeout),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        assert!(app.shutdown(timeout));
    }
}
