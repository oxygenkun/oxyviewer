//! Background copy and the recoverable filesystem boundary of folder migration.
mod attributes;
#[cfg(test)]
mod tests;
mod tree;

use self::tree::{Tree, rename_exclusive, sync_directory};
use super::{
    repo,
    service::FileService,
    types::{FolderMigrationPhase as Phase, FolderMigrationStatus as Status},
};
use crate::{app::workflows::folder_migration, library::LibraryService, storage::Store};
use fs2::FileExt;
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) fn is_workspace_entry(name: &OsStr) -> bool {
    name.to_str()
        .and_then(|name| name.strip_prefix(".oxyviewer-migration-"))
        .and_then(|name| name.split_once('.'))
        .is_some_and(|(id, suffix)| {
            !id.is_empty()
                && id.bytes().all(|byte| byte.is_ascii_digit())
                && matches!(suffix, "partial" | "source")
        })
}

pub struct FolderMigrationService {
    pub(crate) files: Arc<FileService>,
    pub(crate) library: Arc<LibraryService>,
    pub(crate) data_dir: PathBuf,
}

impl FolderMigrationService {
    fn journal_lock(&self) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.data_dir.join("folder-migration.lock"))
    }

    pub fn start(
        self: &Arc<Self>,
        session: &str,
        source: &Path,
        destination_parent: &Path,
    ) -> Result<Status, String> {
        let lock = self.journal_lock().map_err(message)?;
        FileExt::try_lock_exclusive(&lock).map_err(|error| {
            format!("Cannot start a folder migration while its journal is locked: {error}")
        })?;
        tree::plain_metadata(source).map_err(message)?;
        let source = self
            .files
            .files
            .session_directory(session, Some(source))
            .map_err(message)?;
        let parent = super::relocation_directory(destination_parent).map_err(message)?;
        let Some(name) = source.file_name() else {
            return Err("A volume root cannot be migrated".into());
        };
        let destination = parent.join(name);
        self.check_paths(&source, &destination)?;
        if parent.starts_with(&source) || source.starts_with(&destination) {
            return Err("Source and destination must be separate directories".into());
        }
        tree::require_absent(&destination).map_err(message)?;
        let mut status = Status {
            id: String::new(),
            source,
            destination,
            staging: None,
            recovery: None,
            phase: Phase::Checking,
            switched: false,
            copied_bytes: 0,
            total_bytes: 0,
            detail: None,
            can_restore_source: false,
        };
        let id = {
            let mut writer = self.files.store.write();
            let tx = writer.transaction().map_err(message)?;
            for (id, mut interrupted, active) in repo::migrations(&tx).map_err(message)? {
                if active {
                    interrupted.phase = if interrupted.switched {
                        Phase::SourceRetained
                    } else {
                        Phase::Interrupted
                    };
                    repo::save_migration(&tx, id, &interrupted, false).map_err(message)?;
                }
                if !interrupted.switched
                    && interrupted
                        .recovery
                        .as_ref()
                        .is_some_and(|path| path.exists())
                    && overlaps(&interrupted.source, &status.source)
                {
                    return Err("Inspect the previous migration recovery folder first".into());
                }
            }
            let id = repo::add_migration(&tx, &mut status).map_err(message)?;
            tx.commit().map_err(message)?;
            id
        };
        let service = Arc::clone(self);
        let initial = status.clone();
        if let Err(error) = self
            .files
            .runtime
            .spawn_named("folder-migration".into(), move || {
                let _lock = lock;
                service.run(id, status);
            })
        {
            let mut failed = initial;
            failed.phase = Phase::Failed;
            failed.detail = Some(error.to_string());
            repo::save_migration(&self.files.store.write(), id, &failed, false).map_err(message)?;
            return Err(error.to_string());
        }
        Ok(initial)
    }

    pub fn statuses(&self) -> Result<Vec<Status>, String> {
        let file = self.journal_lock().map_err(message)?;
        let lock = FileExt::try_lock_shared(&file).ok().map(|()| file);
        let rows = repo::migrations(&self.files.store.read()).map_err(message)?;
        // If the former owner has exited, show its journal without replaying
        // any filesystem action. The next start records this state durably.
        Ok(rows
            .into_iter()
            .map(|(_, mut status, active)| {
                if active && lock.is_some() {
                    status.phase = if status.switched {
                        Phase::SourceRetained
                    } else {
                        Phase::Interrupted
                    };
                }
                status.can_restore_source = !status.switched
                    && matches!(status.phase, Phase::Failed | Phase::Interrupted)
                    && status.recovery.as_ref().is_some_and(|path| path.is_dir())
                    && tree::require_absent(&status.source).is_ok();
                status
            })
            .collect())
    }

    pub fn map_selection(
        &self,
        id: &str,
        paths: &[PathBuf],
    ) -> Result<Vec<Option<String>>, String> {
        let (status, _) = repo::migration(
            &self.files.store.read(),
            id.parse::<i64>().map_err(message)?,
        )
        .map_err(message)?;
        if !status.switched {
            return Err("Folder migration has not switched".into());
        }
        Ok(paths
            .iter()
            .map(|path| {
                path.strip_prefix(&status.source)
                    .ok()
                    .filter(|relative| {
                        !relative.as_os_str().is_empty()
                            && relative
                                .components()
                                .all(|part| matches!(part, std::path::Component::Normal(_)))
                    })
                    .map(|relative| super::asset_id(&status.destination.join(relative)))
            })
            .collect())
    }

    fn run(&self, id: i64, mut status: Status) {
        let result = self.migrate(id, &mut status);
        status.phase = match result {
            Ok(()) => Phase::SourceRetained,
            Err(error) => {
                status.detail = Some(error);
                if status.switched {
                    Phase::SourceRetained
                } else {
                    Phase::Failed
                }
            }
        };
        if let Err(error) = save(&self.files.store, id, &status, false) {
            eprintln!("Cannot record folder migration {id}: {error}");
        }
    }

    fn migrate(&self, id: i64, status: &mut Status) -> Result<(), String> {
        let source = status.source.clone();
        let destination = status.destination.clone();
        let destination_parent = destination.parent().ok_or("Missing destination parent")?;
        let source_parent = source.parent().ok_or("Missing source parent")?;
        let staging = destination_parent.join(format!(".oxyviewer-migration-{id}.partial"));
        let recovery = source_parent.join(format!(".oxyviewer-migration-{id}.source"));
        self.checkpoint().map_err(message)?;
        let source_identity = tree::directory_identity(&source).map_err(message)?;
        let source_parent_identity = tree::directory_identity(source_parent).map_err(message)?;
        let destination_parent_identity =
            tree::directory_identity(destination_parent).map_err(message)?;
        folder_migration::preflight(&self.files.store.read(), &source, &destination)?;
        tree::require_absent(&recovery).map_err(message)?;
        tree::require_absent(&staging).map_err(message)?;
        let mut manifest = Tree::scan(&source, || self.background_checkpoint()).map_err(message)?;
        manifest
            .validate_source_attributes(&source, None, || self.background_checkpoint())
            .map_err(message)?;
        let bytes = manifest.bytes();
        if bytes > fs2::available_space(destination_parent).map_err(message)? {
            return Err("The destination does not have enough free space".into());
        }
        status.total_bytes = bytes;
        status.phase = Phase::Copying;
        status.staging = Some(staging.clone());
        status.recovery = Some(recovery.clone());
        save(&self.files.store, id, status, true).map_err(message)?;
        tree::create_private_directory(&staging).map_err(message)?;
        let mut last_update = Instant::now();
        manifest
            .copy(&source, &staging, |bytes| {
                self.background_checkpoint()?;
                status.copied_bytes = bytes;
                if last_update.elapsed() >= Duration::from_millis(200) {
                    save(&self.files.store, id, status, true)?;
                    last_update = Instant::now();
                }
                Ok(())
            })
            .map_err(message)?;

        // Prepare and hash outside the cutover locks. If the final source
        // scan sees more edits, release the locks before copying those files.
        let library = &self.library.library;
        let mut attempts = 0;
        let (index, file_actions, photo_writes) = loop {
            attempts += 1;
            manifest = manifest
                .reconcile(&source, &staging, || self.background_checkpoint())
                .map_err(message)?;
            manifest
                .verify_staged_contents(&staging, || self.background_checkpoint())
                .map_err(message)?;
            let index = library.index_gate.lock();
            let file_actions = self.files.gate.lock();
            let photo_writes = self.files.files.migration_cutover.write();
            self.checkpoint().map_err(message)?;
            if manifest
                .source_matches(&source, || self.checkpoint())
                .map_err(message)?
            {
                break (index, file_actions, photo_writes);
            }
            if attempts == 3 {
                return Err(
                    "The source kept changing during migration. Retry when it is stable.".into(),
                );
            }
        };
        status.phase = Phase::Switching;
        save(&self.files.store, id, status, true).map_err(message)?;
        manifest
            .verify_staged_tree(&staging, || self.checkpoint())
            .map_err(message)?;
        status.total_bytes = manifest.bytes();
        status.copied_bytes = status.total_bytes;
        repo::save_migration_proofs(&self.files.store.write(), id, &source_identity)
            .map_err(message)?;
        manifest
            .preserve_directory_permissions(&source, &staging)
            .map_err(message)?;
        manifest.sync_directories(&staging).map_err(message)?;
        self.files
            .snapshots
            .invalidate_directory_snapshots(&source)
            .map_err(message)?;
        self.checkpoint().map_err(message)?;
        self.check_paths(&source, &destination)?;
        tree::require_directory_identity(&source, &source_identity).map_err(message)?;
        tree::require_directory_identity(source_parent, &source_parent_identity)
            .map_err(message)?;
        tree::require_directory_identity(destination_parent, &destination_parent_identity)
            .map_err(message)?;
        rename_exclusive(&source, &recovery).map_err(message)?;
        let publish = (|| {
            sync_directory(source_parent).map_err(message)?;
            tree::require_directory_identity(&recovery, &source_identity).map_err(message)?;
            manifest
                .verify_moved_source(&recovery, &staging)
                .map_err(message)?;
            rename_exclusive(&staging, &destination).map_err(message)?;
            status.staging = None;
            sync_directory(destination_parent).map_err(message)?;
            let entries = manifest
                .relocations(&source, &destination)
                .map_err(message)?;
            let mut published = status.clone();
            published.phase = Phase::SourceRetained;
            published.switched = true;
            let reindex = folder_migration::commit(&self.files.store, id, &published, entries)?;
            *status = published;
            Ok::<_, String>(reindex)
        })();
        let reindex = match publish {
            Ok(reindex) => reindex,
            Err(error) => {
                let (current, _) =
                    repo::migration(&self.files.store.read(), id).map_err(message)?;
                if current.switched {
                    *status = current;
                    return Err(error);
                }
                if let Err(restore) = tree::require_directory_identity(&recovery, &source_identity)
                    .and_then(|()| rename_exclusive(&recovery, &source))
                    .and_then(|()| sync_directory(source_parent))
                {
                    return Err(format!(
                        "{error}. Source restore requires inspection: {restore}"
                    ));
                }
                status.recovery = None;
                return Err(error);
            }
        };
        drop(photo_writes);
        drop(file_actions);
        // The transaction replaced this root if it was registered. Its
        // deferred completion must not outlive the index cutover.
        self.library.index.forget(&source);
        drop(index);

        for path in [&source, &destination, source_parent, destination_parent] {
            self.files.files.invalidate_directory(path);
            self.files.preview.invalidate_directory(path);
            self.files.metadata.invalidate_directory(path);
        }
        for root in reindex {
            self.library.index.schedule_after_migration(
                self.files.runtime.clone(),
                root,
                &destination,
            );
        }
        self.files.tag_sync.schedule();
        Ok(())
    }

    pub fn restore_source(&self, id: &str) -> Result<Status, String> {
        let id = id.parse::<i64>().map_err(message)?;
        let lock = self.journal_lock().map_err(message)?;
        FileExt::try_lock_exclusive(&lock).map_err(message)?;
        let (mut status, proof) = repo::migration(&self.files.store.read(), id).map_err(message)?;
        if status.phase == Phase::Restored {
            return Ok(status);
        }
        if status.switched {
            return Err("This folder migration already switched to the destination".into());
        }
        let source = &status.source;
        let parent = source.parent().ok_or("Missing source parent")?;
        let expected = parent.join(format!(".oxyviewer-migration-{id}.source"));
        let proof = proof.ok_or("No source directory identity was recorded")?;
        if status.recovery.as_ref() != Some(&expected) {
            return Err("No matching source recovery folder was recorded".into());
        }
        self.check_paths(source, &status.destination)?;
        let _index = self.library.library.index_gate.lock();
        let _file_actions = self.files.gate.lock();
        let _photo_writes = self.files.files.migration_cutover.write();
        self.checkpoint().map_err(message)?;
        if tree::require_absent(&expected).is_ok() {
            // A previous restore may have completed the rename before its journal write.
            tree::require_directory_identity(source, &proof).map_err(message)?;
        } else {
            tree::require_absent(source).map_err(message)?;
            tree::require_directory_identity(&expected, &proof).map_err(message)?;
            rename_exclusive(&expected, source).map_err(message)?;
            tree::require_directory_identity(source, &proof).map_err(message)?;
        }
        sync_directory(parent).map_err(message)?;
        for path in [source.as_path(), parent] {
            self.files.files.invalidate_directory(path);
            self.files
                .snapshots
                .invalidate_directory_snapshots(path)
                .map_err(message)?;
        }
        status.phase = Phase::Restored;
        status.recovery = None;
        status.can_restore_source = false;
        status.detail = None;
        save(&self.files.store, id, &status, false).map_err(message)?;
        Ok(status)
    }

    fn check_paths(&self, source: &Path, destination: &Path) -> Result<(), String> {
        if [source, destination].iter().any(|path| {
            path.components()
                .any(|part| is_workspace_entry(part.as_os_str()))
        }) {
            return Err("Migration cannot overlap a migration workspace".into());
        }
        for path in [&self.data_dir, &self.library.cache.preview_dir()] {
            match fs::canonicalize(path) {
                Ok(path) if overlaps(&path, source) || overlaps(&path, destination) => {
                    return Err("Migration cannot overlap application data or previews".into());
                }
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let parent = path.parent().ok_or_else(|| message(&error))?;
                    if let (Ok(parent), Some(name)) = (parent.canonicalize(), path.file_name())
                        && (overlaps(&parent.join(name), source)
                            || overlaps(&parent.join(name), destination))
                    {
                        return Err("Migration cannot overlap application data or previews".into());
                    }
                }
                Err(error) => return Err(message(error)),
            }
        }
        Ok(())
    }

    fn checkpoint(&self) -> io::Result<()> {
        if self.files.runtime.is_stopping() {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Application is shutting down",
            ));
        }
        Ok(())
    }

    fn background_checkpoint(&self) -> io::Result<()> {
        self.library.library.foreground.wait_for_background();
        self.checkpoint()
    }
}

fn overlaps(left: &Path, right: &Path) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

fn save(store: &Store, id: i64, status: &Status, active: bool) -> io::Result<()> {
    repo::save_migration(&store.write(), id, status, active).map_err(io::Error::other)
}

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}
