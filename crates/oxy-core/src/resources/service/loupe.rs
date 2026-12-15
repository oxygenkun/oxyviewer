//! Native Loupe admission. Capture the selection before blocking source reads,
//! so a late worker cannot select an older Full request over a newer one.
use super::{PreparedPreview, PreviewInput, ResourceService};
use crate::jobs::loupe_worker_count;
use oxy_media::types::{AssetKind, PreviewPriority, RenderLevel};
use parking_lot::{Condvar, Mutex};
use std::{path::PathBuf, sync::Arc};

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

type Load = Box<dyn FnOnce() + Send>;

/// A replacement can start while one obsolete native call unwinds. When both
/// workers are busy, drop the superseded callback and its reply sender.
pub struct LoupePreviews {
    service: Arc<ResourceService>,
    pending: Mutex<Option<Load>>,
    ready: Condvar,
}

impl LoupePreviews {
    pub fn start(service: Arc<ResourceService>) -> Result<Arc<Self>, String> {
        let queue = Arc::new(Self {
            service,
            pending: Mutex::new(None),
            ready: Condvar::new(),
        });
        let runtime = &queue.service.runtime;
        let stop = Arc::downgrade(&queue);
        runtime.on_stop(move || {
            if let Some(queue) = stop.upgrade() {
                let abandoned = queue.pending.lock().take();
                queue.ready.notify_all();
                drop(abandoned);
            }
        });
        for _ in 0..loupe_worker_count() {
            let worker = Arc::clone(&queue);
            let running = runtime.clone();
            runtime
                .spawn_named("oxy-loupe-preview".into(), move || {
                    loop {
                        let mut pending = worker.pending.lock();
                        while pending.is_none() && !running.is_stopping() {
                            worker.ready.wait(&mut pending);
                        }
                        if running.is_stopping() {
                            break;
                        }
                        let load = pending.take().expect("pending preview");
                        drop(pending);
                        load();
                    }
                })
                .map_err(|error| error.to_string())?;
        }
        Ok(queue)
    }

    /// Submit in selection order. Only resolution and presentation run on the workers.
    pub fn submit(
        &self,
        request: LoupeRequest,
        load: impl FnOnce(LoupeRequest, Result<PreparedPreview, String>) + Send + 'static,
    ) {
        let prepared = request.prepare(&self.service);
        let mut pending = self.pending.lock();
        if self.service.runtime.is_stopping() {
            return;
        }
        let previous = pending.replace(Box::new(move || load(request, prepared)));
        drop(pending);
        self.ready.notify_one();
        drop(previous);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppPaths, OxyApp};
    use std::{sync::mpsc, time::Duration};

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
}
