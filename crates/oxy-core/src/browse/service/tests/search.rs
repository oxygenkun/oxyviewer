use super::*;
use crate::browse::types::{
    AssetSearchScope as Scope, DirectorySearchStatus as Status, SortDirection,
};

fn named(text: &str, scope: Scope) -> AssetQuery {
    AssetQuery {
        search: Some(text.into()),
        search_scope: scope,
        ..Default::default()
    }
}

#[test]
fn index_completion_does_not_switch_sources_mid_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("photos");
    let nested = root.join("Trips/Coast");
    std::fs::create_dir_all(&nested).unwrap();
    photo(&nested.join("mark1.jpg"));
    photo(&root.join("mark2.jpg"));
    photo(&root.join("mark3.jpg"));
    let app = host(dir.path());
    let browse = &app.browse;
    let session = browse.open_folder(root.clone()).unwrap();
    let guard = browse.library.foreground.enter();
    app.library_service.add_root(&root).unwrap();
    let query = AssetQuery {
        page_size: Some(1),
        ..named("mark", Scope::Root)
    };
    let first = browse
        .list_assets(session.id.clone(), None, query.clone(), None, None)
        .unwrap();
    assert_eq!(first.page.total, 2);
    assert_eq!(first.page.items[0].name, "mark2.jpg");
    assert_eq!(first.search_status, Some(Status::Indexing));
    let cursor = first.snapshot_revision;
    drop(guard);
    let start = Instant::now();
    while browse.library.root_needs_index(&root).unwrap() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    let second = browse
        .list_assets(
            session.id.clone(),
            None,
            query.clone(),
            first.page.next_cursor,
            cursor,
        )
        .unwrap();
    assert_eq!(second.page.total, 2);
    assert_eq!(second.page.items[0].name, "mark3.jpg");
    assert_eq!(second.snapshot_revision, cursor);
    let fresh = browse
        .list_assets(session.id.clone(), None, query.clone(), None, None)
        .unwrap();
    assert_eq!(fresh.page.total, 3);
    assert_eq!(fresh.page.items[0].name, "mark1.jpg");
    assert_ne!(fresh.snapshot_revision, cursor);
    for wrong in [
        named("mark", Scope::Folder),
        AssetQuery {
            search_scope: Scope::Subtree,
            ..query.clone()
        },
        AssetQuery {
            minimum_rating: Some(1),
            ..query.clone()
        },
        AssetQuery {
            direction: SortDirection::Descending,
            ..query.clone()
        },
        AssetQuery {
            search: Some("ark".into()),
            ..query.clone()
        },
    ] {
        assert!(
            browse
                .list_assets(session.id.clone(), None, wrong, Some(1), cursor)
                .is_err()
        );
    }
    assert!(
        browse
            .list_assets(session.id, Some(nested), query.clone(), Some(1), cursor)
            .is_err()
    );
    let other = browse.open_folder(root).unwrap();
    assert!(
        browse
            .list_assets(other.id, None, query, Some(1), cursor)
            .is_err()
    );
    assert!(app.shutdown(Duration::from_secs(3)));
}

#[test]
fn scoped_search_intersects_tags_ratings_and_relative_paths_with_stable_ties() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("photos");
    let trips = root.join("Trips");
    let coast = trips.join("Coast");
    std::fs::create_dir_all(&coast).unwrap();
    std::fs::create_dir(root.join("Trips2")).unwrap();
    let local = trips.join("Sunrise.jpg");
    let deep = coast.join("Sunrise.jpg");
    let sibling = root.join("Trips2/Sunrise.jpg");
    for path in [&local, &deep, &sibling] {
        photo(path);
    }
    let app = host(dir.path());
    let browse = &app.browse;
    let session = browse.open_folder(root.clone()).unwrap();
    let tag = app.tags.create_custom_tag(None, "Trip").unwrap();
    app.tags
        .set_asset_tag(&[local.clone(), deep.clone()], tag.id, true)
        .unwrap();
    app.metadata_service
        .metadata
        .patch_metadata(
            &deep,
            oxy_media::types::AssetKind::Jpeg,
            &crate::metadata::types::MetadataPatch {
                rating: Some(Some(4)),
                ..Default::default()
            },
        )
        .unwrap();
    let list = |query| {
        browse
            .list_assets(session.id.clone(), Some(trips.clone()), query, None, None)
            .unwrap()
    };
    let folder = named(" Rise ", Scope::Folder);
    assert_eq!(list(folder.clone()).page.total, 1);
    browse.library.add_root(&root).unwrap();
    browse.library.index_root(&root).unwrap().unwrap();
    assert_eq!(list(folder).page.total, 1);
    assert_eq!(list(named("coast", Scope::Folder)).page.total, 0);
    assert_eq!(
        list(named("COast", Scope::Subtree)).page.items[0].path,
        deep
    );
    let subtree = list(named("rISe", Scope::Subtree));
    assert_eq!(subtree.search_status, Some(Status::Complete));
    assert_eq!(subtree.page.total, 2);
    assert_eq!(subtree.page.items[0].path, deep);
    assert_eq!(subtree.page.items[1].path, local);
    assert_eq!(list(named("sun", Scope::Root)).page.total, 3);
    let mut query = named("sUn", Scope::Root);
    query.tag_ids = vec![tag.id];
    assert_eq!(list(query.clone()).page.total, 2);
    query.minimum_rating = Some(3);
    let selected = list(query);
    assert_eq!(selected.page.total, 1);
    assert_eq!(selected.page.items[0].path, deep);
    assert_eq!(selected.page.items[0].rating, Some(4));
    browse
        .set_search_directory(session.id.clone(), trips.clone(), Scope::Subtree)
        .unwrap();
    assert!(app.metadata_service.details(deep).is_ok());
    assert!(app.metadata_service.details(sibling.clone()).is_err());
    browse
        .set_search_directory(session.id.clone(), trips.clone(), Scope::Root)
        .unwrap();
    assert!(app.metadata_service.details(sibling).is_ok());
    browse.set_active_directory(session.id, trips).unwrap();
    assert!(app.shutdown(Duration::from_secs(3)));
}

#[test]
fn retry_only_schedules_the_requested_incomplete_root_and_keeps_the_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let root = base.join("photos");
    let other = base.join("other");
    std::fs::create_dir_all(root.join("nested")).unwrap();
    std::fs::create_dir(&other).unwrap();
    photo(&root.join("match.jpg"));
    photo(&root.join("nested/match.jpg"));
    let app = host(dir.path());
    let browse = &app.browse;
    let session = browse.open_folder(root.clone()).unwrap();
    // Registered but idle, just as after a failed worker has left the queue.
    browse.library.add_root(&root).unwrap();
    browse.library.add_root(&other).unwrap();
    let search = || {
        browse
            .list_assets(
                session.id.clone(),
                None,
                named("match", Scope::Root),
                None,
                None,
            )
            .unwrap()
    };
    let initial = search();
    assert_eq!(initial.search_status, Some(Status::Failed));
    assert_eq!(initial.page.total, 1);
    assert!(browse.retry_search_index("unknown".into()).is_err());
    let gate = browse.library.foreground.enter();
    browse.retry_search_index(session.id.clone()).unwrap();
    browse.retry_search_index(session.id.clone()).unwrap();
    assert_eq!(search().search_status, Some(Status::Indexing));
    drop(gate);
    let start = Instant::now();
    while browse.library.root_needs_index(&root).unwrap() {
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(10));
    }
    browse.retry_search_index(session.id.clone()).unwrap();
    let complete = search();
    assert_eq!(complete.directory_revision, initial.directory_revision);
    assert_eq!(complete.page.total, 2);
    assert_eq!(complete.search_status, Some(Status::Complete));
    assert!(browse.library.root_needs_index(&other).unwrap());
    assert!(app.shutdown(Duration::from_secs(3)));
}
