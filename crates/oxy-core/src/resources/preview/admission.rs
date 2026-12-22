//! Serialize admission per source and level. The queue lock is released for
//! projection I/O, then selection, generation and cancellation are checked again.
use super::{
    PreviewRequest, PreviewScheduleKey, RenderQueue, RequestKey, Waiter, WorkRequest,
    projection::{ProjectionSourceRevision, ProjectionUpdate},
    schedule_position,
};
use crate::{
    events::CoreEvent,
    jobs::{CancellationToken, OmittedIntentPolicy},
    resources::types::{ImageProjection, ResourceLoadStatus},
    runtime::CoreRuntime,
};
use oxy_media::types::{AssetKind, RenderLevel};
use std::sync::{
    Arc,
    atomic::Ordering,
    mpsc::{self, Receiver},
};

impl RenderQueue {
    pub(super) fn request(
        &self,
        app: &CoreRuntime,
        request: PreviewRequest,
    ) -> Result<(ImageProjection, Receiver<Result<ImageProjection, String>>), String> {
        self.request_scoped(app, request, false)
    }

    pub(super) fn request_scoped(
        &self,
        app: &CoreRuntime,
        request: PreviewRequest,
        cross_folder: bool,
    ) -> Result<(ImageProjection, Receiver<Result<ImageProjection, String>>), String> {
        if app.is_stopping() {
            return Err("application is shutting down".into());
        }
        let request_id = request.request_id.clone();
        let selection = request.selection;
        let generation = self.request_generation.load(Ordering::Relaxed);
        let kind = AssetKind::from_path(&request.path)
            .ok_or_else(|| "unsupported image type".to_owned())?;
        let identity = (request.path.clone(), request.level);
        let gate = {
            let mut work = self.work.0.lock().expect("preview queue lock poisoned");
            work.admitting.insert(request_id.clone());
            Arc::clone(work.admission_locks.entry(identity.clone()).or_default())
        };
        // Serialize admission for one image only. Filesystem and SQLite work
        // must never hold the global queue lock used by workers and snapshots.
        let admission = gate.lock().expect("preview admission lock poisoned");
        let result = self.request_inner(app, request, generation, kind, cross_folder);
        drop(admission);
        let mut work = self.work.0.lock().expect("preview queue lock poisoned");
        work.admitting.remove(&request_id);
        if Arc::strong_count(&gate) == 2 {
            work.admission_locks.remove(&identity);
        }
        if result.is_ok() {
            work.check_selection(selection)?;
            if generation != self.request_generation.load(Ordering::Relaxed) {
                return Err("preview request was invalidated before reply".into());
            }
            if work.take_early_cancellation(&request_id) {
                return Err("preview request was cancelled before reply".into());
            }
            if !work.accepts_directory(&identity.0, cross_folder) {
                return Err("preview request left the active directory".into());
            }
        }
        result
    }

    fn request_inner(
        &self,
        app: &CoreRuntime,
        request: PreviewRequest,
        generation: u64,
        kind: AssetKind,
        cross_folder: bool,
    ) -> Result<(ImageProjection, Receiver<Result<ImageProjection, String>>), String> {
        self.work
            .0
            .lock()
            .expect("preview queue lock poisoned")
            .check_selection(request.selection)?;
        // Observe after waiting for this path's gate, so a live projection
        // can use a single current observation, even on a network volume.
        let source_revision = ProjectionSourceRevision::observe(
            &request.path,
            &request.preview_dir,
            kind,
            request.level,
        )?;
        let PreviewRequest {
            selection,
            request_id,
            level,
            priority,
            rank,
            ..
        } = request;
        let state_key = (source_revision.path.clone(), source_revision.level);

        if let Some(cached) = self.cached_projection(&state_key, &source_revision)? {
            let (sender, receiver) = mpsc::channel();
            let _ = sender.send(Ok(cached.clone()));
            return Ok((cached, receiver));
        }

        let (sender, receiver) = mpsc::channel();
        let key = RequestKey {
            source_revision: source_revision.clone(),
            generation,
        };
        let schedule_key = PreviewScheduleKey {
            path: source_revision.path.clone(),
            level: source_revision.level,
        };
        let mut work = self.work.0.lock().expect("preview queue lock poisoned");
        work.check_selection(selection)?;
        if generation != self.request_generation.load(Ordering::Relaxed) {
            return Err("preview request was invalidated before admission".into());
        }
        if work.take_early_cancellation(&request_id) {
            return Err("preview request was cancelled before admission".into());
        }
        if !work.accepts_directory(&source_revision.path, cross_folder) {
            return Err("preview request left the active directory".into());
        }
        let requested_position = schedule_position(priority, rank);
        // Thumbnail observers supply a fallback only. Their initial positions
        // must not pin a stale visible rank over a newer viewport schedule.
        if level != RenderLevel::Thumbnail {
            work.schedule.reconcile(
                request_id.clone(),
                0,
                [(schedule_key.clone(), requested_position)],
                OmittedIntentPolicy::Release,
            );
        }
        let effective_position = work
            .schedule
            .effective_position(&schedule_key)
            .unwrap_or(requested_position);

        // A selected observer must not wait behind the old decode-gate
        // priority of a nearby request. Restart with a fresh cancellation
        // token and carry its subscribers into the new authoritative revision.
        let mut carried_waiters = Vec::new();
        let replace_active = work.active.get(&key).is_some_and(|active| {
            let mut active = active.lock().expect("active preview request lock poisoned");
            if let Some(waiters) = active.take_waiters_for_restart(priority) {
                carried_waiters = waiters;
                true
            } else {
                false
            }
        });
        if replace_active {
            work.active.remove(&key);
        }
        // 相同 RequestKey 已 active
        if let Some(active) = work.active.get(&key) {
            active
                .lock()
                .expect("active preview request lock poisoned")
                .waiters
                .push(Waiter {
                    id: request_id,
                    position: requested_position,
                    sender,
                    interim_delivered: false,
                });
            drop(work);
            let projection = self
                .projections
                .read()
                .expect("image projection lock poisoned")
                .get(&state_key)
                .cloned()
                .ok_or_else(|| "active preview projection was invalidated".to_owned())?;
            return Ok((projection, receiver));
        }

        // 相同 RequestKey 已 pending
        if work.pending.contains_key(&key) {
            let scheduled_position = work.schedule.effective_position(&schedule_key);
            let updated = work.pending.update_priority_if_present(&key, |current| {
                current.waiters.push(Waiter {
                    id: request_id,
                    position: requested_position,
                    sender,
                    interim_delivered: false,
                });
                scheduled_position.unwrap_or_else(|| current.requested_position())
            });
            debug_assert!(updated);
            drop(work);
            let projection = self
                .projections
                .read()
                .expect("image projection lock poisoned")
                .get(&state_key)
                .cloned()
                .ok_or_else(|| "pending preview projection was invalidated".to_owned())?;
            return Ok((projection, receiver));
        }

        drop(work);
        let valid_at = match self.persistent.next_resource_revision() {
            Ok(valid_at) => valid_at,
            Err(error) => {
                let mut work = self.work.0.lock().expect("preview queue lock poisoned");
                let changes = work.schedule.release_scope(&request_id);
                work.apply_schedule_changes(changes);
                return Err(error.to_string());
            }
        };
        let loading = match self.transition(ProjectionUpdate {
            source_revision: source_revision.clone(),
            valid_at,
            status: ResourceLoadStatus::Loading,
            result: None,
            error: None,
        }) {
            Ok(loading) => loading,
            Err(error) => {
                let mut work = self.work.0.lock().expect("preview queue lock poisoned");
                let changes = work.schedule.release_scope(&request_id);
                work.apply_schedule_changes(changes);
                return Err(error);
            }
        };
        let mut work = self.work.0.lock().expect("preview queue lock poisoned");
        let admission_error = work.check_selection(selection).err().or_else(|| {
            if generation != self.request_generation.load(Ordering::Relaxed) {
                Some("preview request was invalidated before admission".to_owned())
            } else if work.take_early_cancellation(&request_id) {
                Some("preview request was cancelled before admission".to_owned())
            } else if !work.accepts_directory(&source_revision.path, cross_folder) {
                Some("preview request left the active directory".to_owned())
            } else {
                None
            }
        });
        if let Some(error) = admission_error {
            let changes = work.schedule.release_scope(&request_id);
            work.apply_schedule_changes(changes);
            drop(work);
            for waiter in carried_waiters {
                let _ = waiter.sender.send(Err(error.clone()));
            }
            self.projections
                .write()
                .expect("image projection lock poisoned")
                .retain(|key, projection| key != &state_key || projection.valid_at != valid_at);
            return Err(error);
        }
        let effective_position = work
            .schedule
            .effective_position(&schedule_key)
            .unwrap_or(effective_position);
        carried_waiters.retain(|waiter| !work.take_early_cancellation(&waiter.id));
        let request = WorkRequest {
            source_revision,
            valid_at,
            waiters: {
                carried_waiters.push(Waiter {
                    id: request_id,
                    position: requested_position,
                    sender,
                    interim_delivered: false,
                });
                carried_waiters
            },
            cancellation: CancellationToken::default(),
            started_tier: effective_position.tier,
        };
        work.pending.push_or_merge(
            key.clone(),
            request,
            effective_position,
            |current, replacement| {
                current.waiters.extend(replacement.waiters);
            },
        );
        work.pending_keys
            .entry(schedule_key)
            .or_default()
            .insert(key);
        drop(work);
        let _ = app.publish(CoreEvent::ImageProjectionUpdated(Box::new(loading.clone())));
        self.work.1.notify_one();
        Ok((loading, receiver))
    }
}
