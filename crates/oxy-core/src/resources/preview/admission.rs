//! Serialize admission per source and level. The queue lock is released for
//! projection I/O, then selection, generation and cancellation are checked again.
use super::{
    PreviewRequest, PreviewScheduleKey, PreviewSubscription, RenderQueue, RequestKey, SessionWork,
    TiffAction, TiffRequest, Waiter, WorkRequest, WorkState,
    projection::{ProjectionSourceRevision, ProjectionUpdate},
    schedule_position, trace,
};
use crate::{
    events::CoreEvent, jobs::OmittedIntentPolicy, resources::types::ResourceLoadStatus,
    runtime::CoreRuntime,
};
use oxy_media::types::{AssetKind, RenderLevel};
use std::sync::{Arc, atomic::Ordering, mpsc};

/// Keep the same consumer proofs across the path gate and both I/O steps.
struct Admission<'a> {
    id: &'a str,
    selection: Option<u64>,
    generation: u64,
    cross_folder: bool,
}

impl Admission<'_> {
    fn check(
        &self,
        queue: &RenderQueue,
        work: &mut super::WorkState,
        path: &std::path::Path,
        before: &str,
    ) -> Result<(), String> {
        work.check_selection(self.selection)?;
        if self.generation != queue.request_generation.load(Ordering::Relaxed) {
            return Err(format!("preview request was invalidated before {before}"));
        }
        if work.take_early_cancellation(self.id) {
            return Err(format!("preview request was cancelled before {before}"));
        }
        if !work.accepts_directory(path, self.cross_folder) {
            return Err("preview request left the active directory".into());
        }
        Ok(())
    }
}

impl RenderQueue {
    pub(super) fn enqueue_session(
        &self,
        mut work: std::sync::MutexGuard<'_, WorkState>,
        id: String,
        path: std::path::PathBuf,
        run: Box<dyn FnOnce(crate::jobs::CancellationToken) + Send>,
    ) {
        let trace_id = trace::session_id(&id);
        work.sessions.push_back(SessionWork {
            id,
            path,
            cancellation: trace::token().with_wait_signal(),
            run,
        });
        let queued = trace::queued_us();
        drop(work);
        if let (Some(id), Some(us)) = (trace_id, queued) {
            trace::record(|| format!("event=session_enqueue id={id} queued_us={us}"));
        }
        self.work.1.notify_one();
    }

    pub(super) fn request(
        &self,
        app: &CoreRuntime,
        request: PreviewRequest,
    ) -> Result<PreviewSubscription, String> {
        self.request_scoped(app, request, false)
    }

    pub(super) fn request_scoped(
        &self,
        app: &CoreRuntime,
        request: PreviewRequest,
        cross_folder: bool,
    ) -> Result<PreviewSubscription, String> {
        self.admit(app, request, cross_folder, None)
            .map(|subscription| subscription.expect("ordinary request always has a subscriber"))
    }

    /// None transfers delivery to the explicitly supplied native session.
    pub(super) fn admit(
        &self,
        app: &CoreRuntime,
        request: PreviewRequest,
        cross_folder: bool,
        tiff: Option<TiffRequest>,
    ) -> Result<Option<PreviewSubscription>, String> {
        if app.is_stopping() {
            return Err("application is shutting down".into());
        }
        let request_id = request.request_id.clone();
        trace::record(|| {
            format!(
                "event=request id={} level={:?} priority={:?} epoch={:?}",
                trace::id(&request_id),
                request.level,
                request.priority,
                request.selection
            )
        });
        let consumer = Admission {
            id: &request_id,
            selection: request.selection,
            generation: tiff.as_ref().map_or_else(
                || self.request_generation.load(Ordering::Relaxed),
                |request| request.generation,
            ),
            cross_folder,
        };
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
        let result = self.request_inner(app, request, &consumer, kind, tiff);
        drop(admission);
        let mut work = self.work.0.lock().expect("preview queue lock poisoned");
        work.admitting.remove(&request_id);
        if Arc::strong_count(&gate) == 2 {
            work.admission_locks.remove(&identity);
        }
        if result.is_ok() {
            consumer.check(self, &mut work, &identity.0, "reply")?;
        }
        result
    }

    fn request_inner(
        &self,
        app: &CoreRuntime,
        request: PreviewRequest,
        consumer: &Admission<'_>,
        kind: AssetKind,
        tiff: Option<TiffRequest>,
    ) -> Result<Option<PreviewSubscription>, String> {
        {
            // A consumer can leave while waiting for its per-source gate.
            // Consume that cancellation before opening even a cached source.
            let mut work = self.work.0.lock().expect("preview queue lock poisoned");
            consumer.check(self, &mut work, &request.path, "admission")?;
            // Cancellation can reach the strip worker while it is handing
            // back unsupported input. From here on, admitting tracks this ID.
            if let Some(TiffAction::ResumeArtifact(token)) = tiff.as_ref().map(|r| &r.action)
                && token.is_cancelled()
            {
                return Err("TIFF session cancelled".into());
            }
        }
        // Observe after waiting for this path's gate, so a live projection
        // can use a single current observation, even on a network volume.
        trace::record(|| format!("event=observe id={}", trace::id(consumer.id)));
        let source_revision = ProjectionSourceRevision::observe(
            &request.path,
            &request.preview_dir,
            kind,
            request.level,
        )?;
        if let Some(candidate) = &tiff
            && (kind != AssetKind::Tiff
                || request.level != RenderLevel::Full
                || consumer.selection.is_none()
                || source_revision.media_revision.revision_id != candidate.revision)
        {
            return Err("TIFF source changed during zoom".into());
        }
        let PreviewRequest {
            request_id,
            level,
            priority,
            rank,
            ..
        } = request;
        let state_key = (source_revision.path.clone(), source_revision.level);

        if let Some(cached) = self.cached_projection(&state_key, &source_revision)? {
            trace::record(|| {
                format!(
                    "event=hit id={} job={} serial={:?}",
                    trace::id(consumer.id),
                    cached.valid_at,
                    trace::serial(cached.result.as_ref()),
                )
            });
            let (sender, receiver) = mpsc::channel();
            let _ = sender.send(Ok(cached.clone()));
            return Ok(Some((Some(cached), receiver)));
        }

        let (sender, receiver) = mpsc::channel();
        let key = RequestKey {
            source_revision: source_revision.clone(),
            generation: consumer.generation,
        };
        let schedule_key = PreviewScheduleKey {
            path: source_revision.path.clone(),
            level: source_revision.level,
        };
        let mut work = self.work.0.lock().expect("preview queue lock poisoned");
        consumer.check(self, &mut work, &source_revision.path, "admission")?;
        // A live Full may already be developing an interim image. Join it.
        // Smaller requests can restart at the foreground decode gate. Carry
        // every subscriber across any replacement, including a cancelled Full.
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
        if let Some(TiffAction::TryStrip(run)) = tiff.map(|r| r.action)
            && carried_waiters.is_empty()
            && !work.active.contains_key(&key)
            && !work.pending.contains_key(&key)
        {
            // Same gate and lock as a join. A cancelled producer with no
            // remaining subscribers can still be unwinding in another slot.
            self.enqueue_session(
                work,
                request_id,
                source_revision.path,
                Box::new(move |token| run(source_revision.media_revision, token)),
            );
            return Ok(None);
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
            trace::record(|| {
                format!(
                    "event=join_active id={} job={}",
                    trace::id(consumer.id),
                    projection.valid_at
                )
            });
            return Ok(Some((Some(projection), receiver)));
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
            trace::record(|| {
                format!(
                    "event=join_pending id={} job={}",
                    trace::id(consumer.id),
                    projection.valid_at
                )
            });
            return Ok(Some((Some(projection), receiver)));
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
        if let Err(error) = consumer.check(self, &mut work, &source_revision.path, "admission") {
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
        // The viewport can release a promotion while the projection is written.
        let effective_position = work
            .schedule
            .effective_position(&schedule_key)
            .unwrap_or(requested_position);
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
            cancellation: trace::token(),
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
        let queued = trace::queued_us();
        drop(work);
        if let Some(us) = queued {
            trace::record(|| {
                format!(
                    "event=enqueue id={} job={valid_at} queued_us={us}",
                    trace::id(consumer.id)
                )
            });
        }
        let _ = app.publish(CoreEvent::ImageProjectionUpdated(Box::new(loading)));
        self.work.1.notify_one();
        Ok(Some((None, receiver)))
    }
}
