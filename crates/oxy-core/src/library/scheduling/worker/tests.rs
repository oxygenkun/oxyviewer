use super::*;
use crate::browse::types::DirectorySearchStatus;
use crate::library::{INDEX_WRITE_BATCH_SIZE, repo::index::forget_directory_completion};
use std::{fs, time::Duration};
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

#[test]
fn inserts_discovery_between_commits_without_reenumerating_the_interrupted_directory() {
    let temp = tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let first = base.join("first");
    let second = base.join("second");
    fs::create_dir(&first).unwrap();
    fs::create_dir_all(second.join("needle")).unwrap();
    let count = INDEX_WRITE_BATCH_SIZE + 1;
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
            return;
        }
        let committed: usize = queue
            .library
            .write()
            .query_row(
                "SELECT COUNT(*) FROM indexed_assets WHERE scan_id=?1",
                [scan_id],
                |row| row.get(0),
            )
            .unwrap();
        if committed == 0 {
            return;
        }
        assert!(committed < count);
        interrupted = true;
        // The remaining summaries have already been read. A restart would
        // now see different files, so the final count proves resumption.
        fs::write(first.join("arrived-late.jpg"), b"late").unwrap();
        queue.schedule(app.clone(), second.clone());
        worker.checkpoint(&gate);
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
    let AssetStep::Complete(stats) = step else {
        panic!("interrupted root did not complete");
    };
    assert_eq!(stats.asset_count, count);
    drop(plan);
    worker.finish(turn, Ok(Outcome::Complete(stats)));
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
    assert_eq!(completed, [first, second]);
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
    let before = queue.asset_search_state(&root).0.unwrap();
    {
        let _cutover = queue.library.index_gate.lock();
        forget_directory_completion(&queue.library.write(), &root).unwrap();
        fs::create_dir(root.join("moved")).unwrap();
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
    assert_eq!(
        events
            .try_iter()
            .filter(|e| matches!(e, CoreEvent::LibraryIndexed(_)))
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
