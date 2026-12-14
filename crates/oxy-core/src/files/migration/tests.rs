use super::*;
use crate::{AppPaths, OxyApp, browse::types::AssetQuery};
use std::{fs, thread};

struct Fixture {
    app: OxyApp,
    library_root: PathBuf,
    source: PathBuf,
    destination_parent: PathBuf,
    session: String,
    _directory: tempfile::TempDir,
    _destination_volume: Option<tempfile::TempDir>,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let app_paths = AppPaths::from_roots(
            directory.path().join("state"),
            directory.path().join("cache"),
        );
        let (app, _) = OxyApp::open(app_paths).unwrap();
        let library_root = directory.path().join("card");
        let source = library_root.join("shoot");
        let destination_volume = std::env::var_os("OXY_MIGRATION_TEST_VOLUME").map(|volume| {
            tempfile::Builder::new()
                .prefix("oxyviewer-migration-test-")
                .tempdir_in(volume)
                .unwrap()
        });
        let destination_parent = destination_volume
            .as_ref()
            .unwrap_or(&directory)
            .path()
            .join("local");
        fs::create_dir_all(source.join("sub/empty")).unwrap();
        fs::create_dir(&destination_parent).unwrap();
        image::RgbImage::new(12, 12)
            .save(source.join("sub/photo.jpg"))
            .unwrap();
        fs::write(source.join("notes.txt"), b"before").unwrap();
        let library_root = library_root.canonicalize().unwrap();
        let source = source.canonicalize().unwrap();
        let destination_parent = destination_parent.canonicalize().unwrap();
        app.library_service.add_root(&library_root).unwrap();
        let session = app.browse.open_folder(library_root.clone()).unwrap().id;
        Self {
            _directory: directory,
            app,
            library_root,
            source,
            destination_parent,
            session,
            _destination_volume: destination_volume,
        }
    }

    fn start(&self) -> Status {
        self.app
            .folder_migration
            .start(&self.session, &self.source, &self.destination_parent)
            .unwrap()
    }

    fn wait_for(&self, predicate: impl Fn(&Status) -> bool) -> Status {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let record = self.app.folder_migration.statuses().unwrap().remove(0);
            if predicate(&record) {
                return record;
            }
            assert!(
                Instant::now() < deadline,
                "last migration status: {record:?}"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
}

fn finished(record: &Status) -> bool {
    matches!(
        record.phase,
        Phase::Complete | Phase::Failed | Phase::SourceRetained
    )
}

#[test]
fn folder_migration_preserves_browsing_and_carries_late_writes_to_the_destination() {
    let fixture = Fixture::new();
    let camera_fixture =
        std::env::var_os("OXY_MIGRATION_TEST_PHOTO").map(|path| fs::read(path).unwrap());
    if let Some(bytes) = &camera_fixture {
        fs::write(fixture.source.join("sub/camera.HIF"), bytes).unwrap();
    }
    let photo = fixture.source.join("sub/photo.jpg");
    let tag = fixture
        .app
        .tags
        .create_custom_tag(None, "During copy")
        .unwrap();
    let fence = fixture.app.files.migration_cutover.read();
    let initial = fixture.start();
    fixture.wait_for(|record| record.phase == Phase::Copying);
    assert!(initial.destination.symlink_metadata().is_err());
    let folder = fixture.app.files.open_folder(&fixture.source).unwrap();
    let page = fixture
        .app
        .files
        .list_assets(
            &folder.id,
            Some(&fixture.source.join("sub")),
            &AssetQuery::default(),
            None,
        )
        .unwrap();
    assert!(page.items.iter().any(|asset| asset.path == photo));
    fs::write(fixture.source.join("notes.txt"), b"edited while copying").unwrap();
    fs::write(fixture.source.join("sub/note.xmp"), b"sidecar bytes").unwrap();
    fixture
        .app
        .tags
        .set_asset_tag(std::slice::from_ref(&photo), tag.id, true)
        .unwrap();
    drop(fence);

    let done = fixture.wait_for(finished);
    assert_eq!(done.phase, Phase::SourceRetained, "{done:?}");
    assert!(done.switched);
    assert!(!fixture.source.exists());
    assert_eq!(
        fs::read(done.recovery.as_ref().unwrap().join("sub/note.xmp")).unwrap(),
        b"sidecar bytes"
    );
    assert!(done.destination.join("sub/empty").is_dir());
    assert_eq!(
        fs::read(done.destination.join("notes.txt")).unwrap(),
        b"edited while copying"
    );
    assert_eq!(
        fs::read(done.destination.join("sub/note.xmp")).unwrap(),
        b"sidecar bytes"
    );
    if let Some(bytes) = &camera_fixture {
        assert_eq!(
            fs::read(done.destination.join("sub/camera.HIF")).unwrap(),
            *bytes
        );
    }
    assert_eq!(
        fixture.app.library_service.roots().unwrap(),
        [fixture.library_root, done.destination.clone()]
    );
    let destination_photo = done.destination.join("sub/photo.jpg");
    let tags = &fixture.app.tags;
    assert_eq!(
        tags.asset_tag_assignments(std::slice::from_ref(&destination_photo))
            .unwrap()[0]
            .assigned_count,
        1
    );
    let mapped = fixture
        .app
        .folder_migration
        .map_selection(&done.id, std::slice::from_ref(&photo))
        .unwrap();
    assert_eq!(mapped, [Some(crate::files::asset_id(&destination_photo))]);
    // An old view may still submit a path-only write after the switch.
    assert!(matches!(
        tags.set_asset_tag(&[photo], tag.id, false),
        Err(crate::tags::TagError::RetiredMigrationPath)
    ));
    tags.set_asset_tag(std::slice::from_ref(&destination_photo), tag.id, false)
        .unwrap();
    assert_eq!(
        tags.asset_tag_assignments(&[destination_photo]).unwrap()[0].assigned_count,
        0
    );
    assert!(fixture.app.shutdown(Duration::from_secs(3)));
}

#[test]
fn folder_migration_restores_source_and_keeps_verified_destination_when_sqlite_rejects_switch() {
    let fixture = Fixture::new();
    fixture
        .app
        .file_service
        .store
        .write()
        .execute_batch(
            "CREATE TRIGGER fail_folder_switch BEFORE UPDATE OF switched ON folder_migrations
         WHEN NEW.switched=1 BEGIN SELECT RAISE(ABORT,'injected cutover failure'); END;",
        )
        .unwrap();
    fixture.start();
    let failed = fixture.wait_for(finished);
    assert_eq!(failed.phase, Phase::Failed, "{failed:?}");
    assert!(!failed.switched);
    assert!(failed.recovery.is_none());
    assert_eq!(
        fs::read(fixture.source.join("notes.txt")).unwrap(),
        b"before"
    );
    assert_eq!(
        fs::read(failed.destination.join("notes.txt")).unwrap(),
        b"before"
    );
    assert_eq!(
        fixture.app.library_service.roots().unwrap(),
        [fixture.library_root]
    );
    assert!(fixture.app.shutdown(Duration::from_secs(3)));
}

#[test]
fn folder_migration_rejects_an_existing_destination_without_touching_either_tree() {
    let fixture = Fixture::new();
    let destination = fixture.destination_parent.join("shoot");
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join("foreign.txt"), b"existing destination").unwrap();
    assert!(
        fixture
            .app
            .folder_migration
            .start(
                &fixture.session,
                &fixture.source,
                &fixture.destination_parent
            )
            .is_err()
    );
    assert!(fixture.app.folder_migration.statuses().unwrap().is_empty());
    assert_eq!(
        fs::read(destination.join("foreign.txt")).unwrap(),
        b"existing destination"
    );
    assert_eq!(
        fs::read(fixture.source.join("notes.txt")).unwrap(),
        b"before"
    );
    assert!(fixture.app.shutdown(Duration::from_secs(3)));
}

#[test]
fn folder_migration_reports_an_interrupted_journal_without_replaying_filesystem_actions() {
    let fixture = Fixture::new();
    let staging = fixture
        .destination_parent
        .join(".oxyviewer-migration-1.partial");
    fs::create_dir(&staging).unwrap();
    let partial = staging.join("partial.bin");
    fs::write(&partial, b"only partial bytes").unwrap();
    let mut record = Status {
        id: String::new(),
        source: fixture.source.clone(),
        destination: fixture.destination_parent.join("shoot"),
        staging: Some(staging),
        recovery: None,
        phase: Phase::Copying,
        switched: false,
        copied_bytes: 18,
        total_bytes: 200,
        detail: None,
        can_restore_source: false,
    };
    repo::add_migration(&fixture.app.file_service.store.write(), &mut record).unwrap();
    let observed = fixture.app.folder_migration.statuses().unwrap().remove(0);
    assert_eq!(observed.phase, Phase::Interrupted);
    assert!(fixture.source.is_dir());
    assert!(!record.destination.exists());
    assert_eq!(fs::read(partial).unwrap(), b"only partial bytes");
    assert!(fixture.app.shutdown(Duration::from_secs(3)));
}

#[test]
fn folder_migration_restores_a_verified_interrupted_source_and_keeps_the_published_copy() {
    let fixture = Fixture::new();
    let recovery = fixture.library_root.join(".oxyviewer-migration-1.source");
    let destination = fixture.destination_parent.join("shoot");
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join("notes.txt"), b"published").unwrap();
    let mut record = Status {
        id: String::new(),
        source: fixture.source.clone(),
        destination: destination.clone(),
        staging: None,
        recovery: Some(recovery.clone()),
        phase: Phase::Switching,
        switched: false,
        copied_bytes: 10,
        total_bytes: 10,
        detail: None,
        can_restore_source: false,
    };
    let service = &fixture.app.folder_migration;
    let identity = tree::directory_identity(&fixture.source).unwrap();
    {
        let writer = service.files.store.write();
        let id = repo::add_migration(&writer, &mut record).unwrap();
        repo::save_migration_proofs(&writer, id, &identity).unwrap();
    }
    rename_exclusive(&fixture.source, &recovery).unwrap();
    let observed = service.statuses().unwrap().remove(0);
    assert_eq!(observed.phase, Phase::Interrupted);
    assert!(observed.can_restore_source);
    let restored = service.restore_source(&record.id).unwrap();
    assert_eq!(restored.phase, Phase::Restored);
    assert_eq!(
        fs::read(fixture.source.join("notes.txt")).unwrap(),
        b"before"
    );
    assert_eq!(
        fs::read(destination.join("notes.txt")).unwrap(),
        b"published"
    );
    assert_eq!(
        service.restore_source(&record.id).unwrap().phase,
        Phase::Restored
    );
    assert!(fixture.app.shutdown(Duration::from_secs(3)));
}

#[cfg(target_os = "macos")]
#[test]
fn folder_migration_rejects_unknown_attributes_and_keeps_both_streams() {
    let fixture = Fixture::new();
    let path = fixture.source.join("notes.txt");
    xattr::set(&path, "com.oxyviewer.test-extra", b"must be preserved").unwrap();
    fixture.start();
    let result = fixture.wait_for(finished);
    assert_eq!(result.phase, Phase::Failed);
    assert!(!result.switched);
    assert!(!result.destination.exists());
    assert_eq!(fs::read(&path).unwrap(), b"before");
    assert_eq!(
        xattr::get(&path, "com.oxyviewer.test-extra")
            .unwrap()
            .unwrap(),
        b"must be preserved"
    );
}
