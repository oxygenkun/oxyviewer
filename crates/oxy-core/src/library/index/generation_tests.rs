use super::*;
use crate::files::scan_index_directories;
use std::{cell::Cell, fs, io};
use tempfile::tempdir;

#[test]
fn registered_roots_require_both_completion_markers() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let library = Library::in_memory().unwrap();
    assert!(!library.root_needs_index(&root).unwrap());
    assert_eq!(library.index_root(&root).unwrap(), None);

    fs::create_dir(root.join("sub")).unwrap();
    fs::write(root.join("photo.jpg"), b"photo").unwrap();
    library.add_root(&root).unwrap();
    let stats = library.index_root(&root).unwrap().unwrap();
    assert_eq!(library.completed_index_stats(&root).unwrap(), Some(stats));
    repo::forget_directory_completion(&library.write(), &root).unwrap();
    assert!(library.root_needs_index(&root).unwrap());
    assert_eq!(library.completed_index_stats(&root).unwrap(), None);

    library.index_root(&root).unwrap();
    repo::forget_asset_completion(&library.write(), &root).unwrap();
    assert!(library.root_needs_index(&root).unwrap());
    assert_eq!(library.completed_index_stats(&root).unwrap(), None);
}

#[test]
fn live_search_sees_each_committed_batch_and_no_previous_generation() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let library = Library::in_memory().unwrap();
    library.add_root(&root).unwrap();
    fs::create_dir(root.join("matching-old")).unwrap();
    library.index_root(&root).unwrap();
    fs::remove_dir(root.join("matching-old")).unwrap();
    for n in 0..=INDEX_WRITE_BATCH_SIZE {
        fs::create_dir(root.join(format!("matching-{n}"))).unwrap();
    }

    let cancelled = Cell::new(false);
    let result = library.index_root_with_progress_and_directory_scan_cancellable(
        &root,
        |progress| {
            assert_eq!(progress.current_directory, root);
            assert_eq!(progress.stage, IndexStage::Directories);
            assert!(
                library
                    .search_directories(&root, "matching")
                    .unwrap()
                    .is_none()
            );
            let matches = library
                .search_directory_batch(&root, " matching ", Some(progress.scan_id))
                .unwrap()
                .unwrap();
            assert_eq!(matches.len(), progress.directory_count);
            assert!(
                matches
                    .iter()
                    .all(|item| item.directory.name != "matching-old")
            );
            if !matches.is_empty() {
                assert!(matches.len() <= INDEX_WRITE_BATCH_SIZE);
                cancelled.set(true);
            }
        },
        scan_index_directories,
        || cancelled.get(),
    );
    assert!(cancelled.get());
    assert_eq!(result.unwrap(), None);
    assert!(library.root_needs_index(&root).unwrap());
    assert!(
        library
            .search_directory_batch(&root, "", None)
            .unwrap()
            .is_none()
    );
}

#[test]
fn unreadable_branch_keeps_old_rows_and_discovers_readable_siblings() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let library = Library::in_memory().unwrap();
    library.add_root(&root).unwrap();
    let blocked = root.join("a-blocked");
    fs::create_dir_all(blocked.join("old")).unwrap();
    fs::write(blocked.join("photo.jpg"), b"photo").unwrap();
    let mut old_scan = None;
    library
        .index_root_with_progress(&root, |p| old_scan = Some(p.scan_id))
        .unwrap();
    fs::create_dir_all(root.join("z-readable/new")).unwrap();

    let mut scan_id = None;
    let error = library
        .index_root_with_progress_and_directory_scan(
            &root,
            |p| {
                assert_eq!(p.stage, IndexStage::Directories);
                scan_id = Some(p.scan_id);
            },
            |directory| {
                if directory == blocked {
                    return Err(FsError::Io(io::ErrorKind::PermissionDenied.into()));
                }
                scan_index_directories(directory)
            },
        )
        .unwrap_err();
    assert!(error.to_string().contains(&*blocked.to_string_lossy()));
    assert!(library.contains_root(&root).unwrap());
    assert!(library.root_needs_index(&root).unwrap());
    assert!(library.search_directories(&root, "new").unwrap().is_none());
    let found = library
        .search_directory_batch(&root, "new", scan_id)
        .unwrap()
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].ancestors[0].name, "z-readable");
    assert!(
        library
            .search_directory_batch(&root, "old", scan_id)
            .unwrap()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        library
            .search_directory_batch(&root, "old", old_scan)
            .unwrap()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(indexed_asset_names(&library), ["photo.jpg"]);
}

fn indexed_asset_names(library: &Library) -> Vec<String> {
    let reader = library.read_connection();
    let mut query = reader
        .prepare("SELECT name FROM indexed_assets ORDER BY name")
        .unwrap();
    query
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn missing_child_during_canonicalization_prevents_completion() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let library = Library::in_memory().unwrap();
    library.add_root(&root).unwrap();
    let gone = root.join("vanished");
    fs::create_dir(&gone).unwrap();
    let error = library
        .index_root_with_progress_and_directory_scan(
            &root,
            |_| {},
            |directory| {
                let children = scan_index_directories(directory)?;
                fs::remove_dir(&gone).unwrap();
                Ok(children)
            },
        )
        .unwrap_err();
    assert!(matches!(error, LibraryError::IndexDirectory { path, .. } if path == gone));
    assert!(
        library
            .search_directories(&root, "vanished")
            .unwrap()
            .is_none()
    );
}

#[test]
fn root_failure_is_immediate_and_reports_the_path() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let library = Library::in_memory().unwrap();
    library.add_root(&root).unwrap();
    let mut attempts = Vec::new();
    let error = library
        .index_root_with_progress_and_directory_scan(
            &root,
            |_| {},
            |directory| {
                attempts.push(directory.to_owned());
                Err(FsError::Io(io::ErrorKind::PermissionDenied.into()))
            },
        )
        .unwrap_err();
    assert_eq!(attempts, std::slice::from_ref(&root));
    assert!(error.to_string().contains(&*root.to_string_lossy()));
    assert!(
        library
            .search_directories(&root, "child")
            .unwrap()
            .is_none()
    );
}

#[test]
fn asset_failure_keeps_unvisited_assets_and_indexes_the_next_branch() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let library = Library::in_memory().unwrap();
    library.add_root(&root).unwrap();
    let gone = root.join("a-gone");
    fs::create_dir(&gone).unwrap();
    fs::write(gone.join("old.jpg"), b"old").unwrap();
    library.index_root(&root).unwrap();
    fs::create_dir(root.join("z-reader")).unwrap();
    fs::write(root.join("z-reader/new.jpg"), b"new").unwrap();

    let mut removed = false;
    let error = library
        .index_root_with_progress(&root, |p| {
            if !removed && p.stage == IndexStage::Assets {
                fs::remove_file(gone.join("old.jpg")).unwrap();
                fs::remove_dir(&gone).unwrap();
                removed = true;
            }
        })
        .unwrap_err();
    assert!(matches!(error, LibraryError::IndexDirectory { path, .. } if path == gone));
    assert!(
        library
            .search_directories(&root, "reader")
            .unwrap()
            .is_some()
    );
    assert!(
        library
            .list_assets(&root, &root, &AssetQuery::default(), 0)
            .unwrap()
            .is_none()
    );
    assert_eq!(indexed_asset_names(&library), ["new.jpg", "old.jpg"]);
}

#[test]
fn invalidation_in_either_stage_fences_the_old_worker_and_admits_a_retry() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let library = Library::in_memory().unwrap();
    library.add_root(&root).unwrap();
    fs::write(root.join("photo.jpg"), b"photo").unwrap();
    for stage in [IndexStage::Directories, IndexStage::Assets] {
        let mut updates = 0;
        let result = library
            .index_root_with_progress(&root, |progress| {
                if progress.stage == stage {
                    updates += 1;
                    if updates == 2 {
                        library.invalidate_index(&root).unwrap();
                    }
                }
            })
            .unwrap();
        assert_eq!(updates, 2);
        assert_eq!(result, None);
        assert!(library.completed_index_stats(&root).unwrap().is_none());
        assert!(library.search_directories(&root, "any").unwrap().is_none());
        assert!(library.index_root(&root).unwrap().is_some());
    }
}

#[test]
fn late_cancellation_rolls_back_cleanup_and_completion_in_both_stages() {
    let temp = tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let library = Library::in_memory().unwrap();
    library.add_root(&root).unwrap();
    fs::create_dir(root.join("old")).unwrap();
    fs::write(root.join("photo.jpg"), b"photo").unwrap();
    let mut old_scan = None;
    library
        .index_root_with_progress(&root, |p| old_scan = Some(p.scan_id))
        .unwrap();
    let scan_id = library.begin_scan(&root, &|| false).unwrap().unwrap();

    // The first probe admits the transaction and the second cancels it.
    let checked = Cell::new(false);
    assert!(
        !library
            .finish_directory_index(&root, scan_id, 0, &|| checked.replace(true))
            .unwrap()
    );
    assert_eq!(
        library
            .search_directory_batch(&root, "old", old_scan)
            .unwrap()
            .unwrap()
            .len(),
        1
    );
    assert!(library.search_directories(&root, "old").unwrap().is_none());
    checked.set(false);
    assert!(
        !library
            .finish_index(&root, scan_id, 0, 0, &|| checked.replace(true))
            .unwrap()
    );
    assert_eq!(indexed_asset_names(&library), ["photo.jpg"]);
    assert!(!has_completed_index(&library.read_connection(), &root.to_string_lossy()).unwrap());
}
