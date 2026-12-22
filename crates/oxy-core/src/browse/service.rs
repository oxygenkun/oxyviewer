//! Folder browsing and application query/invalidation coordination.
use crate::browse::snapshots::{BrowseError, Validation};
use crate::browse::types::{
    AssetQuery, AssetSearchScope, BrowsePage, DirectoryBrowseProgress, DirectorySearchResult,
    DirectoryTreeSnapshot, FolderSession,
};
use crate::resources::{metadata::MetadataQueue, preview::PreviewQueue};
use crate::{browse::tree_queue::DirectoryTreeQueue, library::scheduling::LibraryIndexQueue};
use crate::{
    events::CoreEvent,
    files::FsCatalog,
    library::Library,
    metadata::MetadataFacade,
    people::People,
    runtime::CoreRuntime,
    tags::{Tags, xmp_sync::TagXmpSync},
};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

/// A validated media location. Dropping an obsolete page leaves both queues alone.
pub struct PreparedMediaDirectory {
    scope: crate::resources::MediaScope,
    directory: PathBuf,
    metadata: MetadataQueue,
    previews: PreviewQueue,
    tree: Option<(DirectoryTreeQueue, String)>,
}

impl PreparedMediaDirectory {
    /// Apply only after the caller accepts the page's navigation generation.
    pub fn activate(self) {
        self.metadata.clear_pending_outside_directory(&self.scope);
        self.previews.clear_pending_outside_directory(&self.scope);
        if let Some((tree, session)) = self.tree {
            tree.set_active(session, self.directory);
        }
    }
}

pub struct BrowseService {
    pub(crate) searches: super::search::Searches,
    pub(crate) tag_browser: super::tag_browser::TagBrowser,
    pub(crate) files: Arc<FsCatalog>,
    pub(crate) library: Arc<Library>,
    pub(crate) snapshots: Arc<super::snapshots::BrowseSnapshots>,
    pub(crate) projections: Arc<crate::resources::projections::ResourceProjections>,
    pub(crate) metadata: MetadataFacade,
    pub(crate) tags: Arc<Tags>,
    pub(crate) people: Arc<People>,
    pub(crate) metadata_queue: MetadataQueue,
    pub(crate) preview_queue: PreviewQueue,
    pub(crate) directory_tree_queue: DirectoryTreeQueue,
    pub(crate) library_index_queue: LibraryIndexQueue,
    pub(crate) runtime: CoreRuntime,
    pub(crate) tag_sync: Arc<TagXmpSync>,
}

impl BrowseService {
    pub fn tag_revision(&self) -> Result<String, String> {
        self.tag_browser.revision()
    }

    pub fn tag_tree(&self) -> Result<super::types::TagBrowseTree, String> {
        self.tag_browser.tree()
    }

    pub fn tag_page(
        &self,
        query: super::types::TagBrowseQuery,
        offset: usize,
    ) -> Result<super::types::TagBrowsePage, String> {
        if self.runtime.is_stopping() {
            return Err("application is shutting down".into());
        }
        self.tag_browser
            .page(query, offset, || self.runtime.is_stopping())
    }

    pub fn open_folder(&self, path: PathBuf) -> Result<FolderSession, String> {
        if self.runtime.is_stopping() {
            return Err("application is shutting down".into());
        }
        let files = self.files.clone();
        let library = self.library.clone();
        let (session, should_index) = {
            let _foreground = library.foreground.enter();
            let registered = library
                .roots()
                .map_err(|error| error.to_string())?
                .contains(&path);
            let session = if registered {
                files.restore_registered_folder(path)
            } else {
                files.open_folder(path).map_err(|error| error.to_string())?
            };
            let should_index = library
                .root_needs_index(&session.root_path)
                .unwrap_or(false);
            Ok::<_, String>((session, should_index))
        }?;
        if should_index {
            self.library_index_queue
                .schedule(self.runtime.clone(), session.root_path.clone());
        }
        self.tag_sync.schedule();
        Ok(session)
    }

    pub fn video_source(
        &self,
        session_id: &str,
        asset: &super::types::AssetSummary,
    ) -> Result<crate::files::FileObservation, String> {
        let root = self
            .files
            .session_root(session_id)
            .map_err(|e| e.to_string())?;
        crate::files::gallery_video_source(&root, asset).map_err(|e| e.to_string())
    }

    pub fn list_assets(
        &self,
        session_id: String,
        directory: Option<PathBuf>,
        query: AssetQuery,
        cursor: Option<usize>,
        snapshot_revision: Option<u64>,
    ) -> Result<BrowsePage, String> {
        if self.runtime.is_stopping() {
            return Err("application is shutting down".into());
        }
        let app = self.runtime.clone();
        let files = self.files.clone();
        let library = self.library.clone();
        let snapshots = self.snapshots.clone();
        {
            let allow_names = crate::files::NameListing::supports(&query);
            let offset = cursor.unwrap_or(0);
            let _foreground = if offset > 0 && snapshot_revision.is_some() {
                library.foreground.enter_continuation()
            } else {
                library.foreground.enter()
            };
            let started = Instant::now();
            let root = files
                .session_root(&session_id)
                .map_err(|error| error.to_string())?;
            let directory = directory.unwrap_or_else(|| root.clone());
            let mut progress = DirectoryBrowseProgress {
                session_id,
                directory: directory.clone(),
                stage: "cache".into(),
                ..Default::default()
            };
            let _ = app.publish(CoreEvent::DirectoryBrowseProgress(progress.clone()));
            let filtered = query.search.as_ref().is_some_and(|s| !s.is_empty())
                || query.kind.is_some()
                || query.needs_metadata_enrichment()
                || !query.tag_ids.is_empty()
                || query.person_tuple_filter.is_some();
            let pinned = if filtered {
                snapshot_revision
                    .map(|revision| {
                        self.searches
                            .pinned(&progress.session_id, &directory, &query, revision)
                    })
                    .transpose()?
            } else {
                None
            };
            let directory_revision = pinned
                .as_ref()
                .map(|view| view.directory_revision)
                .or(snapshot_revision);
            let mut last_report = Instant::now();
            let mut scanning = false;
            let mut enumeration_end = Instant::now();
            let mut report = |scan: crate::files::ScanProgress| {
                enumeration_end = Instant::now();
                if !scanning {
                    progress.cache_ms = started.elapsed().as_millis() as u64;
                    scanning = true;
                }
                progress.stage = if scan.resolving {
                    "resolving"
                } else if scan.reading_attributes {
                    "attributes"
                } else {
                    "enumerating"
                }
                .into();
                progress.discovered_count = scan.discovered_count;
                progress.enumeration_ms = scan.enumeration_ms;
                progress.resolve_ms = scan.resolve_ms;
                progress.attributes_ms = scan.attributes_ms;
                progress.elapsed_ms = started.elapsed().as_millis() as u64;
                if last_report.elapsed() >= Duration::from_millis(100) {
                    let _ = app.publish(CoreEvent::DirectoryBrowseProgress(progress.clone()));
                    last_report = Instant::now();
                }
            };
            let mut read = snapshots
                .browse_directory_revision(
                    &root,
                    &directory,
                    directory_revision,
                    &files,
                    allow_names,
                    &mut report,
                )
                .map_err(|error| error.to_string())?;
            let lookup_ms = started.elapsed().as_millis() as u64;
            let mut name_page = None;
            if read.snapshot.names().is_some() {
                let started = Instant::now();
                match snapshots.listing_page(&root, &directory, &read, &query, offset) {
                    Ok(page) => name_page = Some((page, started, started.elapsed())),
                    // A file vanished between enumeration and the first page.
                    // Retry once with the complete scanner before pinning a cursor.
                    Err(BrowseError::Filesystem(crate::files::FsError::Io(error)))
                        if read.needs_validation
                            && error.kind() == std::io::ErrorKind::NotFound =>
                    {
                        read = snapshots
                            .browse_directory_revision(
                                &root,
                                &directory,
                                None,
                                &files,
                                false,
                                &mut report,
                            )
                            .map_err(|error| error.to_string())?;
                    }
                    Err(error) => return Err(error.to_string()),
                }
            }
            if !scanning {
                progress.cache_ms = lookup_ms;
            }
            progress.snapshot_serialize_ms = read.snapshot_serialize_ms;
            progress.snapshot_persist_ms = read.snapshot_persist_ms;
            progress.source = read.source.into();
            let deferred = name_page.is_some();
            if !deferred {
                progress.stage = "sorting".into();
                let _ = app.publish(CoreEvent::DirectoryBrowseProgress(progress.clone()));
            }
            let sort_started = Instant::now();
            let mut search = pinned;
            let page = if let Some((page, attributes_start, elapsed)) = name_page {
                if scanning {
                    progress.sort_ms =
                        attributes_start.duration_since(enumeration_end).as_millis() as u64;
                }
                progress.discovered_count = page.total;
                progress.attributes_ms = elapsed.as_millis() as u64;
                page
            } else if let Some(page) = read.snapshot.unfiltered_page(&query, offset) {
                page
            } else {
                let view = match search.take() {
                    Some(view) => view,
                    None => self.search_assets(
                        &progress.session_id,
                        &root,
                        &directory,
                        &query,
                        read.revision,
                        read.snapshot.assets().expect("complete snapshot"),
                    )?,
                };
                let page = view.page(offset);
                search = Some(view);
                page
            };
            if let Some(assets) = read.snapshot.assets() {
                progress.sort_ms = sort_started.elapsed().as_millis() as u64;
                progress.discovered_count = assets.len();
            }
            progress.stage = if read.error.is_some() {
                "stale"
            } else {
                "ready"
            }
            .into();
            progress.error = read.error;
            progress.elapsed_ms = started.elapsed().as_millis() as u64;
            let _ = app.publish(CoreEvent::DirectoryBrowseProgress(progress.clone()));
            if read.needs_validation {
                let mut background = progress.clone();
                let fallback_root = root.clone();
                let scheduled = app.clone().spawn_blocking(move || {
                    let started = Instant::now();
                    let mut last_report = Instant::now();
                    let result = if deferred {
                        snapshots.complete_listing(&root, &directory, read.epoch, read.revision)
                    } else {
                        snapshots.revalidate_directory(&root, &directory, read.epoch, |scan| {
                            background.stage = "validating".into();
                            background.discovered_count = scan.discovered_count;
                            background.enumeration_ms = scan.enumeration_ms;
                            background.resolve_ms = scan.resolve_ms;
                            background.attributes_ms = scan.attributes_ms;
                            if last_report.elapsed() >= Duration::from_millis(100) {
                                let _ = app.publish(CoreEvent::DirectoryBrowseProgress(
                                    background.clone(),
                                ));
                                last_report = Instant::now();
                            }
                        })
                    };
                    background.elapsed_ms = started.elapsed().as_millis() as u64;
                    match result {
                        Ok(Validation::Updated) => {
                            background.stage = "updated".into();
                            background.replaced_snapshot_revision = Some(read.revision);
                        }
                        Ok(Validation::Unchanged) => background.stage = "ready".into(),
                        Ok(Validation::Superseded) => return,
                        Err(error) => {
                            background.stage = "stale".into();
                            background.error = Some(error.to_string());
                        }
                    }
                    let _ = app.publish(CoreEvent::DirectoryBrowseProgress(background));
                });
                if deferred && scheduled.is_err() {
                    self.snapshots.discard_listing(
                        &fallback_root,
                        &progress.directory,
                        read.epoch,
                        read.revision,
                    );
                }
            }
            Ok(BrowsePage {
                page,
                progress,
                snapshot_revision: Some(search.as_ref().map_or(read.revision, |v| v.revision)),
                directory_revision: read.revision,
                search_status: search.map(|view| view.status),
            })
        }
    }

    pub fn get_directory_tree(&self, session_id: String) -> Result<DirectoryTreeSnapshot, String> {
        if self.runtime.is_stopping() {
            return Err("application is shutting down".into());
        }
        let files = self.files.clone();
        {
            files
                .directory_tree(&session_id)
                .map_err(|error| error.to_string())
        }
    }

    pub fn set_directory_expanded(
        &self,
        session_id: String,
        directory: PathBuf,
        expanded: bool,
    ) -> Result<DirectoryTreeSnapshot, String> {
        if self.runtime.is_stopping() {
            return Err("application is shutting down".into());
        }
        let app = self.runtime.clone();
        let (snapshot, should_load) = self
            .files
            .set_directory_expanded(&session_id, &directory, expanded)
            .map_err(|error| error.to_string())?;
        let _ = app.publish(CoreEvent::DirectoryTreeUpdated(snapshot.clone()));
        if should_load {
            self.directory_tree_queue.enqueue(session_id, directory);
        }
        Ok(snapshot)
    }

    pub fn collapse_directory_tree(
        &self,
        session_id: String,
    ) -> Result<DirectoryTreeSnapshot, String> {
        if self.runtime.is_stopping() {
            return Err("application is shutting down".into());
        }
        let app = self.runtime.clone();
        let snapshot = self
            .files
            .collapse_directory_tree(&session_id)
            .map_err(|error| error.to_string())?;
        let _ = app.publish(CoreEvent::DirectoryTreeUpdated(snapshot.clone()));
        Ok(snapshot)
    }

    pub fn set_active_directory(
        &self,
        session_id: String,
        directory: PathBuf,
    ) -> Result<(), String> {
        self.prepare_active_directory(session_id, directory)?
            .activate();
        Ok(())
    }

    pub fn set_search_directory(
        &self,
        session_id: String,
        directory: PathBuf,
        scope: AssetSearchScope,
    ) -> Result<(), String> {
        let mut prepared = self.prepare_active_directory(session_id.clone(), directory)?;
        if scope == AssetSearchScope::Root {
            prepared.scope.base = self
                .files
                .session_root(&session_id)
                .map_err(|e| e.to_string())?;
        }
        prepared.scope.recursive = scope != AssetSearchScope::Folder;
        prepared.activate();
        Ok(())
    }

    /// Resolve on a worker. Only the winning navigation may retarget the queues.
    pub fn prepare_active_directory(
        &self,
        session_id: String,
        directory: PathBuf,
    ) -> Result<PreparedMediaDirectory, String> {
        if self.runtime.is_stopping() {
            return Err("application is shutting down".into());
        }
        let files = self.files.clone();
        let snapshots = self.snapshots.clone();
        let (session_id, directory) = 'resolved: {
            let root = files
                .session_root(&session_id)
                .map_err(|error| error.to_string())?;
            if snapshots
                .has_directory_snapshot(&root, &directory)
                .map_err(|error| error.to_string())?
            {
                break 'resolved Ok((session_id, directory));
            }
            match files.session_directory(&session_id, Some(&directory)) {
                Ok(directory) => Ok((session_id, directory)),
                // An unreachable NAS is not evidence that the saved directory was
                // deleted. Keep selection and let the browse request show its error.
                Err(crate::files::FsError::Io(error))
                    if error.kind() != std::io::ErrorKind::NotFound =>
                {
                    Ok((session_id, directory))
                }
                Err(error) => Err(error.to_string()),
            }
        }?;
        let mut prepared = self.media_directory(directory);
        prepared.tree = Some((self.directory_tree_queue.clone(), session_id));
        Ok(prepared)
    }

    /// Tag browse has no live filesystem session. Its real directory can be
    /// established as a display scope using the registered root alone.
    pub fn set_tag_display_directory(
        &self,
        root: PathBuf,
        directory: PathBuf,
    ) -> Result<(), String> {
        self.prepare_tag_display_directory(root, directory)?
            .activate();
        Ok(())
    }

    /// Validate registration on a worker without changing the active media directory.
    pub fn prepare_tag_display_directory(
        &self,
        root: PathBuf,
        directory: PathBuf,
    ) -> Result<PreparedMediaDirectory, String> {
        if self.runtime.is_stopping() {
            return Err("application is shutting down".into());
        }
        if !directory.starts_with(&root)
            || directory
                .components()
                .any(|part| part == std::path::Component::ParentDir)
            || !self
                .library
                .roots()
                .map_err(|error| error.to_string())?
                .contains(&root)
        {
            return Err("tag display directory is outside the registered root".into());
        }
        Ok(self.media_directory(directory))
    }

    fn media_directory(&self, directory: PathBuf) -> PreparedMediaDirectory {
        PreparedMediaDirectory {
            scope: crate::resources::MediaScope {
                base: directory.clone(),
                recursive: false,
            },
            directory,
            metadata: self.metadata_queue.clone(),
            previews: self.preview_queue.clone(),
            tree: None,
        }
    }

    pub fn search_directories(
        &self,
        session_id: String,
        search: String,
    ) -> Result<DirectorySearchResult, String> {
        if self.runtime.is_stopping() {
            return Err("application is shutting down".into());
        }
        let files = self.files.clone();
        {
            let root = files
                .session_root(&session_id)
                .map_err(|error| error.to_string())?;
            self.library_index_queue
                .search(&root, &search)
                .map_err(|error| error.to_string())
        }
    }

    /// Retry only missing index work. A second click joins an active scan and
    /// a late retry never invalidates a completed scan or a visible snapshot.
    pub fn retry_search_index(&self, session_id: String) -> Result<(), String> {
        if self.runtime.is_stopping() {
            return Err("application is shutting down".into());
        }
        let root = self
            .files
            .session_root(&session_id)
            .map_err(|error| error.to_string())?;
        if self
            .library
            .root_needs_index(&root)
            .map_err(|error| error.to_string())?
        {
            self.library_index_queue
                .schedule(self.runtime.clone(), root);
        }
        Ok(())
    }

    pub fn refresh_directory(
        &self,
        session_id: String,
        directory: Option<PathBuf>,
    ) -> Result<DirectoryTreeSnapshot, String> {
        if self.runtime.is_stopping() {
            return Err("application is shutting down".into());
        }
        let files = self.files.clone();
        let snapshots = self.snapshots.clone();
        let (tree, root, resolved_directory) = {
            let root = files
                .session_root(&session_id)
                .map_err(|error| error.to_string())?;
            let resolved_directory = files
                .session_directory(&session_id, directory.as_deref())
                .map_err(|error| error.to_string())?;
            snapshots
                .invalidate_directory_snapshots(&resolved_directory)
                .map_err(|error| error.to_string())?;
            let tree = files
                .refresh_directory(&session_id, directory.as_deref())
                .map_err(|error| error.to_string())?;
            Ok::<_, String>((tree, root, resolved_directory))
        }?;
        self.projections
            .invalidate_resource_projections(&resolved_directory)
            .map_err(|error| error.to_string())?;
        self.metadata_queue
            .invalidate_directory(&resolved_directory);
        self.preview_queue.invalidate_directory(&resolved_directory);
        self.library_index_queue
            .refresh(self.runtime.clone(), &root)
            .map_err(|error| error.to_string())?;
        self.directory_tree_queue
            .enqueue(tree.session_id.clone(), root);
        Ok(tree)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppPaths, OxyApp};

    mod search;

    fn host(directory: &std::path::Path) -> OxyApp {
        OxyApp::open(AppPaths {
            data_dir: directory.join("state"),
            preview_dir: directory.join("previews"),
        })
        .unwrap()
        .0
    }

    fn photo(path: &std::path::Path) {
        image::RgbImage::new(8, 6).save(path).unwrap();
    }

    #[test]
    fn preparing_a_tag_directory_does_not_redirect_an_active_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("photos");
        let child = root.join("coast");
        std::fs::create_dir_all(&child).unwrap();
        let path = child.join("shore.jpg");
        photo(&path);
        let app = host(dir.path());
        app.library_service.add_root(&root).unwrap();
        let session = app.browse.open_folder(root.clone()).unwrap();
        app.browse
            .set_active_directory(session.id, root.clone())
            .unwrap();
        let prepare = || {
            app.browse
                .prepare_tag_display_directory(root.clone(), child.clone())
                .unwrap()
        };
        let stale = prepare();
        let current = prepare();
        drop(stale);
        assert!(
            app.metadata_service
                .details(path.clone())
                .unwrap_err()
                .contains("active directory")
        );
        current.activate();
        assert_eq!(
            app.metadata_service
                .details(path.clone())
                .unwrap()
                .details
                .asset
                .path,
            path
        );
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn headless_folder_open_pages_only_direct_photos() {
        let directory = tempfile::tempdir().unwrap();
        let folder = directory.path().join("photos");
        std::fs::create_dir_all(folder.join("child")).unwrap();
        photo(&folder.join("a.jpg"));
        photo(&folder.join("b.jpg"));
        photo(&folder.join("child/nested.jpg"));
        let app = host(directory.path());
        let session = app.browse.open_folder(folder).unwrap();
        let query = AssetQuery {
            page_size: Some(1),
            ..Default::default()
        };
        let first = app
            .browse
            .list_assets(session.id.clone(), None, query.clone(), None, None)
            .unwrap();
        assert_eq!(first.page.total, 2);
        assert_eq!(first.page.items[0].name, "a.jpg");
        assert_eq!(first.page.next_cursor, Some(1));
        let second = app
            .browse
            .list_assets(
                session.id,
                None,
                query,
                first.page.next_cursor,
                first.snapshot_revision,
            )
            .unwrap();
        assert_eq!(second.page.items[0].name, "b.jpg");
        assert!(second.page.next_cursor.is_none());
        assert!(app.shutdown(Duration::from_secs(2)));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn large_name_page_finishes_in_background_without_moving_the_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("photos");
        std::fs::create_dir(&root).unwrap();
        let source = root.join("0000.jpg");
        photo(&source);
        for index in 1..4096 {
            std::fs::hard_link(&source, root.join(format!("{index:04}.jpg"))).unwrap();
        }
        // Some filesystems supply no useful directory size hint.
        if root.metadata().unwrap().len() < 128 * 1024 {
            return;
        }
        let app = host(dir.path());
        let browse = &app.browse;
        let session = browse.open_folder(root.clone()).unwrap();
        let query = AssetQuery {
            page_size: Some(2),
            ..Default::default()
        };
        let start = Instant::now();
        let guard = browse.library.foreground.enter();
        let first = browse
            .list_assets(session.id.clone(), None, query.clone(), None, None)
            .unwrap();
        assert_eq!(first.page.total, 4096);
        assert!(browse.snapshots.tag_warm_assets(&root, &root).is_none());
        drop(guard);
        browse
            .snapshots
            .wait_for_listing(&root, &root, || start.elapsed() > Duration::from_secs(10));
        assert_eq!(
            browse
                .snapshots
                .validated_directory_assets(&root, &root, start)
                .unwrap()
                .len(),
            4096
        );
        let next = browse
            .list_assets(
                session.id,
                None,
                query,
                first.page.next_cursor,
                first.snapshot_revision,
            )
            .unwrap();
        assert_eq!(next.page.items[0].name, "0002.jpg");
        assert_eq!(next.snapshot_revision, first.snapshot_revision);
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn headless_query_intersects_tag_and_metadata_filters() {
        let directory = tempfile::tempdir().unwrap();
        let folder = directory.path().join("photos");
        std::fs::create_dir_all(&folder).unwrap();
        let selected = folder.join("selected.jpg");
        photo(&selected);
        let selected = selected.canonicalize().unwrap();
        photo(&folder.join("other.jpg"));
        let app = host(directory.path());
        let tag = app.tags.create_custom_tag(None, "selected").unwrap();
        app.tags
            .set_asset_tag(std::slice::from_ref(&selected), tag.id, true)
            .unwrap();
        app.metadata_service
            .metadata
            .patch_metadata(
                &selected,
                oxy_media::types::AssetKind::Jpeg,
                &crate::metadata::types::MetadataPatch {
                    rating: Some(Some(4)),
                    ..Default::default()
                },
            )
            .unwrap();
        let session = app.browse.open_folder(folder).unwrap();
        let page = app
            .browse
            .list_assets(
                session.id,
                None,
                AssetQuery {
                    tag_ids: vec![tag.id],
                    minimum_rating: Some(3),
                    ..Default::default()
                },
                None,
                None,
            )
            .unwrap();
        assert_eq!(page.page.total, 1);
        assert_eq!(page.page.items[0].name, "selected.jpg");
        assert_eq!(page.page.items[0].rating, Some(4));
        assert!(app.shutdown(Duration::from_secs(2)));
    }

    #[test]
    fn current_person_query_intersects_tags_and_pages_distinct_photos() {
        use crate::people::types::*;
        let directory = tempfile::tempdir().unwrap();
        let folder = directory.path().join("photos");
        std::fs::create_dir(&folder).unwrap();
        let folder = folder.canonicalize().unwrap();
        let app = host(directory.path());
        let person = app
            .person_service
            .people
            .save_global_person(&SaveGlobalPerson {
                id: None,
                display_name: "Ada".into(),
                expected_revision: 0,
                request_id: "person".into(),
            })
            .unwrap();
        let tag = app.tags.create_custom_tag(None, "selected").unwrap();
        let mut tuples = Vec::new();
        for name in ["a.jpg", "b.jpg", "c.jpg"] {
            let path = folder.join(name);
            photo(&path);
            let asset = app.person_service.tuple_asset(path.clone()).unwrap();
            // Two faces in one photo still contribute one browsing result.
            for index in 0..if name == "a.jpg" { 2 } else { 1 } {
                tuples.push(
                    app.person_service
                        .save_tuple_geometry(SavePersonTupleGeometry {
                            folder_path: folder.clone(),
                            asset_path: path.clone(),
                            instance_id: None,
                            expected_revision: 0,
                            source_revision: format!(
                                "{}:{}",
                                asset.size_bytes, asset.modified_at_ms
                            ),
                            face_box: Some([0.1 + f64::from(index) * 0.4, 0.1, 0.2, 0.2]),
                            body_box: None,
                            request_id: format!("geometry:{name}:{index}"),
                        })
                        .unwrap(),
                );
            }
            if name != "c.jpg" {
                app.tags.set_asset_tag(&[path], tag.id, true).unwrap();
            }
        }
        let workspace = app.person_service.workspace(folder.clone()).unwrap();
        app.person_service
            .review_tuples(ReviewPersonTuples {
                folder_path: folder.clone(),
                workspace_revision: workspace.revision,
                tuples,
                person_id: person.id.clone(),
                decision: PersonReviewDecision::Belongs,
                replace_confirmed: false,
                request_id: "review".into(),
            })
            .unwrap();
        let session = app.browse.open_folder(folder).unwrap();
        let query = AssetQuery {
            person_tuple_filter: Some(PersonTupleFilter {
                group_id: format!("person:{}", person.id),
                decision: Some(PersonReviewDecision::Belongs),
            }),
            tag_ids: vec![tag.id],
            page_size: Some(1),
            ..Default::default()
        };
        let first = app
            .browse
            .list_assets(session.id.clone(), None, query.clone(), None, None)
            .unwrap();
        assert_eq!(first.page.total, 2);
        assert_eq!(first.page.items[0].name, "a.jpg");
        let second = app
            .browse
            .list_assets(
                session.id,
                None,
                query,
                first.page.next_cursor,
                first.snapshot_revision,
            )
            .unwrap();
        assert_eq!(second.page.items[0].name, "b.jpg");
        assert!(second.page.next_cursor.is_none());
        assert!(app.shutdown(Duration::from_secs(3)));
    }
}
