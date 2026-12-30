//! Run native sessions and preview requests, including interim upgrades and
//! persistence callbacks. Only moving work between pending and active and
//! collecting its consumers requires the queue lock.
use super::{
    PreviewScheduleKey, RenderQueue, RequestKey, SessionWork, Waiter, WorkRequest, WorkState,
    priority_from_position,
    projection::{ProjectionSourceRevision, ProjectionUpdate},
    trace,
};
use crate::{
    events::CoreEvent,
    jobs::{CancellationToken, SchedulePosition},
    resources::types::{ImageProjection, ResourceLoadStatus},
    runtime::CoreRuntime,
};
use oxy_media::types::{MediaPersistence, MediaSatisfaction, PreviewPriority, RenderLevel};
use std::sync::{Arc, Mutex, mpsc::Receiver};

enum WorkerTask {
    Preview(RequestKey, Arc<Mutex<WorkRequest>>, SchedulePosition),
    Session(SessionWork),
}

impl WorkState {
    fn start_task(&mut self) -> Option<WorkerTask> {
        if let Some(session) = self.sessions.pop_front() {
            self.active_sessions.insert(
                session.id.clone(),
                (session.path.clone(), session.cancellation.clone()),
            );
            Some(WorkerTask::Session(session))
        } else {
            self.pending.pop().map(|(key, request, position)| {
                let schedule_key = PreviewScheduleKey {
                    path: key.source_revision.path.clone(),
                    level: key.source_revision.level,
                };
                if let Some(keys) = self.pending_keys.get_mut(&schedule_key) {
                    keys.remove(&key);
                    if keys.is_empty() {
                        self.pending_keys.remove(&schedule_key);
                    }
                }
                let mut request = request;
                request.started_tier = position.tier;
                let request = Arc::new(Mutex::new(request));
                self.active.insert(key.clone(), Arc::clone(&request));
                WorkerTask::Preview(key, request, position)
            })
        }
    }

    // A promotion can install a replacement with the exact same key while
    // the old decoder unwinds. Only the worker owning this slot may remove it.
    fn finish_preview(
        &mut self,
        key: &RequestKey,
        request: &Arc<Mutex<WorkRequest>>,
    ) -> Vec<Waiter> {
        let waiters = std::mem::take(
            &mut request
                .lock()
                .expect("active preview request lock poisoned")
                .waiters,
        );
        if self
            .active
            .get(key)
            .is_some_and(|active| Arc::ptr_eq(active, request))
        {
            self.active.remove(key);
        }
        for waiter in &waiters {
            let changes = self.schedule.release_scope(&waiter.id);
            self.apply_schedule_changes(changes);
        }
        waiters
    }
}

impl WorkRequest {
    fn deliver_interim(
        &mut self,
        accepted: &Result<ImageProjection, String>,
        dispatched: SchedulePosition,
    ) -> SchedulePosition {
        for waiter in &mut self.waiters {
            if !waiter.interim_delivered {
                let _ = waiter.sender.send(accepted.clone());
                waiter.interim_delivered = true;
            }
        }
        self.media_position(dispatched)
    }
}

impl RenderQueue {
    pub(super) fn worker_count(&self) -> usize {
        if self.lane == RenderLevel::Full {
            crate::jobs::loupe_worker_count()
        } else {
            crate::jobs::image_worker_count()
        }
    }

    pub(super) fn spawn_worker(&self, app: CoreRuntime, worker_index: usize) {
        let queue = self.clone();
        app.clone()
            .spawn_named(format!("oxy-{:?}-{worker_index}", self.lane), move || {
                loop {
                    let request = {
                        let mut pending = queue.work.0.lock().expect("preview queue lock poisoned");
                        while pending.pending.is_empty()
                            && pending.sessions.is_empty()
                            && !app.is_stopping()
                        {
                            pending = queue
                                .work
                                .1
                                .wait(pending)
                                .expect("preview queue lock poisoned");
                        }
                        if app.is_stopping() {
                            return;
                        }
                        pending.start_task()
                    };
                    match request {
                        Some(WorkerTask::Session(session)) => queue.run_session(session),
                        Some(WorkerTask::Preview(key, request, position)) => {
                            queue.run_preview(&app, key, request, position);
                        }
                        None => continue,
                    }
                }
            })
            .expect("failed to start image projection worker");
    }

    fn run_session(&self, session: SessionWork) {
        let _foreground = self.library.foreground.enter();
        let id = session.id;
        trace::record(|| {
            format!(
                "event=session_start id={} slots={}",
                trace::id(&id),
                self.worker_count()
            )
        });
        let cancellation = session.cancellation.clone();
        if !session.cancellation.is_cancelled() {
            // A failed adapter must not permanently remove a full worker.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (session.run)(session.cancellation);
            }));
        }
        self.work
            .0
            .lock()
            .expect("preview queue lock poisoned")
            .active_sessions
            .remove(&id);
        trace::record(|| {
            format!(
                "event=session_end id={} {}",
                trace::id(&id),
                trace::cancellation(&cancellation),
            )
        });
        self.work.1.notify_all();
    }

    fn transition_ready(
        &self,
        source_revision: &ProjectionSourceRevision,
        valid_at: u64,
        result: &oxy_media::types::PreviewResult,
        cancellation: &CancellationToken,
    ) -> Result<ImageProjection, String> {
        let guarded = result.is_guarded_embedded_full(source_revision.kind)
            || result.is_direct_original(source_revision.kind);
        let projection = if cancellation.is_cancelled() {
            Err("preview request cancelled".to_owned())
        } else {
            self.transition_checked(
                ProjectionUpdate {
                    source_revision: source_revision.clone(),
                    valid_at,
                    status: ResourceLoadStatus::Ready,
                    result: Some(result.clone()),
                    error: None,
                },
                guarded.then_some(cancellation),
            )
        };
        // A newer projection may also have won during the write. Only the
        // returned descriptor could have become visible through this call.
        if guarded
            && let Some(resource) = &result.resource
            && projection
                .as_ref()
                .ok()
                .and_then(|p| p.result.as_ref())
                .and_then(|r| r.resource.as_ref())
                .is_none_or(|live| live.resource_id != resource.resource_id)
        {
            oxy_media::shared_resource_registry()
                .release_unpublished_preview(source_revision.kind, result);
        }
        projection
    }

    fn run_preview(
        &self,
        app: &CoreRuntime,
        key: RequestKey,
        request: Arc<Mutex<WorkRequest>>,
        dispatched: SchedulePosition,
    ) {
        // A Loupe waiter can join a Full after dequeue. Sample each media
        // call against the original dispatch so a withdrawn boost can expire.
        let (source_revision, valid_at, cancellation, first) = {
            let request = request
                .lock()
                .expect("active preview request lock poisoned");
            (
                request.source_revision.clone(),
                request.valid_at,
                request.cancellation.clone(),
                request.media_position(dispatched),
            )
        };
        let mut foreground = (first.tier <= 1).then(|| self.library.foreground.enter());
        let priority = priority_from_position(first);
        trace::record(|| {
            cancellation.set_trace_job(valid_at);
            format!(
                "event=start job={valid_at} level={:?} priority={priority:?} slots={} volume={:?}",
                source_revision.level,
                self.worker_count(),
                source_revision.diagnostic_volume(),
            )
        });
        let preview = oxy_media::preview_for_app_with_completion(
            &source_revision.path,
            &source_revision.preview_dir,
            source_revision.level,
            priority,
            source_revision.kind,
            &cancellation,
        )
        .and_then(|preview| source_revision.validate_preview(preview));
        trace::record(|| {
            let (outcome, diag) = match &preview {
                Ok(p) => ("ok", p.result.diagnostics.as_ref()),
                Err(error) => (trace::media_failure(error), None),
            };
            format!(
                "event=media_return job={valid_at} outcome={outcome} serial={:?} read_bytes={:?} decode_ms={:?} wait_ms={:?} source_us={:?} decode_us={:?}",
                trace::serial(preview.as_ref().ok().map(|p| &p.result)),
                diag.and_then(|d| d.source_read_bytes),
                diag.and_then(|d| d.decode_ms),
                diag.and_then(|d| d.queue_wait_ms),
                trace::timestamp_us(cancellation.source_started_at()),
                trace::timestamp_us(cancellation.decode_started_at()),
            )
        });
        let (result, completions) = match preview {
            Ok(preview) => (Ok(preview.result), preview.completions),
            Err(error) => (Err(error.to_string()), Vec::new()),
        };
        let projection = match &result {
            Ok(result) => self.transition_ready(&source_revision, valid_at, result, &cancellation),
            Err(_) if cancellation.is_cancelled() => Err("preview request cancelled".to_owned()),
            Err(error) => self.transition(ProjectionUpdate {
                source_revision: source_revision.clone(),
                valid_at,
                status: ResourceLoadStatus::Error,
                result: None,
                error: Some(error.clone()),
            }),
        };
        let (projection, accepted) = match projection {
            Ok(projection)
                if projection.status == ResourceLoadStatus::Ready
                    && projection.source_revision == source_revision.token()
                    && projection.result.is_some() =>
            {
                (Some(projection.clone()), Ok(projection))
            }
            Ok(projection) => (
                Some(projection),
                Err(result
                    .as_ref()
                    .err()
                    .cloned()
                    .unwrap_or_else(|| "image request was superseded".to_owned())),
            ),
            Err(error) => (None, Err(error)),
        };
        let mut delivered = projection
            .filter(|projection| projection.error.as_deref() != Some("invalidated"))
            .is_some_and(|projection| {
                app.publish(CoreEvent::ImageProjectionUpdated(Box::new(projection)))
                    .is_ok()
            });
        for completion in completions {
            self.spawn_persistence_completion(
                app.clone(),
                source_revision.clone(),
                valid_at,
                completion,
            );
        }
        let is_interim = !cancellation.is_cancelled()
            && result
                .as_ref()
                .is_ok_and(|result| result.satisfaction == Some(MediaSatisfaction::Interim));
        let final_accepted = if is_interim {
            let upgrade = request
                .lock()
                .expect("active preview request lock poisoned")
                .deliver_interim(&accepted, dispatched);
            // Keep both calls on the same token. Enter the foreground gate
            // only after releasing the request lock, including on a join.
            if upgrade.tier <= 1 {
                foreground.get_or_insert_with(|| self.library.foreground.enter());
            } else {
                drop(foreground.take());
            }
            match self.run_interim_upgrade(
                app,
                &source_revision,
                valid_at,
                priority_from_position(upgrade),
                &cancellation,
            ) {
                Ok(Some(projection)) => Ok(projection),
                Ok(None) => accepted,
                Err(error) => Err(error),
            }
        } else {
            accepted
        };
        let waiters = self
            .work
            .0
            .lock()
            .expect("preview queue lock poisoned")
            .finish_preview(&key, &request);
        trace::record(|| {
            use std::fmt::Write;

            let mut line = format!(
                "event=end job={valid_at} consumers={} accepted={} serial={:?} {}",
                waiters.len(),
                final_accepted.is_ok(),
                trace::serial(final_accepted.as_ref().ok().and_then(|p| p.result.as_ref())),
                trace::cancellation(&cancellation),
            );
            // An encoded interim can precede the first pixel decode. The
            // upgrade shares the token, so this is still the job's first
            // decode, not necessarily the start of a second decoder.
            if is_interim {
                write!(
                    line,
                    " first_decode_us={:?}",
                    trace::timestamp_us(cancellation.decode_started_at())
                )
                .expect("write to trace string");
            }
            if let Some(source) = cancellation.reused_jpeg() {
                use oxy_media::control::ReusedJpeg;
                let (key, job) = match source {
                    ReusedJpeg::Raw(job) => ("reused_raw_job", job),
                    ReusedJpeg::Hsp(job) => ("reused_hsp_job", job),
                };
                write!(line, " {key}={job}").expect("write to trace string");
            }
            if let Some(stages) = cancellation.raw_permit_times() {
                for (name, instant) in ["request", "grant", "return"].into_iter().zip(stages) {
                    if let Some(us) = trace::timestamp_us(Some(instant)) {
                        write!(line, " raw_permit_{name}_us={us}").expect("write to trace string");
                    }
                }
            }
            if let Some((stages, writes)) = cancellation.tiff_full_stages() {
                let names = ["stage", "wait", "source", "encode", "written", "published"];
                for (name, instant) in names.into_iter().zip(stages) {
                    if let Some(us) = trace::timestamp_us(Some(instant)) {
                        write!(line, " tiff_{name}_us={us}").expect("write to trace string");
                    }
                }
                write!(
                    line,
                    " tiff_write_us={} tiff_write_bytes={}",
                    writes.elapsed.as_micros(),
                    writes.bytes,
                )
                .expect("write to trace string");
            } else if let Some(writes) = cancellation.tiff_partial_writes() {
                write!(
                    line,
                    " tiff_partial_write_us={} tiff_partial_write_bytes={}",
                    writes.elapsed.as_micros(),
                    writes.bytes,
                )
                .expect("write to trace string");
            }
            line
        });
        for waiter in waiters {
            if !waiter.interim_delivered {
                delivered |= waiter.sender.send(final_accepted.clone()).is_ok();
            }
        }
        // Stop can close the event gate and drain the waiters after the map
        // accepted a fresh original. Only retire the dispatcher's own grace.
        // A concurrent cache hit or renewal already owns a separate claim.
        if !delivered
            && app.is_stopping()
            && let Ok(result) = &result
            && result.is_direct_original(source_revision.kind)
        {
            oxy_media::shared_resource_registry()
                .release_unpublished_preview(source_revision.kind, result);
        }
        self.work.1.notify_all();
    }

    fn run_interim_upgrade(
        &self,
        app: &CoreRuntime,
        source_revision: &ProjectionSourceRevision,
        valid_at: u64,
        priority: PreviewPriority,
        cancellation: &CancellationToken,
    ) -> Result<Option<ImageProjection>, String> {
        // Thumbnail Interim is the terminal display contract: this level has no
        // native upgrade phase, and the frontend settles it as displayable.
        if source_revision.level == RenderLevel::Thumbnail || cancellation.is_cancelled() {
            return Ok(None);
        }
        let upgrade = match oxy_media::preview_for_app_upgrade(
            &source_revision.path,
            &source_revision.preview_dir,
            source_revision.level,
            priority,
            source_revision.kind,
            cancellation,
        )
        .and_then(|preview| source_revision.validate_preview(preview))
        {
            Ok(upgrade) => upgrade,
            Err(_) if cancellation.is_cancelled() => return Ok(None),
            Err(error) => {
                let message = error.to_string();
                let projection = self.transition_interim_upgrade_error(
                    source_revision,
                    valid_at,
                    message.clone(),
                )?;
                let _ = app.publish(CoreEvent::ImageProjectionUpdated(Box::new(projection)));
                return Err(message);
            }
        };
        if cancellation.is_cancelled() {
            return Ok(None);
        }
        if upgrade.result.satisfaction != Some(MediaSatisfaction::Satisfied) {
            let message = "preview upgrade did not produce a satisfied artifact".to_owned();
            let projection =
                self.transition_interim_upgrade_error(source_revision, valid_at, message.clone())?;
            let _ = app.publish(CoreEvent::ImageProjectionUpdated(Box::new(projection)));
            return Err(message);
        }
        let resource_id = upgrade
            .result
            .resource
            .as_ref()
            .map(|resource| resource.resource_id.clone());
        let projection = self.transition(ProjectionUpdate {
            source_revision: source_revision.clone(),
            valid_at,
            status: ResourceLoadStatus::Ready,
            result: Some(upgrade.result),
            error: None,
        });
        let projection = projection?;
        if projection.source_revision != source_revision.token() {
            return Err("image request was superseded".into());
        }
        let _ = app.publish(CoreEvent::ImageProjectionUpdated(Box::new(
            projection.clone(),
        )));
        for completion in upgrade.completions {
            if resource_id.is_some() {
                self.spawn_persistence_completion(
                    app.clone(),
                    source_revision.clone(),
                    valid_at,
                    completion,
                );
            }
        }
        Ok(Some(projection))
    }

    fn spawn_persistence_completion(
        &self,
        app: CoreRuntime,
        source_revision: ProjectionSourceRevision,
        valid_at: u64,
        completion: Receiver<oxy_media::PersistenceCompletion>,
    ) {
        let queue = self.clone();
        let _ = app.clone().spawn_blocking(move || {
            let Ok(completion) = completion.recv() else {
                return;
            };
            let (resource_id, managed_path, persistence) = match completion {
                oxy_media::PersistenceCompletion::Persisted { resource_id, path } => {
                    // The write counts toward capacity even if the original
                    // projection was replaced while persistence was pending.
                    queue.cache.schedule_prune(Some(path.clone()));
                    (resource_id, Some(path), MediaPersistence::Persisted)
                }
                oxy_media::PersistenceCompletion::Failed { resource_id, .. } => {
                    (resource_id, None, MediaPersistence::Skipped)
                }
            };
            let current = queue
                .projections
                .read()
                .expect("image projection lock poisoned")
                .get(&(source_revision.path.clone(), source_revision.level))
                .filter(|projection| {
                    projection.source_revision == source_revision.token()
                        && projection.valid_at == valid_at
                        && projection.result.as_ref().and_then(|result| {
                            result
                                .resource
                                .as_ref()
                                .map(|resource| &resource.resource_id)
                        }) == Some(&resource_id)
                })
                .cloned();
            let Some(current) = current else {
                return;
            };
            let Some(mut result) = current.result else {
                return;
            };
            if let Some(managed_path) = managed_path {
                result.path = managed_path;
            }
            result.persistence = Some(persistence);
            if let Ok(projection) = queue.transition(ProjectionUpdate {
                source_revision,
                valid_at,
                status: ResourceLoadStatus::Ready,
                result: Some(result),
                error: None,
            }) {
                let _ = app.publish(CoreEvent::ImageProjectionUpdated(Box::new(projection)));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        PreviewIdentity, PreviewRequest, PreviewSubscription, TiffAction, TiffRequest,
        tests::{take_loading, thumbnail_queue},
    };
    use super::*;
    use std::time::Duration;

    #[test]
    fn shutdown_reclaims_a_direct_thumbnail_only_if_neither_delivery_succeeded() {
        let registry = oxy_media::shared_resource_registry();
        for (stopped, listening) in [(true, false), (true, true), (false, false)] {
            let dir = tempfile::tempdir().unwrap();
            let queue = thumbnail_queue(dir.path());
            let (app, events) = CoreRuntime::channel();
            let path = dir.path().join("thumbnail.png");
            image::RgbImage::new(64, 64).save(&path).unwrap();
            let (replay, reply) = request_in_lane(
                &queue,
                &app,
                &path,
                &dir.path().join("cache"),
                "grid",
                PreviewPriority::Visible,
            );
            take_loading(&events, replay);
            let Some(WorkerTask::Preview(key, active, position)) =
                queue.work.0.lock().unwrap().start_task()
            else {
                panic!("missing thumbnail worker")
            };
            // Drive the event gate and subscriber independently. A real stop
            // closes the gate before its callbacks cancel active producers.
            let reply = listening.then_some(reply);
            if stopped {
                app.stop();
            }
            queue.run_preview(&app, key, active, position);
            let projection = &queue.projections.read().unwrap()[&(path, RenderLevel::Thumbnail)];
            let id = &projection
                .result
                .as_ref()
                .unwrap()
                .resource
                .as_ref()
                .unwrap()
                .resource_id;
            let leased = registry.has_ui_lease(id);
            registry.release(id);
            assert_eq!(leased, !stopped || listening);
            if let Some(reply) = reply {
                assert!(reply.try_recv().unwrap().is_ok());
            }
            assert_eq!(
                events
                    .try_iter()
                    .any(|e| matches!(e, CoreEvent::ImageProjectionUpdated(_))),
                !stopped,
            );
        }
    }

    #[test]
    fn cancelling_a_direct_thumbnail_spares_other_originals_and_active_reads() {
        use oxy_media::types::{AssetKind, PreviewKind};
        let dir = tempfile::tempdir().unwrap();
        let queue = thumbnail_queue(dir.path());
        let path = dir.path().join("small.png");
        image::RgbImage::new(64, 64).save(&path).unwrap();
        let cache = dir.path().join("cache");
        let registry = oxy_media::shared_resource_registry();
        for level in [RenderLevel::Thumbnail, RenderLevel::Preview] {
            let source =
                ProjectionSourceRevision::observe(&path, &cache, AssetKind::Png, level).unwrap();
            let token = CancellationToken::default();
            let lookup = || {
                oxy_media::preview_for_app(
                    &path,
                    &cache,
                    level,
                    PreviewPriority::Visible,
                    AssetKind::Png,
                    &token,
                )
                .unwrap()
            };
            // Same source, generation and running-work promise. A direct
            // original is registered again even on the second call.
            let current = lookup();
            let rejected = lookup();
            let renewed = lookup();
            assert_eq!(rejected.kind, PreviewKind::Original);
            assert_eq!(rejected.persistence, Some(MediaPersistence::NotApplicable));
            let live = &current.resource.as_ref().unwrap().resource_id;
            let stale = &rejected.resource.as_ref().unwrap().resource_id;
            let other = &renewed.resource.as_ref().unwrap().resource_id;
            assert_ne!(live, stale);
            assert_ne!(other, stale);
            let read = registry.resolve(stale).unwrap();
            assert!(registry.renew(other));
            token.cancel();
            for result in [&rejected, &renewed] {
                assert!(queue.transition_ready(&source, 1, result, &token).is_err());
            }
            let leases = [live, stale, other].map(|id| registry.has_ui_lease(id));
            for id in [live, stale, other] {
                registry.release(id);
            }
            assert_eq!(leases, [true, false, true], "{level:?}");
            assert!(!registry.materialize(&read).unwrap().is_empty());
        }
    }

    #[test]
    #[ignore = "requires the Nikon D850 TIFF"]
    fn cancelled_tiff_full_releases_only_the_unpublished_interim() {
        use oxy_media::types::{AssetKind, PreviewKind};
        let dir = tempfile::tempdir().unwrap();
        let queue = thumbnail_queue(dir.path());
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/nikon_d850.tif");
        let cache = dir.path().join("cache");
        let token = CancellationToken::default();
        oxy_media::preview(
            &path,
            &cache,
            RenderLevel::Thumbnail,
            PreviewPriority::Visible,
            AssetKind::Tiff,
            &token,
        )
        .unwrap();
        let source =
            ProjectionSourceRevision::observe(&path, &cache, AssetKind::Tiff, RenderLevel::Full)
                .unwrap();
        let lookup = || {
            oxy_media::preview_for_app(
                &path,
                &cache,
                RenderLevel::Full,
                PreviewPriority::Preload,
                AssetKind::Tiff,
                &token,
            )
            .unwrap()
        };
        let current = lookup();
        let rejected = lookup();
        assert_eq!(rejected.kind, PreviewKind::Embedded);
        assert_eq!(rejected.persistence, Some(MediaPersistence::Persisted));
        assert_eq!(rejected.satisfaction, Some(MediaSatisfaction::Interim));
        let registry = oxy_media::shared_resource_registry();
        let live = &current.resource.as_ref().unwrap().resource_id;
        let stale = &rejected.resource.as_ref().unwrap().resource_id;
        assert_ne!(live, stale);
        assert!(registry.has_ui_lease(stale));
        token.cancel();
        assert!(
            queue
                .transition_ready(&source, 1, &rejected, &token)
                .is_err()
        );
        let leaked = registry.has_ui_lease(stale);
        let preserved = registry.has_ui_lease(live);
        registry.release(live);
        registry.release(stale);
        assert!(preserved);
        assert!(!leaked);
    }

    #[test]
    fn stale_persistence_schedules_pruning_only_after_a_successful_write() {
        use crate::resources::cache::CacheManager;
        use oxy_media::{PersistenceCompletion, types::AssetKind};
        use std::sync::mpsc;

        let directory = tempfile::tempdir().unwrap();
        let mut queue = thumbnail_queue(directory.path());
        let maintenance = CoreRuntime::default();
        let cache = directory.path().join("previews");
        queue.cache = Arc::new(
            CacheManager::load(
                maintenance.clone(),
                cache.clone(),
                directory.path().join("config.json"),
            )
            .unwrap(),
        );
        let path = directory.path().join("photo.jpg");
        std::fs::write(&path, b"source").unwrap();
        let source = ProjectionSourceRevision::observe(
            &path,
            &cache,
            AssetKind::Jpeg,
            RenderLevel::Thumbnail,
        )
        .unwrap();

        for (completion, expected_workers) in [
            (
                PersistenceCompletion::Failed {
                    resource_id: "failed".into(),
                    message: "write failed".into(),
                },
                0,
            ),
            (
                PersistenceCompletion::Persisted {
                    resource_id: "saved".into(),
                    path: cache.join("thumbnail.jpg"),
                },
                1,
            ),
        ] {
            // The projection is gone. The callback owns the last event sender,
            // so disconnection confirms it finished without publishing a reply.
            let (app, events) = CoreRuntime::channel();
            let (tx, rx) = mpsc::channel();
            queue.spawn_persistence_completion(app, source.clone(), 1, rx);
            tx.send(completion).unwrap();
            assert!(matches!(
                events.recv_timeout(Duration::from_secs(2)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            ));
            assert!(queue.projections.read().unwrap().is_empty());
            assert_eq!(maintenance.active_workers(), expected_workers);
        }
        assert!(maintenance.shutdown(Duration::from_secs(2)));
    }

    #[test]
    fn replacing_a_file_after_enqueue_rejects_the_old_request_and_allows_a_retry() {
        let directory = tempfile::tempdir().unwrap();
        let queue = thumbnail_queue(directory.path());
        let (app, events) = CoreRuntime::channel();
        let path = directory.path().join("changed.png");
        image::RgbImage::new(8, 4).save(&path).unwrap();
        let request = |id: &str| {
            queue
                .request(
                    &app,
                    PreviewRequest {
                        selection: None,
                        request_id: id.into(),
                        path: path.clone(),
                        preview_dir: directory.path().join("previews"),
                        level: RenderLevel::Full,
                        priority: PreviewPriority::Loupe,
                        rank: 0,
                    },
                )
                .unwrap()
        };
        let run = || {
            let Some(WorkerTask::Preview(key, active, position)) =
                queue.work.0.lock().unwrap().start_task()
            else {
                panic!("missing producer")
            };
            queue.run_preview(&app, key, active, position);
        };
        let (replay, first) = request("before");
        let original = take_loading(&events, replay);
        image::RgbImage::new(32, 16).save(&path).unwrap();
        run();
        assert!(first.recv_timeout(Duration::from_secs(2)).unwrap().is_err());
        let (replay, second) = request("after");
        let changed = take_loading(&events, replay);
        assert_ne!(original.source_revision, changed.source_revision);
        run();
        let reply = second
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        assert_eq!(reply.source_revision, changed.source_revision);
        let result = reply.result.unwrap();
        assert_eq!((result.width, result.height), (32, 16));
        oxy_media::shared_resource_registry().release(&result.resource.unwrap().resource_id);
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    fn request_in_lane(
        queue: &RenderQueue,
        app: &CoreRuntime,
        path: &std::path::Path,
        cache: &std::path::Path,
        id: &str,
        priority: PreviewPriority,
    ) -> PreviewSubscription {
        queue
            .request(
                app,
                PreviewRequest {
                    selection: None,
                    request_id: id.into(),
                    path: path.to_owned(),
                    preview_dir: cache.to_owned(),
                    level: queue.lane,
                    priority,
                    rank: 0,
                },
            )
            .unwrap()
    }

    #[test]
    fn native_tiff_joins_live_artifacts_but_skips_a_cancelled_neighbor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.tif");
        std::fs::write(&path, b"queue test").unwrap();
        let revision = oxy_media::SourceRevision::observe(&path).unwrap();
        let mut queue = thumbnail_queue(dir.path());
        queue.lane = RenderLevel::Full;
        let (app, events) = CoreRuntime::channel();
        let epoch = queue.work.0.lock().unwrap().select_full(&path);
        let cache = dir.path().join("previews");
        let (initial, first) = request_in_lane(
            &queue,
            &app,
            &path,
            &cache,
            "neighbor",
            PreviewPriority::Preload,
        );
        let loading = take_loading(&events, initial);
        let (delivered, reply) = std::sync::mpsc::channel();
        let request = |id: &str, epoch| {
            let output = delivered.clone();
            queue
                .admit(
                    &app,
                    PreviewRequest {
                        selection: Some(epoch),
                        request_id: id.into(),
                        path: path.clone(),
                        preview_dir: cache.clone(),
                        level: RenderLevel::Full,
                        priority: PreviewPriority::Loupe,
                        rank: 0,
                    },
                    false,
                    Some(TiffRequest {
                        revision: revision.revision_id.clone(),
                        generation: 0,
                        action: TiffAction::TryStrip(Box::new(move |source, token| {
                            assert!(!token.is_cancelled());
                            output.send(source).unwrap();
                        })),
                    }),
                )
                .unwrap()
        };
        let (pending, second) = request("pending", epoch).unwrap();
        assert_eq!(pending.unwrap().valid_at, loading.valid_at);
        let Some(WorkerTask::Preview(_, active, position)) =
            queue.work.0.lock().unwrap().start_task()
        else {
            panic!("missing joined producer")
        };
        assert_eq!(priority_from_position(position), PreviewPriority::Loupe);
        let (joined, third) = request("active", epoch).unwrap();
        assert_eq!(joined.unwrap().valid_at, loading.valid_at);
        let returned = {
            let mut work = queue.work.0.lock().unwrap();
            assert!(work.sessions.is_empty());
            work.select_full(&dir.path().join("next.tif"));
            work.select_full(&path)
        };
        assert!(active.lock().unwrap().cancellation.is_cancelled());
        for receiver in [first, second, third] {
            assert!(receiver.try_recv().unwrap().is_err());
        }
        assert!(request("new", returned).is_none());
        let Some(WorkerTask::Session(session)) = queue.work.0.lock().unwrap().start_task() else {
            panic!("cancelled work must not force a fresh artifact")
        };
        queue.run_session(session);
        assert_eq!(reply.try_recv().unwrap(), revision);
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn native_tiff_rechecks_cancellation_directory_and_source_before_retry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.tif");
        std::fs::write(&path, b"original").unwrap();
        let revision = oxy_media::SourceRevision::observe(&path)
            .unwrap()
            .revision_id;
        let mut queue = thumbnail_queue(dir.path());
        queue.lane = RenderLevel::Full;
        let (app, _) = CoreRuntime::channel();
        let epoch = queue.work.0.lock().unwrap().select_full(&path);
        let request = |id: &str, generation, action| {
            queue.admit(
                &app,
                PreviewRequest {
                    request_id: id.into(),
                    selection: Some(epoch),
                    path: path.clone(),
                    preview_dir: dir.path().join("previews"),
                    level: RenderLevel::Full,
                    priority: PreviewPriority::Loupe,
                    rank: 0,
                },
                false,
                Some(TiffRequest {
                    revision: revision.clone(),
                    generation,
                    action,
                }),
            )
        };
        let strip = || TiffAction::TryStrip(Box::new(|_, _| panic!("cancelled before opening")));
        assert!(request("first", 0, strip()).unwrap().is_none());
        let Some(WorkerTask::Session(first)) = queue.work.0.lock().unwrap().start_task() else {
            panic!("missing session")
        };
        assert!(queue.cancel_request(
            PreviewIdentity {
                path: path.clone(),
                level: RenderLevel::Full
            },
            "first"
        ));
        assert!(
            request(
                "first",
                0,
                TiffAction::ResumeArtifact(first.cancellation.clone())
            )
            .is_err()
        );
        queue.run_session(first);
        assert!(request("second", 0, strip()).unwrap().is_none());
        let Some(WorkerTask::Session(second)) = queue.work.0.lock().unwrap().start_task() else {
            panic!("missing second session")
        };
        queue.invalidate_directory(&dir.path().join("other"));
        assert!(!second.cancellation.is_cancelled());
        assert!(request("stale", 0, strip()).is_err());
        assert!(request("pending", 1, strip()).unwrap().is_none());
        queue.invalidate_directory(dir.path());
        assert!(second.cancellation.is_cancelled());
        queue.run_session(second);
        let Some(WorkerTask::Session(pending)) = queue.work.0.lock().unwrap().start_task() else {
            panic!("missing pending session")
        };
        assert!(pending.cancellation.is_cancelled());
        queue.run_session(pending);
        std::fs::write(&path, b"replaced source").unwrap();
        assert!(request("changed", 2, strip()).is_err());
        assert!(queue.work.0.lock().unwrap().start_task().is_none());
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "requires the Nikon D850 TIFF"]
    fn joined_tiff_upgrade_protects_the_selected_full_after_the_interim() {
        use oxy_media::types::AssetKind;
        let dir = tempfile::tempdir().unwrap();
        let mut queue = thumbnail_queue(dir.path());
        queue.lane = RenderLevel::Full;
        let (app, events) = CoreRuntime::channel();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/nikon_d850.tif");
        let cache = dir.path().join("previews");
        oxy_media::preview(
            &path,
            &cache,
            RenderLevel::Thumbnail,
            PreviewPriority::Visible,
            AssetKind::Tiff,
            &CancellationToken::default(),
        )
        .unwrap();
        let request =
            |id: &str, priority| request_in_lane(&queue, &app, &path, &cache, id, priority);

        let (replay, first) = request("neighbor", PreviewPriority::Preload);
        let initial = take_loading(&events, replay);
        let Some(WorkerTask::Preview(key, active, position)) =
            queue.work.0.lock().unwrap().start_task()
        else {
            panic!("missing producer");
        };
        assert_eq!(priority_from_position(position), PreviewPriority::Preload);
        let (joined, second) = request("selected", PreviewPriority::Loupe);
        assert_eq!(joined.unwrap().valid_at, initial.valid_at);
        assert!(!queue.library.foreground.is_busy());
        queue.run_preview(&app, key, active, position);
        let protected = queue.library.foreground.is_busy();
        let replies = [first, second].map(|receiver| {
            let reply = receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap();
            assert_eq!(reply.valid_at, initial.valid_at);
            let interim = reply.result.unwrap();
            assert_eq!(interim.satisfaction, Some(MediaSatisfaction::Interim));
            interim.resource.unwrap().resource_id
        });
        assert_eq!(replies[0], replies[1]);
        let full = events
            .try_iter()
            .find_map(|event| match event {
                CoreEvent::ImageProjectionUpdated(p) if p.valid_at == initial.valid_at => p
                    .result
                    .filter(|r| r.satisfaction == Some(MediaSatisfaction::Satisfied)),
                _ => None,
            })
            .expect("one producer must complete the upgrade");
        assert_eq!((full.width, full.height), (8256, 5504));
        let registry = oxy_media::shared_resource_registry();
        registry.release(&replies[0]);
        registry.release(&full.resource.unwrap().resource_id);
        assert!(app.shutdown(Duration::from_secs(3)));
        assert!(protected, "selected upgrade ran as background work");
    }

    #[test]
    fn promoted_full_joins_the_active_producer_and_keeps_both_waiters() {
        let directory = tempfile::tempdir().unwrap();
        let mut queue = thumbnail_queue(directory.path());
        queue.lane = RenderLevel::Full;
        let (app, events) = CoreRuntime::channel();
        let path = directory.path().join("shared.png");
        image::RgbImage::new(8, 4).save(&path).unwrap();
        let cache = directory.path().join("previews");
        let request =
            |id: &str, priority| request_in_lane(&queue, &app, &path, &cache, id, priority);
        let (replay, first) = request("first", PreviewPriority::Nearby);
        let initial = take_loading(&events, replay);
        let Some(WorkerTask::Preview(key, active, position)) =
            queue.work.0.lock().unwrap().start_task()
        else {
            panic!("missing producer")
        };
        let upgrade = || priority_from_position(active.lock().unwrap().media_position(position));
        assert_eq!(upgrade(), PreviewPriority::Nearby);
        let _withdrawn = request("brief", PreviewPriority::Loupe);
        assert_eq!(upgrade(), PreviewPriority::Loupe);
        assert!(queue.cancel_request(
            PreviewIdentity {
                path: path.clone(),
                level: RenderLevel::Full
            },
            "brief"
        ));
        assert_eq!(upgrade(), PreviewPriority::Nearby);
        let (promoted, second) = request("second", PreviewPriority::Loupe);
        assert_eq!(upgrade(), PreviewPriority::Loupe);
        let promoted = promoted.unwrap();
        assert_eq!(promoted.valid_at, initial.valid_at);
        assert_eq!(promoted.state_revision, initial.state_revision);
        assert!(!active.lock().unwrap().cancellation.is_cancelled());
        assert!(queue.work.0.lock().unwrap().start_task().is_none());
        assert!(!queue.library.foreground.is_busy());
        queue.run_preview(&app, key, active, position);
        let protected = queue.library.foreground.is_busy();
        for receiver in [first, second] {
            let reply = receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap();
            assert_eq!(reply.valid_at, initial.valid_at);
            assert_eq!(reply.status, ResourceLoadStatus::Ready);
            if let Some(resource) = reply.result.unwrap().resource {
                oxy_media::shared_resource_registry().release(&resource.resource_id);
            }
        }
        assert!(app.shutdown(Duration::from_secs(3)));
        assert!(protected, "the first Full call ignored the selected waiter");
    }

    #[test]
    fn first_call_ignores_a_withdrawn_full_boost_and_a_visible_preview_join() {
        for (level, priority) in [
            (RenderLevel::Full, PreviewPriority::Loupe),
            (RenderLevel::Preview, PreviewPriority::Visible),
        ] {
            let directory = tempfile::tempdir().unwrap();
            let mut queue = thumbnail_queue(directory.path());
            queue.lane = level;
            let (app, events) = CoreRuntime::channel();
            let path = directory.path().join("shared.png");
            image::RgbImage::new(8, 4).save(&path).unwrap();
            let cache = directory.path().join("previews");
            let request =
                |id: &str, priority| request_in_lane(&queue, &app, &path, &cache, id, priority);
            let (replay, first) = request("first", PreviewPriority::Preload);
            let initial = take_loading(&events, replay);
            let Some(WorkerTask::Preview(key, active, dispatched)) =
                queue.work.0.lock().unwrap().start_task()
            else {
                panic!("missing producer");
            };
            let (replay, second) = request("second", priority);
            assert_eq!(replay.unwrap().valid_at, initial.valid_at);
            if level == RenderLevel::Full {
                assert!(queue.cancel_request(PreviewIdentity { path, level }, "second"));
            }
            queue.run_preview(&app, key, active, dispatched);
            assert!(!queue.library.foreground.is_busy(), "{level:?}");
            let reply = first.try_recv().unwrap().unwrap();
            assert_eq!(reply.valid_at, initial.valid_at);
            if level == RenderLevel::Preview {
                assert_eq!(
                    second.try_recv().unwrap().unwrap().valid_at,
                    initial.valid_at
                );
            }
            if let Some(resource) = reply.result.unwrap().resource {
                oxy_media::shared_resource_registry().release(&resource.resource_id);
            }
            assert!(app.shutdown(Duration::from_secs(3)));
        }
    }

    #[test]
    fn interim_resamples_full_joins_and_withdrawals_since_the_first_call() {
        for withdraw in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let mut queue = thumbnail_queue(directory.path());
            queue.lane = RenderLevel::Full;
            let (app, events) = CoreRuntime::channel();
            let path = directory.path().join("shared.png");
            image::RgbImage::new(8, 4).save(&path).unwrap();
            let cache = directory.path().join("previews");
            let request =
                |id: &str, priority| request_in_lane(&queue, &app, &path, &cache, id, priority);
            let (replay, first) = request("first", PreviewPriority::Preload);
            let initial = take_loading(&events, replay);
            let Some(WorkerTask::Preview(key, active, dispatched)) =
                queue.work.0.lock().unwrap().start_task()
            else {
                panic!("missing producer");
            };
            let sample =
                || priority_from_position(active.lock().unwrap().media_position(dispatched));
            let select = || request("selected", PreviewPriority::Loupe).1;
            let selected = if withdraw {
                let selected = select();
                assert_eq!(sample(), PreviewPriority::Loupe);
                assert!(queue.cancel_request(
                    PreviewIdentity {
                        path,
                        level: RenderLevel::Full
                    },
                    "selected"
                ));
                selected
            } else {
                assert_eq!(sample(), PreviewPriority::Preload);
                select()
            };
            // Use the producer's projection as a marker and drive the same
            // handoff without racing a decoder thread.
            let upgrade = active
                .lock()
                .unwrap()
                .deliver_interim(&Ok(initial), dispatched);
            let reply = first.try_recv().unwrap().unwrap();
            if withdraw {
                assert_eq!(priority_from_position(upgrade), PreviewPriority::Preload);
            } else {
                assert_eq!(priority_from_position(upgrade), PreviewPriority::Loupe);
                assert_eq!(
                    selected.try_recv().unwrap().unwrap().valid_at,
                    reply.valid_at
                );
            }
            let waiters = queue.work.0.lock().unwrap().finish_preview(&key, &active);
            assert!(waiters.iter().all(|waiter| waiter.interim_delivered));
            assert!(app.shutdown(Duration::from_secs(3)));
        }
    }

    #[test]
    fn finishing_a_replaced_decode_preserves_its_successor_and_both_waiters() {
        let directory = tempfile::tempdir().unwrap();
        let queue = thumbnail_queue(directory.path());
        let (app, events) = CoreRuntime::channel();
        let path = directory.path().join("shared.png");
        image::RgbImage::new(8, 4).save(&path).unwrap();
        let request = |id: &str, priority| {
            queue
                .request(
                    &app,
                    PreviewRequest {
                        selection: None,
                        request_id: id.into(),
                        path: path.clone(),
                        preview_dir: directory.path().join("previews"),
                        level: RenderLevel::Thumbnail,
                        priority,
                        rank: 0,
                    },
                )
                .unwrap()
        };

        // Drive the same handoff used by the worker loop without racing a
        // decoder thread. The promoted request has the same key, a new validAt
        // and ownership of both consumer channels.
        let start = || {
            let mut work = queue.work.0.lock().unwrap();
            let Some(WorkerTask::Preview(key, active, position)) = work.start_task() else {
                panic!("expected pending thumbnail");
            };
            assert!(work.pending_keys.is_empty());
            (key, active, position)
        };
        let (replay, nearby) = request("nearby", PreviewPriority::Nearby);
        let initial = take_loading(&events, replay);
        let (old_key, old, _) = start();
        let (replay, selected) = request("selected", PreviewPriority::Loupe);
        let promoted = take_loading(&events, replay);
        let (key, replacement, position) = start();
        assert_eq!(key, old_key);
        assert!(promoted.valid_at > initial.valid_at);
        assert!(old.lock().unwrap().cancellation.is_cancelled());
        {
            let mut work = queue.work.0.lock().unwrap();
            assert!(work.finish_preview(&old_key, &old).is_empty());
            assert!(Arc::ptr_eq(&work.active[&key], &replacement));
        }
        queue.run_preview(&app, key, replacement, position);
        for receiver in [nearby, selected] {
            let reply = receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap();
            assert_eq!(reply.status, ResourceLoadStatus::Ready);
            assert_eq!(reply.valid_at, promoted.valid_at);
        }
        let (cached, _) = request("cached", PreviewPriority::Visible);
        let cached = cached.unwrap();
        assert_eq!(cached.valid_at, promoted.valid_at);
        assert_eq!(cached.status, ResourceLoadStatus::Ready);
        let resource = cached.result.unwrap().resource.unwrap();
        oxy_media::shared_resource_registry().release(&resource.resource_id);
        let snapshot = queue.debug_snapshot().unwrap();
        assert!(snapshot.active.is_empty() && snapshot.pending.is_empty());
        assert!(app.shutdown(Duration::from_secs(3)));
    }
}
