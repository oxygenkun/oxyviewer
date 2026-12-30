use super::*;
use crate::browse::types::DirectorySearchStatus;
use crate::library::{INDEX_WRITE_BATCH_SIZE, repo::index::forget_directory_completion};
use std::{
    fs,
    time::{Duration, Instant},
};
use tempfile::tempdir;

fn manual_queue(roots: &[&Path]) -> LibraryIndexQueue {
    let library = Arc::new(Library::in_memory().unwrap());
    for root in roots {
        library.add_root(root).unwrap();
    }
    let queue = LibraryIndexQueue::new(library, Arc::new(FsCatalog::default()));
    queue.work.lock().running = true;
    queue
}

fn committed_assets(queue: &LibraryIndexQueue, scan_id: i64) -> usize {
    queue
        .library
        .write()
        .query_row(
            "SELECT COUNT(*) FROM indexed_assets WHERE scan_id=?1",
            [scan_id],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn inserts_discovery_between_commits_without_reenumerating_the_interrupted_directory() {
    let temp = tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let first = base.join("first");
    let second = base.join("second");
    fs::create_dir(&first).unwrap();
    fs::create_dir_all(second.join("needle")).unwrap();
    fs::write(second.join("needle/target.jpg"), b"target").unwrap();
    let count = INDEX_WRITE_BATCH_SIZE * 3 + 1;
    for n in 0..count {
        fs::write(first.join(format!("{n}.jpg")), b"photo").unwrap();
    }
    let queue = manual_queue(&[&first, &second]);
    let (app, events) = CoreRuntime::channel();
    let mut worker = Worker {
        queue: &queue,
        app: &app,
        plans: HashMap::new(),
    };
    queue.schedule(app.clone(), first.clone());
    assert_eq!(queue.asset_search_state(&first), (None, true));
    worker.run_turn(queue.next().unwrap());
    let (Some(scan_id), true) = queue.asset_search_state(&first) else {
        panic!("missing resumable asset plan");
    };
    assert!(
        matches!(events.try_recv(), Ok(CoreEvent::LibraryDirectoriesIndexed(update)) if update.root_path == first)
    );

    // Inject a new root after a real SQLite slice has released the writer.
    let turn = queue.next().unwrap();
    let mut plan = worker.plans.remove(&first).unwrap();
    let gate = queue.library.index_gate.lock();
    let mut interrupted = false;
    let checkpoint = || {
        if interrupted {
            return false;
        }
        let committed = committed_assets(&queue, scan_id);
        if committed == 0 {
            return false;
        }
        assert!(committed < count);
        interrupted = true;
        // The remaining summaries have already been read. A restart would
        // now see different files, so the final count proves resumption.
        fs::write(first.join("arrived-late.jpg"), b"late").unwrap();
        queue.schedule(app.clone(), second.clone());
        assert!(worker.checkpoint(&gate));
        assert!(
            matches!(events.try_recv(), Ok(CoreEvent::LibraryDirectoriesIndexed(update)) if update.root_path == second)
        );
        assert_eq!(
            queue.search(&second, "needle").unwrap().status,
            DirectorySearchStatus::Complete
        );
        assert!(queue.asset_search_state(&second).0.is_some());
        assert_eq!(queue.asset_search_state(&first), (Some(scan_id), true));
        assert!(
            queue
                .library
                .completed_index_stats(&first)
                .unwrap()
                .is_none()
        );
        assert!(queue.library.index_gate.try_lock().is_none());
        true
    };
    let step = queue
        .library
        .index_asset_directory(
            &gate,
            &mut plan,
            |progress| queue.update_progress(progress),
            checkpoint,
            &|| false,
        )
        .unwrap();
    assert!(interrupted);
    assert!(matches!(step, AssetStep::More));
    assert!(plan.has_buffered_directory());
    worker.finish(turn, Ok(Outcome::Ready(plan)));
    drop(gate);
    while let Some(turn) = queue.next() {
        worker.run_turn(turn);
    }
    let completed = events
        .try_iter()
        .filter_map(|event| match event {
            CoreEvent::LibraryIndexed(update) => Some(update.root_path),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(queue.asset_search_state(&first), (None, false));
    assert_eq!(
        queue
            .library
            .completed_index_stats(&first)
            .unwrap()
            .unwrap()
            .asset_count,
        count
    );
    assert_eq!(
        queue
            .library
            .completed_index_stats(&second)
            .unwrap()
            .unwrap()
            .asset_count,
        1
    );
    assert_eq!(completed, [second, first]);
}

#[test]
fn directory_turns_rotate_even_when_another_root_fails() {
    let temp = tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let first = base.join("first");
    let second = base.join("second");
    let missing = base.join("missing");
    fs::create_dir_all(first.join("nested/deeper")).unwrap();
    fs::create_dir(&second).unwrap();
    fs::create_dir(&missing).unwrap();
    let queue = manual_queue(&[&first, &second, &missing]);
    let (app, events) = CoreRuntime::channel();
    fs::remove_dir(&missing).unwrap();
    for root in [&first, &second, &missing] {
        queue.schedule(app.clone(), root.clone());
        queue.schedule(app.clone(), root.clone());
    }
    queue.run(&app);
    let observed = events
        .try_iter()
        .map(|event| match event {
            CoreEvent::LibraryDirectoriesIndexed(update) => ("directories", update.root_path),
            CoreEvent::LibraryIndexed(update) => ("assets", update.root_path),
            CoreEvent::LibraryDirectoryIndexFailed(update) => ("failure", update.root_path),
            other => panic!("unexpected event {other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(
        queue.search(&missing, "any").unwrap().status,
        DirectorySearchStatus::Failed
    );
    assert_eq!(
        observed,
        [
            ("directories", first.clone()),
            ("directories", second.clone()),
            ("failure", missing),
            ("assets", second),
            ("assets", first),
        ]
    );
    assert!(!queue.work.lock().running);
}

#[test]
fn migration_between_turns_discards_the_stale_asset_plan() {
    let temp = tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("A");
    let second = base.join("B");
    fill_directory(&root, INDEX_WRITE_BATCH_SIZE + 1);
    fs::create_dir(&second).unwrap();
    let queue = manual_queue(&[&root, &second]);
    let (app, events) = CoreRuntime::channel();
    let mut worker = Worker {
        queue: &queue,
        app: &app,
        plans: HashMap::new(),
    };
    queue.schedule(app.clone(), root.clone());
    queue.schedule(app.clone(), second);
    // Discover A, write its first slice, then finish the small root.
    for _ in 0..3 {
        worker.run_turn(queue.next().unwrap());
    }
    assert!(worker.plans[&root].has_buffered_directory());
    let before = queue.asset_search_state(&root).0.unwrap();
    {
        let _cutover = queue.library.index_gate.lock();
        forget_directory_completion(&queue.library.write(), &root).unwrap();
        fs::create_dir(root.join("moved")).unwrap();
        fs::rename(root.join("00000.jpg"), root.join("moved/photo.jpg")).unwrap();
        queue.files.invalidate_directory(&root);
    }
    // The migration's own enqueue can coalesce with an earlier plan.
    queue.schedule(app.clone(), root.clone());
    worker.run_turn(queue.next().unwrap());
    assert_eq!(queue.asset_search_state(&root), (None, true));
    worker.run_turn(queue.next().unwrap());
    assert_ne!(queue.asset_search_state(&root).0.unwrap(), before);
    while let Some(turn) = queue.next() {
        worker.run_turn(turn);
    }
    assert_eq!(queue.search(&root, "moved").unwrap().matches.len(), 1);
    let moved = queue
        .library
        .list_assets(&root, &root.join("moved"), &Default::default(), 0)
        .unwrap()
        .unwrap();
    assert_eq!(moved.total, 1);
    assert_eq!(moved.items[0].name, "photo.jpg");
    assert_eq!(
        events
            .try_iter()
            .filter(|e| matches!(e, CoreEvent::LibraryIndexed(update) if update.root_path == root && update.asset_count == INDEX_WRITE_BATCH_SIZE + 1))
            .count(),
        1
    );
}

#[test]
fn refreshed_ready_plan_cannot_republish_an_old_completion() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let queue = manual_queue(&[&root]);
    let (app, events) = CoreRuntime::channel();
    let mut worker = Worker {
        queue: &queue,
        app: &app,
        plans: HashMap::new(),
    };
    queue.schedule(app.clone(), root.clone());
    worker.run_turn(queue.next().unwrap());
    let old = queue.asset_search_state(&root).0.unwrap();
    for _ in 0..3 {
        queue.refresh(app.clone(), &root).unwrap();
    }
    assert_eq!(queue.asset_search_state(&root), (None, true));
    let stale = queue.next().unwrap();
    assert!(stale.token.load(Ordering::Acquire));
    worker.run_turn(stale);
    assert!(
        queue
            .library
            .completed_index_stats(&root)
            .unwrap()
            .is_none()
    );
    worker.run_turn(queue.next().unwrap());
    assert_ne!(queue.asset_search_state(&root).0.unwrap(), old);
    while let Some(turn) = queue.next() {
        worker.run_turn(turn);
    }
    assert_eq!(
        events
            .try_iter()
            .filter(|e| matches!(e, CoreEvent::LibraryIndexed(_)))
            .count(),
        1
    );
}

#[test]
fn shutdown_can_stop_an_index_worker_waiting_for_cutover() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let queue = manual_queue(&[&root]);
    queue.work.lock().running = false;
    let (app, events) = CoreRuntime::channel();
    let _cutover = queue.library.index_gate.lock();
    queue.schedule(app.clone(), root.clone());
    assert!(app.shutdown(Duration::from_secs(2)));
    assert!(!queue.work.lock().running);
    assert!(matches!(events.try_recv(), Ok(CoreEvent::Shutdown)));
    assert!(events.try_recv().is_err());
    assert_eq!(queue.asset_search_state(&root), (None, false));
}

fn fill_directory(root: &Path, count: usize) {
    fs::create_dir_all(root).unwrap();
    for index in 0..count {
        fs::File::create(root.join(format!("{index:05}.jpg"))).unwrap();
    }
}

// Turn a regression that waits forever on validation into a bounded failure.
fn run_before_validation(worker: &mut Worker<'_>, turn: Turn) {
    let token = Arc::clone(&turn.token);
    let observed = Arc::clone(&token);
    std::thread::scope(|scope| {
        let (done, wait) = std::sync::mpsc::channel();
        scope.spawn(move || {
            if wait.recv_timeout(Duration::from_secs(2)).is_err() {
                token.store(true, Ordering::Release);
            }
        });
        worker.run_turn(turn);
        let _ = done.send(());
    });
    assert!(
        !observed.load(Ordering::Acquire),
        "blocked on a provisional listing"
    );
}

#[test]
fn provisional_page_allows_index_progress_during_continuous_browsing() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    fill_directory(&root, 2);
    let queue = manual_queue(&[&root]);
    let app = CoreRuntime::default();
    let mut worker = Worker {
        queue: &queue,
        app: &app,
        plans: HashMap::new(),
    };
    let snapshots = &queue.library.snapshots;
    let names = snapshots.test_name_listing(&root);
    queue.schedule(app.clone(), root.clone());
    worker.run_turn(queue.next().unwrap());
    let scan = queue.asset_search_state(&root).0.unwrap();
    std::thread::scope(|scope| {
        // The ordinary completion worker starts before an index needs the
        // listing. A failed assertion must release the foreground guard.
        let _foreground = queue.library.foreground.enter_continuation();
        let completion = scope.spawn(|| snapshots.complete_test_listing(&root, &names));
        let turn = queue.next().unwrap();
        run_before_validation(&mut worker, turn);
        assert!(queue.library.index_gate.try_lock().is_some());
        assert_eq!(committed_assets(&queue, scan), 0);
        let resumed = queue.next().unwrap();
        assert!(resumed.deferred);
        // Stop at the same boundary as Worker::run_turn so the file below
        // can arrive between validation and the next index admission.
        let started = Instant::now();
        worker.plans[&root].wait_for_resume(|| started.elapsed() >= Duration::from_secs(2));
        assert!(
            snapshots.pending_listing(&root, &root).is_none(),
            "index could not resume without a foreground filter or an idle gap"
        );
        completion.join().unwrap();
        assert!(started.elapsed() >= crate::jobs::ForegroundGate::QUIET_PERIOD);
        // The index must reuse the completed snapshot, not scan again.
        fs::write(root.join("late.jpg"), b"late").unwrap();
        worker.run_turn(resumed);
        assert_eq!(committed_assets(&queue, scan), 2);
    });
    while let Some(turn) = queue.next() {
        worker.run_turn(turn);
    }
    assert_eq!(committed_assets(&queue, scan), 2);
}

#[test]
fn provisional_page_leaves_the_worker_and_migration_gate_available_to_another_root() {
    let temp = tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let first = base.join("first");
    let second = base.join("second");
    fill_directory(&first, 2);
    fill_directory(&second, 1);
    let queue = manual_queue(&[&first, &second]);
    let (app, events) = CoreRuntime::channel();
    let mut worker = Worker {
        queue: &queue,
        app: &app,
        plans: HashMap::new(),
    };
    let snapshots = &queue.library.snapshots;
    let names = snapshots.test_name_listing(&first);
    snapshots.test_name_listing(&second);
    queue.schedule(app.clone(), first.clone());
    worker.run_turn(queue.next().unwrap());
    let scan = queue.asset_search_state(&first).0.unwrap();
    assert!(matches!(
        events.try_recv(),
        Ok(CoreEvent::LibraryDirectoriesIndexed(_))
    ));

    // A stalled validation cannot occupy the worker inside the cutover lock.
    let foreground = queue.library.foreground.enter_continuation();
    let turn = queue.next().unwrap();
    run_before_validation(&mut worker, turn);
    assert_eq!(queue.asset_search_state(&first), (Some(scan), true));
    let waiting = queue.next().unwrap();
    assert!(waiting.deferred);
    let gate = queue.library.index_gate.try_lock().unwrap();
    queue.schedule(app.clone(), second.clone());
    drop(gate);
    worker.run_turn(waiting);
    let discover = queue.next().unwrap();
    assert_eq!(discover.root, second);
    worker.run_turn(discover);
    assert!(
        matches!(events.try_recv(), Ok(CoreEvent::LibraryDirectoriesIndexed(update)) if update.root_path == second)
    );
    let second_scan = queue.asset_search_state(&second).0.unwrap();
    run_before_validation(&mut worker, queue.next().unwrap());

    // Both roots are parked. Completing the other listing after selection
    // must also release the waiter, even without another enqueue.
    let waiting = queue.next().unwrap();
    assert!(waiting.deferred && waiting.root == first);
    snapshots
        .browse_directory(&second, &second, |_| {})
        .unwrap();
    run_before_validation(&mut worker, waiting);
    assert_eq!(queue.asset_search_state(&first), (Some(scan), true));
    let resumed = queue.next().unwrap();
    assert!(resumed.root == second && !resumed.deferred);
    worker.run_turn(resumed);
    assert_eq!(committed_assets(&queue, second_scan), 1);
    assert_eq!(committed_assets(&queue, scan), 0);

    let full = snapshots.browse_directory(&first, &first, |_| {}).unwrap();
    assert_eq!(full.revision, names.revision);
    fs::write(first.join("late.jpg"), b"late").unwrap();
    let resumed = queue.next().unwrap();
    assert!(resumed.root == first && !resumed.deferred);
    worker.run_turn(resumed);
    assert_eq!(committed_assets(&queue, scan), 2);
    drop(foreground);
    while let Some(turn) = queue.next() {
        worker.run_turn(turn);
    }
    assert_eq!(committed_assets(&queue, scan), 2);
    assert_eq!(
        events
            .try_iter()
            .filter(|e| matches!(e, CoreEvent::LibraryIndexed(_)))
            .count(),
        2
    );
}

#[test]
fn new_root_yields_then_indexes_during_continuous_browsing() {
    let temp = tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let root = base.join("first");
    let second = base.join("second");
    // One foreground wait per entry would take over 19 seconds.
    fill_directory(&root.join("child"), 64);
    fill_directory(&second, 3);
    let queue = manual_queue(&[&root, &second]);
    let (app, events) = CoreRuntime::channel();
    queue.schedule(app.clone(), root.clone());
    std::thread::scope(|scope| {
        let foreground = queue.library.foreground.enter_continuation();
        let started = Instant::now();
        scope.spawn(|| queue.run(&app));
        let directories = events.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(started.elapsed() >= crate::jobs::ForegroundGate::QUIET_PERIOD);
        assert!(
            matches!(directories, CoreEvent::LibraryDirectoriesIndexed(update)
            if update.root_path == root && update.directory_count == 1)
        );
        let scan_id = queue.asset_search_state(&root).0.unwrap();
        while committed_assets(&queue, scan_id) < 64 {
            assert!(started.elapsed() < Duration::from_secs(3));
            std::thread::sleep(Duration::from_millis(5));
        }
        // Publishing the final generation includes unbounded old-row cleanup.
        assert!(
            queue
                .library
                .completed_index_stats(&root)
                .unwrap()
                .is_none()
        );
        assert!(events.try_recv().is_err());

        // A new root arrives only after the first has committed its final
        // slice. Waiting for idle must leave both cutover and discovery free.
        let gate = queue
            .library
            .index_gate
            .try_lock_for(Duration::from_secs(1))
            .unwrap();
        fs::File::create(root.join("child/arrived-late.jpg")).unwrap();
        queue.schedule(app.clone(), second.clone());
        drop(gate);
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)),
            Ok(CoreEvent::LibraryDirectoriesIndexed(update)) if update.root_path == second
        ));
        let second_scan = queue.asset_search_state(&second).0.unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while committed_assets(&queue, second_scan) < 3 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let _gate = queue
            .library
            .index_gate
            .try_lock_for(Duration::from_secs(1))
            .unwrap();
        assert_eq!(queue.asset_search_state(&root), (Some(scan_id), true));
        assert!(
            queue
                .library
                .completed_index_stats(&second)
                .unwrap()
                .is_none()
        );
        assert!(events.try_recv().is_err());
        drop(foreground);
    });
    let mut completed = events
        .try_iter()
        .map(|event| match event {
            CoreEvent::LibraryIndexed(update) => (update.root_path, update.asset_count),
            other => panic!("unexpected event {other:?}"),
        })
        .collect::<Vec<_>>();
    completed.sort();
    assert_eq!(completed, [(root, 64), (second, 3)]);
}

fn defer_final_commit<'a>(worker: &mut Worker<'a>, turn: Turn) -> crate::jobs::ForegroundGuard<'a> {
    let queue = worker.queue;
    let mut plan = worker.plans.remove(&turn.root).unwrap();
    let gate = queue.library.index_gate.lock();
    // Inject foreground activity exactly after the final asset commit.
    let mut foreground = None;
    let deadline = Instant::now() + Duration::from_secs(2);
    let step = queue
        .library
        .index_asset_directory(
            &gate,
            &mut plan,
            |progress| {
                if progress.pending_directory_count == 0 {
                    foreground = Some(queue.library.foreground.enter_continuation());
                }
                queue.update_progress(progress);
            },
            || worker.checkpoint(&gate),
            &|| Instant::now() >= deadline,
        )
        .unwrap();
    assert!(matches!(step, AssetStep::More));
    assert!(!plan.has_buffered_directory());
    worker.finish(turn, Ok(Outcome::Ready(plan)));
    foreground.unwrap()
}

#[test]
fn migration_restarts_a_deferred_ancestor_while_another_root_waits_for_idle() {
    let temp = tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let [a, b, destination] = ["A", "B", "C"].map(|name| base.join(name));
    let source = b.join("moved");
    fill_directory(&a, 1);
    fill_directory(&source, 1);
    let queue = manual_queue(&[&a, &b]);
    let (app, events) = CoreRuntime::channel();
    let mut worker = Worker {
        queue: &queue,
        app: &app,
        plans: HashMap::new(),
    };
    queue.schedule(app.clone(), a.clone());
    queue.schedule(app.clone(), b.clone());
    worker.run_turn(queue.next().unwrap());
    // A's first checkpoint discovers B. Complete both listings and park
    // them in order, with A active and B waiting behind it.
    drop(defer_final_commit(&mut worker, queue.next().unwrap()));
    worker.run_turn(queue.next().unwrap());
    let busy = queue.library.foreground.enter_continuation();
    let child = queue.next().unwrap();
    assert_eq!(child.root, b);
    drop(busy);
    let foreground = defer_final_commit(&mut worker, child);
    let old_scan = queue.asset_search_state(&b).0.unwrap();
    let waiting = queue.next().unwrap();
    assert!(waiting.deferred && waiting.root == a);

    // Repeat the index portion of folder_migration::commit.
    {
        let _cutover = queue.library.index_gate.lock();
        fs::rename(&source, &destination).unwrap();
        let mut db = queue.library.write();
        let tx = db.transaction().unwrap();
        crate::library::repo::insert_root(&tx, &destination.to_string_lossy()).unwrap();
        crate::library::repo::index::invalidate_subtree(&tx, &b, &source).unwrap();
        tx.commit().unwrap();
    }
    queue.files.invalidate_directory(&b);
    queue.schedule_after_migration(app.clone(), b.clone(), &destination);
    queue.schedule_after_migration(app.clone(), destination.clone(), &destination);
    queue.schedule(app.clone(), b.clone());
    assert_eq!(queue.asset_search_state(&b), (None, true));
    assert_eq!(queue.work.lock().pending.len(), 2);
    worker.run_turn(waiting);
    let cancelled = queue.next().unwrap();
    assert!(cancelled.root == b && cancelled.token.load(Ordering::Acquire));
    worker.run_turn(cancelled);
    let restart = queue.next().unwrap();
    assert!(restart.root == b && !restart.deferred);
    worker.run_turn(restart);
    assert_ne!(queue.asset_search_state(&b).0.unwrap(), old_scan);
    assert!(queue.search(&b, "moved").unwrap().matches.is_empty());

    drop(foreground);
    while let Some(turn) = queue.next() {
        worker.run_turn(turn);
    }
    let mut completed = events
        .try_iter()
        .filter_map(|event| match event {
            CoreEvent::LibraryIndexed(update) => Some((update.root_path, update.asset_count)),
            _ => None,
        })
        .collect::<Vec<_>>();
    completed.sort();
    assert_eq!(completed, [(a, 1), (b, 0), (destination, 1)]);
}

#[test]
fn deferred_completion_rechecks_migration_and_refresh_before_cleanup() {
    for refresh in [false, true] {
        let temp = tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fill_directory(&root, 1);
        let queue = manual_queue(&[&root]);
        let (app, events) = CoreRuntime::channel();
        let mut worker = Worker {
            queue: &queue,
            app: &app,
            plans: HashMap::new(),
        };
        queue.schedule(app.clone(), root.clone());
        worker.run_turn(queue.next().unwrap());
        let foreground = defer_final_commit(&mut worker, queue.next().unwrap());
        let waiting = queue.next().unwrap();
        assert!(waiting.deferred);
        fs::File::create(root.join("new.jpg")).unwrap();
        if refresh {
            queue.refresh(app.clone(), &root).unwrap();
            assert!(waiting.token.load(Ordering::Acquire));
            worker.run_turn(waiting);
            drop(foreground);
        } else {
            {
                let _cutover = queue.library.index_gate.lock();
                forget_directory_completion(&queue.library.write(), &root).unwrap();
            }
            drop(foreground);
            worker.run_turn(waiting);
        }
        assert_eq!(queue.asset_search_state(&root), (None, true));
        assert!(
            queue
                .library
                .completed_index_stats(&root)
                .unwrap()
                .is_none()
        );
        while let Some(turn) = queue.next() {
            worker.run_turn(turn);
        }
        let counts = events
            .try_iter()
            .filter_map(|event| match event {
                CoreEvent::LibraryIndexed(update) => Some(update.asset_count),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(counts, [2]);
    }
}

#[test]
fn single_root_yields_to_foreground_between_commits() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let count = INDEX_WRITE_BATCH_SIZE * 2 + 1;
    fill_directory(&root, count);
    let queue = manual_queue(&[&root]);
    let (app, events) = CoreRuntime::channel();
    let mut worker = Worker {
        queue: &queue,
        app: &app,
        plans: HashMap::new(),
    };
    queue.schedule(app.clone(), root.clone());
    worker.run_turn(queue.next().unwrap());
    let turn = queue.next().unwrap();
    let mut plan = worker.plans.remove(&root).unwrap();
    let scan_id = plan.progress().scan_id;
    let gate = queue.library.index_gate.lock();
    let mut foreground = None;
    let step = queue
        .library
        .index_asset_directory(
            &gate,
            &mut plan,
            |progress| queue.update_progress(progress),
            || {
                if foreground.is_none() && committed_assets(&queue, scan_id) > 0 {
                    foreground = Some(queue.library.foreground.enter_continuation());
                }
                false
            },
            &|| false,
        )
        .unwrap();
    assert!(matches!(step, AssetStep::More));
    assert!(plan.has_buffered_directory());
    let written = plan.progress().asset_count;
    assert!((1..=INDEX_WRITE_BATCH_SIZE).contains(&written));
    assert_eq!(committed_assets(&queue, scan_id), written);
    // A held foreground guard must not permanently pin the same prefix.
    // The deadline cancels a broken implementation rather than hanging CI.
    fs::File::create(root.join("arrived-late.jpg")).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let step = queue
        .library
        .index_asset_directory(
            &gate,
            &mut plan,
            |progress| queue.update_progress(progress),
            || panic!("do not start another root under foreground pressure"),
            &|| std::time::Instant::now() >= deadline,
        )
        .unwrap();
    assert!(matches!(step, AssetStep::More));
    assert!(plan.has_buffered_directory());
    let resumed = plan.progress().asset_count;
    assert!((1..=INDEX_WRITE_BATCH_SIZE).contains(&(resumed - written)));
    assert_eq!(committed_assets(&queue, scan_id), resumed);
    worker.finish(turn, Ok(Outcome::Ready(plan)));
    drop(gate);
    drop(foreground);

    // Resume the original listing without pulling in a later arrival.
    worker.run_turn(queue.next().unwrap());
    assert!(queue.next().is_none());
    assert_eq!(committed_assets(&queue, scan_id), count);
    assert!(events.try_iter().any(|event| {
        matches!(event, CoreEvent::LibraryIndexed(update) if update.asset_count == count)
    }));
}

#[test]
fn new_root_gets_a_turn_between_buffered_writes_during_continuous_browsing() {
    let temp = tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let [first, second, third] = ["A", "B", "C"].map(|name| base.join(name));
    let count = INDEX_WRITE_BATCH_SIZE * 2 + 1;
    fill_directory(&first, count);
    fill_directory(&second, 1);
    fill_directory(&third, 1);
    let queue = manual_queue(&[&first, &second, &third]);
    let (app, events) = CoreRuntime::channel();
    let mut worker = Worker {
        queue: &queue,
        app: &app,
        plans: HashMap::new(),
    };
    queue.schedule(app.clone(), first.clone());
    let foreground = queue.library.foreground.enter_continuation();
    worker.run_turn(queue.next().unwrap());
    worker.run_turn(queue.next().unwrap());
    assert!(matches!(
        events.try_recv(),
        Ok(CoreEvent::LibraryDirectoriesIndexed(update)) if update.root_path == first
    ));
    let scan_id = queue.asset_search_state(&first).0.unwrap();
    let written = committed_assets(&queue, scan_id);
    assert!((1..=INDEX_WRITE_BATCH_SIZE).contains(&written));
    assert!(worker.plans[&first].has_buffered_directory());
    fs::File::create(first.join("arrived-late.jpg")).unwrap();

    // Two arrivals after the first commit. Discover one in its own turn,
    // with the normal foreground admission, then resume the original scan.
    queue.schedule(app.clone(), second.clone());
    queue.schedule(app.clone(), third.clone());
    let discovery = queue.next().unwrap();
    assert_eq!(discovery.root, second);
    let started = Instant::now();
    worker.run_turn(discovery);
    assert!(started.elapsed() >= crate::jobs::ForegroundGate::QUIET_PERIOD);
    assert!(matches!(
        events.try_recv(),
        Ok(CoreEvent::LibraryDirectoriesIndexed(update)) if update.root_path == second
    ));
    assert_eq!(committed_assets(&queue, scan_id), written);
    let resume = queue.next().unwrap();
    assert_eq!(resume.root, first);
    worker.run_turn(resume);
    let resumed = committed_assets(&queue, scan_id);
    assert!((1..=INDEX_WRITE_BATCH_SIZE).contains(&(resumed - written)));
    assert_eq!(queue.asset_search_state(&first), (Some(scan_id), true));
    assert!(events.try_recv().is_err());
    drop(foreground);

    // Idle selection still resumes ready writers in FIFO order before C.
    let next = queue.next().unwrap();
    assert!(next.assets && next.root == second);
    worker.run_turn(next);
    while let Some(turn) = queue.next() {
        worker.run_turn(turn);
    }
    let mut completed = events
        .try_iter()
        .filter_map(|event| match event {
            CoreEvent::LibraryIndexed(update) => Some((update.root_path, update.asset_count)),
            _ => None,
        })
        .collect::<Vec<_>>();
    completed.sort();
    assert_eq!(completed, [(first, count), (second, 1), (third, 1)]);
}

#[test]
fn discovery_turns_are_bounded_even_after_cancellation_or_failure() {
    let temp = tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let [a, b, c, missing] = ["A", "B", "C", "missing"].map(|name| base.join(name));
    fill_directory(&a, INDEX_WRITE_BATCH_SIZE * 2 + 1);
    fill_directory(&b, INDEX_WRITE_BATCH_SIZE + 1);
    fs::create_dir(&c).unwrap();
    fs::create_dir(&missing).unwrap();
    let parked = ["X", "Y"].map(|name| base.join(name));
    for root in &parked {
        fill_directory(root, 1);
    }
    let queue = manual_queue(&[&a, &b, &c, &missing, &parked[0], &parked[1]]);
    fs::remove_dir(&missing).unwrap();
    let (app, _events) = CoreRuntime::channel();
    let mut worker = Worker {
        queue: &queue,
        app: &app,
        plans: HashMap::new(),
    };
    // Hold foreground pressure only at the actual scheduling decision.
    let next_busy = || {
        let _foreground = queue.library.foreground.enter_continuation();
        queue.next().unwrap()
    };
    // Final cleanup cannot run until idle. These roots must not consume
    // either listing slot or the extra turn for a pending discovery.
    for root in &parked {
        queue.schedule(app.clone(), root.clone());
        worker.run_turn(next_busy());
        drop(defer_final_commit(&mut worker, next_busy()));
    }
    queue.schedule(app.clone(), a.clone());
    queue.schedule(app.clone(), b.clone());
    worker.run_turn(next_busy());
    worker.run_turn(next_busy());
    assert!(worker.plans[&a].has_buffered_directory());

    queue.schedule(app.clone(), c.clone());
    queue.schedule(app.clone(), missing.clone());
    let cancelled = next_busy();
    assert_eq!(cancelled.root, c);
    queue.forget(&c);
    worker.run_turn(cancelled);
    let resume = next_busy();
    assert!(resume.assets && resume.root == b);
    queue.forget(&missing);
    // An unregistered root exits discovery before any foreground wait.
    let d = base.join("D");
    queue.schedule(app.clone(), d.clone());
    {
        let gate = queue.library.index_gate.lock();
        let _foreground = queue.library.foreground.enter_continuation();
        assert!(worker.checkpoint(&gate));
        assert!(queue.work.lock().pending.is_empty());
    }
    worker.run_turn(resume);
    assert!(worker.plans[&b].has_buffered_directory());

    queue.schedule(app.clone(), missing.clone());
    queue.schedule(app.clone(), c);
    let failed = next_busy();
    assert_eq!(failed.root, missing);
    worker.run_turn(failed);
    assert!(queue.work.lock().failures.contains_key(&missing));
    let resume = next_busy();
    assert!(resume.assets && resume.root == a);
    // A's idle checkpoint discovers C. Both listing slots are occupied
    // and a third plan is waiting, so D must stay in the pending queue.
    worker.run_turn(resume);
    assert_eq!(worker.plans.len(), parked.len() + 3);
    queue.schedule(app.clone(), d.clone());
    assert_eq!(next_busy().root, b);
    assert_eq!(queue.work.lock().pending.front(), Some(&d));
    let gate = queue.library.index_gate.lock();
    let _foreground = queue.library.foreground.enter_continuation();
    assert!(worker.checkpoint(&gate));
    assert_eq!(queue.work.lock().pending.front(), Some(&d));
}

#[test]
fn single_root_writes_every_slice_in_one_turn() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let count = INDEX_WRITE_BATCH_SIZE * 2 + 1;
    fill_directory(&root, count);
    let queue = manual_queue(&[&root]);
    let (app, _) = CoreRuntime::channel();
    let mut worker = Worker {
        queue: &queue,
        app: &app,
        plans: HashMap::new(),
    };
    queue.schedule(app.clone(), root.clone());
    worker.run_turn(queue.next().unwrap());
    worker.run_turn(queue.next().unwrap());
    assert!(queue.next().is_none());
    assert!(worker.plans.is_empty());
    assert_eq!(
        queue
            .library
            .completed_index_stats(&root)
            .unwrap()
            .unwrap()
            .asset_count,
        count
    );
}

#[test]
fn large_roots_alternate_commits_and_a_third_waits_for_a_free_slot() {
    let temp = tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let roots = ["A", "B", "C"].map(|name| base.join(name));
    let count = INDEX_WRITE_BATCH_SIZE * 3 + 1;
    for root in &roots {
        fill_directory(root, count);
    }
    let queue = manual_queue(&[&roots[0], &roots[1], &roots[2]]);
    let (app, events) = CoreRuntime::channel();
    let mut worker = Worker {
        queue: &queue,
        app: &app,
        plans: HashMap::new(),
    };
    for root in &roots {
        queue.schedule(app.clone(), root.clone());
    }
    worker.run_turn(queue.next().unwrap());
    let mut turns = Vec::new();
    while let Some(turn) = queue.next() {
        let root = turn.root.clone();
        let previous = worker.plans[&root].progress().asset_count;
        worker.run_turn(turn);
        turns.push(root.clone());
        assert!(
            worker
                .plans
                .values()
                .filter(|plan| plan.has_buffered_directory())
                .count()
                <= 2
        );
        if let Some(plan) = worker.plans.get(&root) {
            let written = plan.progress().asset_count - previous;
            assert!((1..=INDEX_WRITE_BATCH_SIZE).contains(&written));
        }
    }
    for (index, root) in turns.iter().take(6).enumerate() {
        assert_eq!(root, &roots[index % 2]);
    }
    assert!(turns.len() >= 7);
    let mut completed = events
        .try_iter()
        .filter_map(|event| match event {
            CoreEvent::LibraryIndexed(update) => {
                assert_eq!(update.asset_count, count);
                Some(update.root_path)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    completed.sort();
    assert_eq!(completed, roots);
}

#[test]
fn refresh_replaces_a_partially_written_plan_while_the_other_root_continues() {
    let temp = tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let a = base.join("A");
    let b = base.join("B");
    let count = INDEX_WRITE_BATCH_SIZE * 2 + 1;
    fill_directory(&a, count);
    fill_directory(&b, count);
    let queue = manual_queue(&[&a, &b]);
    let (app, events) = CoreRuntime::channel();
    let mut worker = Worker {
        queue: &queue,
        app: &app,
        plans: HashMap::new(),
    };
    queue.schedule(app.clone(), a.clone());
    queue.schedule(app.clone(), b.clone());
    for _ in 0..3 {
        worker.run_turn(queue.next().unwrap());
    }
    assert!(worker.plans[&a].has_buffered_directory());
    assert!(worker.plans[&b].has_buffered_directory());
    let a_scan = queue.asset_search_state(&a).0.unwrap();
    let b_scan = queue.asset_search_state(&b).0.unwrap();
    fs::write(a.join("after-refresh.jpg"), b"late").unwrap();
    fs::write(b.join("other-late.jpg"), b"late").unwrap();
    queue.refresh(app.clone(), &a).unwrap();
    assert_eq!(queue.asset_search_state(&a), (None, true));
    assert_eq!(queue.asset_search_state(&b), (Some(b_scan), true));
    let mut saw_new_plan = false;
    while let Some(turn) = queue.next() {
        worker.run_turn(turn);
        if let Some(scan) = queue.asset_search_state(&a).0 {
            assert_ne!(scan, a_scan);
            saw_new_plan = true;
        }
        if let Some(scan) = queue.asset_search_state(&b).0 {
            assert_eq!(scan, b_scan);
        }
    }
    assert!(saw_new_plan);
    assert_eq!(
        queue
            .library
            .completed_index_stats(&a)
            .unwrap()
            .unwrap()
            .asset_count,
        count + 1
    );
    assert_eq!(
        queue
            .library
            .completed_index_stats(&b)
            .unwrap()
            .unwrap()
            .asset_count,
        count
    );
    assert_eq!(
        events
            .try_iter()
            .filter(|e| matches!(e, CoreEvent::LibraryIndexed(_)))
            .count(),
        2
    );
}
