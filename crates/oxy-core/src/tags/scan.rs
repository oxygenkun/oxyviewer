//! Application-owned directory discovery and bounded tag metadata work.
use super::{
    observations::{EmbeddedInput, TagCollector},
    types::TagScanStatus,
    xmp_sync::TagXmpSync,
};
use crate::{
    browse::{snapshots::BrowseSnapshots, types::AssetSummary},
    events::CoreEvent,
    jobs::{CancellationToken, ForegroundGate},
    runtime::CoreRuntime,
};
use parking_lot::{Condvar, Mutex};
use std::{
    collections::{HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

pub struct TagScanService {
    pub(crate) runtime: CoreRuntime,
    pub(crate) collector: Arc<TagCollector>,
    pub(crate) snapshots: Arc<BrowseSnapshots>,
    pub(crate) foreground: Arc<ForegroundGate>,
    pub(crate) tag_sync: Arc<TagXmpSync>,
    pub(crate) manual: Mutex<ManualScan>,
    pub(crate) manual_changed: Condvar,
    pub(crate) warm: Mutex<WarmScan>,
}

#[derive(Default)]
pub(crate) struct ManualScan {
    status: TagScanStatus,
    cancel: CancellationToken,
    admitted_until: Option<Instant>,
}

type WarmRequest = (PathBuf, PathBuf, u64);

#[derive(Default)]
pub(crate) struct WarmScan {
    pending: Option<WarmRequest>,
    running: bool,
    active: Option<WarmRequest>,
    last: Option<WarmRequest>,
}

impl WarmScan {
    fn replace(&mut self, request: WarmRequest) {
        if self.active.as_ref() == Some(&request) {
            return;
        }
        // A worker may already have broken out of its photo loop. Only
        // taking the next request can make a cancelled pass active again.
        self.active = None;
        self.pending = (self.last.as_ref() != Some(&request)).then_some(request);
    }
}

impl TagScanService {
    pub fn status(&self) -> TagScanStatus {
        self.manual.lock().status.clone()
    }

    pub fn cancel(&self) {
        let mut state = self.manual.lock();
        if state.status.running {
            state.cancel.cancel();
            state.status.cancelled = true;
            state.status.paused = false;
            self.manual_changed.notify_all();
        }
    }

    pub fn set_paused(&self, paused: bool) {
        {
            let mut state = self.manual.lock();
            if !state.status.running || state.status.cancelled || state.status.paused == paused {
                return;
            }
            state.status.paused = paused;
            state.admitted_until = None;
            self.manual_changed.notify_all();
        }
        self.publish();
    }

    pub(crate) fn wake_on_stop(self: &Arc<Self>) {
        let scan = Arc::downgrade(self);
        self.runtime.on_stop(move || {
            if let Some(scan) = scan.upgrade() {
                let _state = scan.manual.lock();
                scan.manual_changed.notify_all();
            }
        });
    }

    fn manual_checkpoint(&self, cancelled: &impl Fn() -> bool) {
        loop {
            let mut state = self.manual.lock();
            while state.status.paused && !cancelled() {
                self.manual_changed.wait(&mut state);
            }
            if cancelled() || state.admitted_until.is_some_and(|end| Instant::now() < end) {
                return;
            }
            state.admitted_until = None;
            drop(state);
            let admitted_until = self.foreground.admit_scan_slice(cancelled);
            let mut state = self.manual.lock();
            if !state.status.paused {
                state.admitted_until = admitted_until;
                return;
            }
        }
    }

    pub fn start(self: &Arc<Self>, root: Option<PathBuf>) -> Result<(), String> {
        let (registered, revision) = self.snapshots.tag_scan_roots()?;
        let mut roots = registered.clone();
        if let Some(root) = root {
            roots.retain(|path| *path == root);
            if roots.is_empty() {
                return Err("tag scan root is no longer registered".into());
            }
        }
        roots.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
        let mut state = self.manual.lock();
        if state.status.running {
            return Ok(());
        }
        *state = ManualScan {
            status: TagScanStatus {
                running: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let cancel = state.cancel.clone();
        drop(state);
        let service = Arc::clone(self);
        let result = self.runtime.spawn_named("oxy-tag-scan".into(), move || {
            service.run(roots, registered, revision, cancel);
        });
        if let Err(error) = result {
            self.manual.lock().status.running = false;
            return Err(error.to_string());
        }
        Ok(())
    }

    /// Replace queued automatic work when the user visits another directory.
    /// The active worker checks for a replacement between photos.
    pub fn warm(
        self: &Arc<Self>,
        root: PathBuf,
        directory: PathBuf,
        snapshot_revision: u64,
    ) -> Result<(), String> {
        let mut state = self.warm.lock();
        if self.runtime.is_stopping() {
            return Ok(());
        }
        state.replace((root, directory, snapshot_revision));
        if state.running || state.pending.is_none() {
            return Ok(());
        }
        state.running = true;
        drop(state);
        let service = Arc::clone(self);
        if let Err(error) = self
            .runtime
            .spawn_named("oxy-tag-warm".into(), move || service.run_warm())
        {
            self.warm.lock().running = false;
            return Err(error.to_string());
        }
        Ok(())
    }

    pub fn stop_warming(&self) {
        let mut state = self.warm.lock();
        state.pending = None;
        state.active = None;
    }

    fn run_warm(&self) {
        loop {
            let request = {
                let mut state = self.warm.lock();
                let Some(request) = state.pending.take() else {
                    state.running = false;
                    state.active = None;
                    return;
                };
                state.active = Some(request.clone());
                request
            };
            let (root, directory, _) = &request;
            let cancelled = || self.runtime.is_stopping() || self.warm.lock().active.is_none();
            // The first page may precede the full listing. Wait without a
            // warm-queue or database lock so navigation can supersede us.
            self.foreground.wait_for_background_or_cancel(&cancelled);
            self.snapshots.wait_for_listing(root, directory, cancelled);
            if !cancelled()
                && let Some(assets) = self.snapshots.tag_warm_assets(root, directory)
                && let Ok(revision) = self.collector.roots_revision()
            {
                self.collect_directory(
                    directory,
                    &assets,
                    EmbeddedInput::Deferred,
                    revision,
                    &cancelled,
                    None,
                );
                self.collect_directory(
                    directory,
                    &assets,
                    EmbeddedInput::Read,
                    revision,
                    &cancelled,
                    None,
                );
                let mut state = self.warm.lock();
                if !self.runtime.is_stopping() && state.active.is_some() {
                    state.last = state.active.take();
                }
            }
        }
    }

    fn run(
        &self,
        roots: Vec<PathBuf>,
        registered: Vec<PathBuf>,
        revision: u64,
        cancel: CancellationToken,
    ) {
        let cancelled = || cancel.is_cancelled() || self.runtime.is_stopping();
        let checkpoint = || self.manual_checkpoint(&cancelled);
        let mut seen = HashSet::new();
        let mut discovered = Vec::new();
        let mut last_report = Instant::now();
        for root in roots {
            let mut pending = VecDeque::from([root.clone()]);
            while let Some(directory) = pending.pop_front() {
                checkpoint();
                if cancelled() || self.collector.roots_revision().ok() != Some(revision) {
                    cancel.cancel();
                    break;
                }
                if !seen.insert(directory.clone()) {
                    continue;
                }

                let result = self.snapshots.scan_tag_directory(
                    &root,
                    &directory,
                    revision,
                    &cancelled,
                    &checkpoint,
                );
                let children = match result {
                    Ok(Some(scan)) => {
                        self.collect_directory(
                            &directory,
                            &scan.assets,
                            EmbeddedInput::Deferred,
                            revision,
                            &cancelled,
                            Some(&mut last_report),
                        );
                        discovered.push((root.clone(), directory.clone()));
                        scan.children.map(|entries| entries.children)
                    }
                    Ok(None) if !cancelled() => {
                        crate::files::scan_tag_children(&directory, &cancelled, &checkpoint)
                            .map(|entries| entries.children)
                    }
                    Ok(None) => break,
                    Err(_) if cancelled() => break,
                    Err(_) => {
                        self.manual.lock().status.failed += 1;
                        continue;
                    }
                };
                checkpoint();
                if cancelled() {
                    break;
                }
                match children {
                    Ok(children) => {
                        if self
                            .snapshots
                            .retire_missing_tag_branches(
                                &root,
                                &directory,
                                &children,
                                (&registered, revision),
                                &cancelled,
                                &checkpoint,
                            )
                            .is_err()
                        {
                            self.manual.lock().status.failed += 1;
                        }
                        pending.extend(children);
                    }
                    Err(_) if cancelled() => break,
                    Err(_) => {
                        self.manual.lock().status.failed += 1;
                    }
                }
            }
            if cancelled() {
                break;
            }
        }
        checkpoint();
        if !cancelled() {
            {
                let mut state = self.manual.lock();
                state.status.reading_embedded = true;
                state.status.processed = 0;
            }
            self.publish();
            last_report = Instant::now();
            for (root, directory) in discovered {
                if cancelled() || self.collector.roots_revision().ok() != Some(revision) {
                    cancel.cancel();
                    break;
                }
                if let Some(assets) = self.snapshots.tag_warm_assets(&root, &directory) {
                    self.collect_directory(
                        &directory,
                        &assets,
                        EmbeddedInput::Read,
                        revision,
                        &cancelled,
                        Some(&mut last_report),
                    );
                }
            }
        }
        let mut state = self.manual.lock();
        state.status.running = false;
        state.status.paused = false;
        state.status.cancelled |= cancelled();
        drop(state);
        self.publish();
    }

    fn collect_directory(
        &self,
        directory: &Path,
        assets: &[AssetSummary],
        input: EmbeddedInput<'_>,
        revision: u64,
        cancelled: &impl Fn() -> bool,
        mut report: Option<&mut Instant>,
    ) {
        let mut mirror = false;
        let mut tag_changes = false;
        for asset in assets {
            if asset.kind == oxy_media::types::AssetKind::Video {
                continue;
            }
            if report.is_some() {
                self.manual_checkpoint(cancelled);
            } else {
                self.foreground.wait_for_background_or_cancel(cancelled);
            }
            if cancelled() {
                break;
            }
            let result = self
                .collector
                .collect(asset, input, None, revision, cancelled);
            if let Some(last) = report.as_deref_mut() {
                let mut state = self.manual.lock();
                if !cancelled() {
                    state.status.processed += 1;
                    state.status.failed +=
                        usize::from(result.as_ref().map_or(true, |outcome| outcome.failed));
                }
                drop(state);
                if last.elapsed() >= Duration::from_millis(200) {
                    self.publish();
                    *last = Instant::now();
                }
            }
            if let Ok(result) = result {
                mirror |= result.mirror_pending;
                tag_changes |= result.assignments_changed;
            }
        }
        if mirror {
            self.tag_sync.schedule();
        }
        if tag_changes {
            let _ = self
                .runtime
                .publish(CoreEvent::TagAssignmentsScanned(directory.to_owned()));
        }
    }

    fn publish(&self) {
        let _ = self
            .runtime
            .publish(CoreEvent::TagScanProgress(self.status()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{AppPaths, OxyApp},
        browse::types::AssetQuery,
        metadata::write_sidecar,
        storage::Store,
    };
    use oxy_media::types::EditableMetadata;

    fn jpeg(path: &Path, keyword: &str) {
        image::RgbImage::new(6, 6).save(path).unwrap();
        let image = std::fs::read(path).unwrap();
        let xml = format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:tiff="http://ns.adobe.com/tiff/1.0/" tiff:Model="Scan Camera"><dc:subject><rdf:Bag><rdf:li>{keyword}</rdf:li></rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta>"#
        );
        let mut packet = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
        packet.extend_from_slice(xml.as_bytes());
        let mut with_xmp = vec![0xff, 0xd8, 0xff, 0xe1];
        with_xmp.extend_from_slice(&((packet.len() + 2) as u16).to_be_bytes());
        with_xmp.extend_from_slice(&packet);
        with_xmp.extend_from_slice(&image[2..]);
        std::fs::write(path, with_xmp).unwrap();
    }

    fn wait_until(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while !condition() {
            assert!(Instant::now() < deadline, "tag scan timed out");
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    #[test]
    fn tag_presence_filters_assigned_and_embedded_tags_before_paging() {
        use crate::browse::types::TagPresence;
        let base = tempfile::tempdir().unwrap();
        let root = base.path().canonicalize().unwrap().join("photos");
        std::fs::create_dir(&root).unwrap();
        jpeg(&root.join("a.jpg"), "embedded");
        for name in ["b.jpg", "c.jpg", "d.jpg"] {
            image::RgbImage::new(6, 6).save(root.join(name)).unwrap();
        }
        let (app, events) = OxyApp::open(AppPaths {
            data_dir: base.path().join("data"),
            preview_dir: base.path().join("cache"),
        })
        .unwrap();
        app.browse.library.add_root(&root).unwrap();
        let session = app.files.restore_registered_folder(root.clone());
        let tag = app.tags.create_custom_tag(None, "Trip").unwrap();
        app.tags
            .set_asset_tag(&[root.join("b.jpg")], tag.id, true)
            .unwrap();
        let list = |tag_presence, cursor, revision| {
            let query = AssetQuery {
                tag_presence,
                page_size: Some(1),
                ..Default::default()
            };
            app.browse
                .list_assets(session.id.clone(), None, query, cursor, revision)
                .unwrap()
        };
        assert_eq!(list(TagPresence::All, None, None).page.total, 4);
        assert_eq!(list(TagPresence::Tagged, None, None).page.total, 1);
        assert_eq!(list(TagPresence::Untagged, None, None).page.total, 3);
        app.tag_scan.start(Some(root.clone())).unwrap();
        wait_until(|| !app.tag_scan.status().running);
        assert!(
            events.try_iter().any(
                |event| matches!(event, CoreEvent::TagAssignmentsScanned(path) if path == root)
            )
        );
        for (mode, names) in [
            (TagPresence::Tagged, ["a.jpg", "b.jpg"]),
            (TagPresence::Untagged, ["c.jpg", "d.jpg"]),
        ] {
            let first = list(mode, None, None);
            assert_eq!(first.page.total, 2);
            assert_eq!(first.page.items[0].name, names[0]);
            let second = list(mode, first.page.next_cursor, first.snapshot_revision);
            assert_eq!(second.page.items[0].name, names[1]);
            assert!(second.page.next_cursor.is_none());
        }
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn returning_to_an_interrupted_warm_restarts_the_pass() {
        let root = PathBuf::from("photos");
        let first = (root.clone(), root.join("a"), 1);
        let mut state = WarmScan {
            running: true,
            active: Some(first.clone()),
            ..WarmScan::default()
        };
        state.replace(first.clone());
        assert!(state.pending.is_none());
        assert_eq!(state.active.as_ref(), Some(&first));
        state.replace((root.clone(), root.join("b"), 2));
        assert!(state.active.is_none());
        state.replace(first.clone());
        assert_eq!(state.pending.as_ref(), Some(&first));
        assert!(state.active.is_none());
        state.last = Some(first.clone());
        state.replace((root.clone(), root.join("a"), 3));
        assert_eq!(state.pending.as_ref().unwrap().2, 3);
        state.replace(first);
        assert!(state.pending.is_none());
    }

    #[test]
    fn returning_to_a_completed_warm_stops_other_directory_reads() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().canonicalize().unwrap().join("photos");
        std::fs::create_dir(&root).unwrap();
        jpeg(&root.join("photo.jpg"), "skip-me");
        let (app, _) = OxyApp::open(AppPaths::from_roots(
            base.path().join("data"),
            base.path().join("cache"),
        ))
        .unwrap();
        app.browse.library.add_root(&root).unwrap();
        let session = app.files.restore_registered_folder(root.clone());
        let page = app
            .browse
            .list_assets(session.id, None, AssetQuery::default(), None, None)
            .unwrap();
        let completed = (root.clone(), root.join("a"), 1);
        app.tag_scan.warm.lock().last = Some(completed.clone());
        let foreground = app.browse.library.foreground.enter_continuation();
        app.tag_scan
            .warm(root.clone(), root.clone(), page.snapshot_revision.unwrap())
            .unwrap();
        wait_until(|| app.tag_scan.warm.lock().active.is_some());
        app.tag_scan.warm(root, completed.1.clone(), 1).unwrap();
        drop(foreground);
        wait_until(|| !app.tag_scan.warm.lock().running);
        assert_eq!(app.browse.tag_tree().unwrap().count, 0);
        assert_eq!(app.tag_scan.warm.lock().last.as_ref(), Some(&completed));
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn cancelling_a_deferred_warm_does_not_need_the_library_reader() {
        let base = tempfile::tempdir().unwrap();
        let root = base.path().canonicalize().unwrap().join("photos");
        std::fs::create_dir(&root).unwrap();
        jpeg(&root.join("photo.jpg"), "embedded");
        let (app, _) = OxyApp::open(AppPaths {
            data_dir: base.path().join("data"),
            preview_dir: base.path().join("cache"),
        })
        .unwrap();
        app.browse.library.add_root(&root).unwrap();
        let session = app.files.restore_registered_folder(root.clone());
        let page = app
            .browse
            .list_assets(session.id, None, AssetQuery::default(), None, None)
            .unwrap();
        let foreground = app.browse.library.foreground.enter();
        let reader = app.browse.library.read_connection();
        app.tag_scan
            .warm(root.clone(), root, page.snapshot_revision.unwrap())
            .unwrap();
        wait_until(|| app.tag_scan.warm.lock().active.is_some());
        app.tag_scan.stop_warming();
        wait_until(|| !app.tag_scan.warm.lock().running);
        assert!(app.tag_scan.warm.lock().last.is_none());
        drop(reader);
        drop(foreground);
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn manual_tag_scan_yields_then_progresses_during_continuous_browsing() {
        let base = tempfile::tempdir().unwrap();
        let base = base.path().canonicalize().unwrap();
        let root = base.join("photos");
        std::fs::create_dir(&root).unwrap();
        jpeg(&root.join("photo.jpg"), "embedded");
        // A per-entry wait would consume over 19 s just listing these names.
        for i in 0..64 {
            std::fs::write(root.join(format!("{i}.txt")), b"notes").unwrap();
        }
        let (app, _) =
            OxyApp::open(AppPaths::from_roots(base.join("data"), base.join("cache"))).unwrap();
        app.browse.library.add_root(&root).unwrap();
        let foreground = app.browse.library.foreground.enter_continuation();
        let started = Instant::now();
        app.tag_scan.start(Some(root)).unwrap();
        wait_until(|| !app.tag_scan.status().running);
        assert!(started.elapsed() >= ForegroundGate::QUIET_PERIOD);
        let status = app.tag_scan.status();
        assert_eq!((status.processed, status.failed), (1, 0));
        assert!(status.reading_embedded && !status.cancelled);
        assert_eq!(app.browse.tag_tree().unwrap().count, 1);
        drop(foreground);
        assert!(app.shutdown(Duration::from_secs(4)));
    }

    #[test]
    fn paused_scan_resumes_and_shutdown_wakes_a_paused_worker() {
        let base = tempfile::tempdir().unwrap();
        let base = base.path().canonicalize().unwrap();
        let root = base.join("photos");
        std::fs::create_dir(&root).unwrap();
        jpeg(&root.join("photo.jpg"), "embedded");
        let (app, _) = OxyApp::open(AppPaths {
            data_dir: base.join("data"),
            preview_dir: base.join("cache"),
        })
        .unwrap();
        app.browse.library.add_root(&root).unwrap();
        let foreground = app.browse.library.foreground.enter();
        app.tag_scan.start(Some(root.clone())).unwrap();
        app.tag_scan.set_paused(true);
        drop(foreground);
        wait_until(|| !app.browse.library.foreground.is_busy());
        let status = app.tag_scan.status();
        assert!(status.paused && status.running);
        assert_eq!(status.processed, 0);
        assert_eq!(app.browse.tag_tree().unwrap().count, 0);

        app.tag_scan.set_paused(false);
        wait_until(|| !app.tag_scan.status().running);
        assert_eq!(app.tag_scan.status().processed, 1);
        assert_eq!(app.browse.tag_tree().unwrap().count, 1);

        let foreground = app.browse.library.foreground.enter();
        app.tag_scan.start(Some(root.clone())).unwrap();
        app.tag_scan.set_paused(true);
        app.tag_scan.cancel();
        wait_until(|| !app.tag_scan.status().running);
        assert!(app.tag_scan.status().cancelled);
        assert!(!app.tag_scan.status().paused);

        app.tag_scan.start(Some(root)).unwrap();
        app.tag_scan.set_paused(true);
        drop(foreground);
        assert!(app.shutdown(Duration::from_secs(4)));
        assert!(!app.tag_scan.status().running);
    }

    #[test]
    fn tag_folder_tree_shows_matching_roots_and_only_compacts_empty_single_branches() {
        use crate::browse::types::{
            AssetSort, SortDirection, TagBrowseItem, TagBrowseQuery, TagFolderLayout,
        };

        let base = tempfile::tempdir().unwrap();
        let base = base.path().canonicalize().unwrap();
        let root = base.join("z-photos");
        let empty_root = base.join("a-empty");
        for dir in [
            "chain/middle/leaf",
            "with-file/inner",
            "branched/inner",
            "branched/empty",
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::fs::create_dir(&empty_root).unwrap();
        for dir in ["chain/middle/leaf", "with-file/inner", "branched/inner"] {
            jpeg(&root.join(dir).join("photo.jpg"), "embedded");
        }
        std::fs::write(root.join("with-file/notes.txt"), b"notes").unwrap();
        let (app, _) = OxyApp::open(AppPaths {
            data_dir: base.join("data"),
            preview_dir: base.join("cache"),
        })
        .unwrap();
        app.browse.library.add_root(&root).unwrap();
        app.browse.library.add_root(&empty_root).unwrap();
        app.tag_scan.start(None).unwrap();
        wait_until(|| !app.tag_scan.status().running);
        assert_eq!(app.tag_scan.status().failed, 0);
        let tree = app.browse.tag_tree().unwrap();
        assert_eq!(tree.roots, [root.clone(), empty_root]);
        let page = |layout, directory: Option<PathBuf>, tag: Option<&str>| {
            app.browse
                .tag_page(
                    TagBrowseQuery {
                        revision: tree.revision.clone(),
                        tag_key: tag.map(str::to_owned),
                        root: directory.as_ref().map(|_| root.clone()),
                        directory,
                        sort: AssetSort::Name,
                        direction: SortDirection::Ascending,
                        layout,
                        ..Default::default()
                    },
                    0,
                )
                .unwrap()
        };
        let folders = |layout, directory| {
            page(layout, directory, Some("embedded"))
                .items
                .into_iter()
                .map(|item| match item {
                    TagBrowseItem::Folder { folder } => (folder.name, folder.path, folder.count),
                    TagBrowseItem::Asset { .. } => panic!("expected folder"),
                })
                .collect::<Vec<_>>()
        };
        let all = page(TagFolderLayout::Tree, None, None);
        assert_eq!(all.total, 1);
        assert_eq!(
            folders(TagFolderLayout::Tree, None),
            [("z-photos".into(), root.clone(), 3)]
        );
        let missing = page(TagFolderLayout::Tree, None, Some("missing"));
        assert_eq!(missing.total, 0);
        assert!(missing.items.is_empty());
        assert!(missing.next_cursor.is_none());
        assert_eq!(
            folders(TagFolderLayout::Tree, Some(root.clone())),
            [
                ("branched".into(), root.join("branched"), 1),
                (
                    "chain / middle / leaf".into(),
                    root.join("chain/middle/leaf"),
                    1
                ),
                ("with-file".into(), root.join("with-file"), 1),
            ]
        );
        assert_eq!(folders(TagFolderLayout::Flat, None).len(), 3);
        let leaf = page(
            TagFolderLayout::Tree,
            Some(root.join("chain/middle/leaf")),
            Some("embedded"),
        );
        assert_eq!(leaf.photo_count, 1);
        assert!(app.shutdown(Duration::from_secs(4)));
    }

    #[test]
    fn tag_scan_commits_all_sidecars_before_caching_embedded_details() {
        let base = tempfile::tempdir().unwrap();
        let base = base.path().canonicalize().unwrap();
        let root = base.join("photos");
        let nested = root.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        let photo = root.join("first.jpg");
        let other = nested.join("second.jpg");
        for path in [&photo, &other] {
            jpeg(path, "embedded");
            write_sidecar(
                path,
                &EditableMetadata {
                    keywords: vec!["XMP".into()],
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let open = || {
            OxyApp::open(AppPaths {
                data_dir: base.join("data"),
                preview_dir: base.join("previews"),
            })
            .unwrap()
            .0
        };
        let app = open();
        app.browse.library.add_root(&root).unwrap();
        app.browse.library.write().execute_batch(
            "CREATE TEMP TRIGGER require_all_sidecars BEFORE INSERT ON embedded_metadata_cache
             WHEN (SELECT COUNT(sidecar_version) FROM tag_observations) != 2
             BEGIN SELECT RAISE(ABORT, 'embedded metadata committed before both XMP sidecars'); END;",
        ).unwrap();
        app.tag_scan.start(Some(root.clone())).unwrap();
        wait_until(|| !app.tag_scan.status().running);
        assert_eq!(app.tag_scan.status().processed, 2);
        assert_eq!(app.tag_scan.status().failed, 0);
        {
            let db = app.browse.library.write();
            let cameras: usize = db
                .query_row(
                    "SELECT COUNT(*) AS cameras FROM embedded_metadata_cache
                 WHERE json_extract(facts, '$.capture.cameraModel')='Scan Camera'",
                    [],
                    |row| row.get("cameras"),
                )
                .unwrap();
            assert_eq!(cameras, 2);
            // Mark the cached fact so the next details request proves it
            // reused SQLite after a restart, even with a new sidecar version.
            db.execute(
                "UPDATE embedded_metadata_cache SET facts=json_set(facts, '$.capture.cameraModel', 'Cached Camera')
                 WHERE path=?1",
                [photo.to_string_lossy()],
            ).unwrap();
            // The source is unchanged, but the second photo was read by
            // version 2, before capture and AF shared vendor identification.
            db.execute(
                "UPDATE embedded_metadata_cache SET
                 source_revision='2:' || substr(source_revision, instr(source_revision, ':') + 1),
                 facts=json_set(facts, '$.capture.cameraModel', 'Stale Camera')
                 WHERE path=?1",
                [other.to_string_lossy()],
            )
            .unwrap();
        }
        assert!(app.shutdown(Duration::from_secs(4)));
        drop(app);

        let app = open();
        app.tag_scan.start(Some(root.clone())).unwrap();
        wait_until(|| !app.tag_scan.status().running);
        assert_eq!(app.tag_scan.status().failed, 0);
        write_sidecar(
            &photo,
            &EditableMetadata {
                rating: Some(4),
                ..Default::default()
            },
        )
        .unwrap();
        app.browse
            .set_tag_display_directory(root.clone(), nested)
            .unwrap();
        let refreshed = app.metadata_service.details(other).unwrap().details;
        assert_eq!(
            refreshed.capture_metadata.camera_model.as_deref(),
            Some("Scan Camera")
        );
        assert_eq!(refreshed.metadata.keywords, ["XMP"]);

        let replacement = root.join("replacement.jpg");
        app.browse
            .set_tag_display_directory(root.clone(), root)
            .unwrap();
        let details = app.metadata_service.details(photo.clone()).unwrap().details;
        assert_eq!(
            details.capture_metadata.camera_model.as_deref(),
            Some("Cached Camera")
        );
        assert_eq!(details.metadata.rating, Some(4));
        assert_eq!(details.width, Some(6));
        jpeg(&replacement, "new embedded");
        std::fs::rename(&replacement, &photo).unwrap();
        let details = app.metadata_service.details(photo).unwrap().details;
        assert_eq!(
            details.capture_metadata.camera_model.as_deref(),
            Some("Scan Camera")
        );
        assert_eq!(details.embedded_keywords, ["new embedded"]);
        assert_eq!(details.metadata.rating, Some(4));
        assert!(app.shutdown(Duration::from_secs(4)));
    }

    #[test]
    fn tag_scan_warm_details_and_restart_share_observations() {
        let base = tempfile::tempdir().unwrap();
        let base_path = base.path().canonicalize().unwrap();
        let root = base_path.join("photos");
        let warm_dir = root.join("warm");
        let detail_dir = root.join("detail");
        let manual_dir = root.join("manual");
        for path in [&warm_dir, &detail_dir, &manual_dir] {
            std::fs::create_dir_all(path).unwrap();
        }
        let warm = warm_dir.join("a.jpg");
        let details = detail_dir.join("b.jpg");
        let manual = manual_dir.join("c.jpg");
        for path in [&warm, &details, &manual] {
            jpeg(path, "embedded-only");
            write_sidecar(
                path,
                &EditableMetadata {
                    keywords: vec!["Coast".into()],
                    hierarchical_keywords: vec!["Places|Coast".into()],
                    ..Default::default()
                },
            )
            .unwrap();
        }
        let data_dir = base_path.join("data");
        let preview_dir = base_path.join("previews");
        let open = || {
            OxyApp::open(AppPaths {
                data_dir: data_dir.clone(),
                preview_dir: preview_dir.clone(),
            })
            .unwrap()
            .0
        };
        let app = open();
        // Register without queuing a recursive index so the first two reads
        // can prove discovery through ordinary snapshot membership.
        app.browse.library.add_root(&root).unwrap();
        let session = app.files.restore_registered_folder(root.clone());
        for directory in [&warm_dir, &detail_dir] {
            app.browse
                .list_assets(
                    session.id.clone(),
                    Some(directory.clone()),
                    AssetQuery::default(),
                    None,
                    None,
                )
                .unwrap();
        }
        let ordinary = app
            .browse
            .snapshots
            .tag_warm_assets(&root, &warm_dir)
            .unwrap();
        assert_eq!(ordinary[0].path, warm);
        app.browse
            .set_active_directory(session.id, warm_dir.clone())
            .unwrap();
        app.tag_scan.warm(root.clone(), warm_dir, 1).unwrap();
        app.browse
            .set_tag_display_directory(root.clone(), detail_dir.clone())
            .unwrap();
        let result = app.metadata_service.details(details).unwrap();
        assert_eq!(result.details.embedded_keywords, ["embedded-only"]);
        wait_until(|| {
            let tree = app.browse.tag_tree().unwrap();
            tree.count == 2
                && tree
                    .nodes
                    .iter()
                    .any(|node| node.key == "embedded-only" && node.count == 2)
                && tree
                    .nodes
                    .iter()
                    .any(|node| node.key == "places|coast" && node.count == 2)
        });
        {
            let db = app.browse.library.read_connection();
            let versions: (usize, usize) = db.query_row(
                "SELECT COUNT(source_version) AS embedded,COUNT(sidecar_version) AS sidecars FROM tag_observations",
                [], |row| Ok((row.get("embedded")?, row.get("sidecars")?)),
            ).unwrap();
            assert_eq!(versions, (2, 2));
        }
        app.tag_scan.start(Some(root.clone())).unwrap();
        wait_until(|| !app.tag_scan.status().running);
        assert_eq!(app.tag_scan.status().processed, 3);
        assert_eq!(app.tag_scan.status().failed, 0);
        assert_eq!(app.browse.tag_tree().unwrap().count, 3);
        assert!(app.shutdown(Duration::from_secs(4)));
        drop(app);

        let offline = base_path.join("offline");
        std::fs::rename(&root, &offline).unwrap();
        let app = open();
        let tree = app.browse.tag_tree().unwrap();
        app.browse
            .set_tag_display_directory(root.clone(), detail_dir)
            .unwrap();
        assert!(app.browse.set_tag_display_directory(root, offline).is_err());
        assert_eq!(tree.count, 3);
        assert!(
            tree.nodes
                .iter()
                .any(|node| node.key == "embedded-only" && node.count == 3)
        );
        assert!(
            tree.nodes
                .iter()
                .any(|node| node.key == "places|coast" && node.count == 3)
        );
        app.tag_scan.start(None).unwrap();
        wait_until(|| !app.tag_scan.status().running);
        assert!(app.tag_scan.status().failed >= 1);
        assert_eq!(app.browse.tag_tree().unwrap().count, 3);
        assert!(app.shutdown(Duration::from_secs(4)));
    }

    #[test]
    fn tag_scan_cancels_retries_and_retires_confirmed_removals() {
        let base = tempfile::tempdir().unwrap();
        let base = base.path().canonicalize().unwrap();
        let root = base.join("root");
        let nested = root.join("nested");
        std::fs::create_dir_all(&nested).unwrap();
        let photo = nested.join("photo.jpg");
        jpeg(&photo, "retained");
        let tags = EditableMetadata {
            keywords: vec!["sidecar".into()],
            ..Default::default()
        };
        write_sidecar(&photo, &tags).unwrap();
        let (app, _) = OxyApp::open(AppPaths {
            data_dir: base.join("data"),
            preview_dir: base.join("cache"),
        })
        .unwrap();
        app.browse.library.add_root(&root).unwrap();
        let foreground = app.browse.library.foreground.enter();
        app.tag_scan.start(None).unwrap();
        app.tag_scan.cancel();
        drop(foreground);
        wait_until(|| !app.tag_scan.status().running);
        assert!(app.tag_scan.status().cancelled);
        assert_eq!(app.browse.tag_tree().unwrap().count, 0);
        app.tag_scan.start(None).unwrap();
        wait_until(|| !app.tag_scan.status().running);
        assert_eq!(app.tag_scan.status().processed, 1);
        assert_eq!(app.browse.tag_tree().unwrap().count, 1);

        // A readable photo with a sidecar I/O/encoding failure retains the
        // previous assignment. The failed version is not marked complete.
        std::fs::write(crate::files::sidecar_path(&photo), [0xff, 0xfe, 0x80]).unwrap();
        app.tag_scan.start(None).unwrap();
        wait_until(|| !app.tag_scan.status().running);
        assert_eq!(app.tag_scan.status().failed, 1);
        assert!(
            app.browse
                .tag_tree()
                .unwrap()
                .nodes
                .iter()
                .any(|node| node.key == "sidecar")
        );

        let foreground = app.browse.library.foreground.enter();
        app.tag_scan.start(None).unwrap();
        assert!(app.tag_scan.status().running);
        let manual = app.tags.create_custom_tag(None, "manual").unwrap();
        app.tags
            .set_asset_tag(std::slice::from_ref(&photo), manual.id, true)
            .unwrap();
        write_sidecar(
            &photo,
            &EditableMetadata {
                keywords: vec!["old xmp".into()],
                ..Default::default()
            },
        )
        .unwrap();
        drop(foreground);
        wait_until(|| !app.tag_scan.status().running);
        let tree = app.browse.tag_tree().unwrap();
        assert!(tree.nodes.iter().any(|node| node.key == "manual"));
        assert!(!tree.nodes.iter().any(|node| node.key == "old xmp"));
        assert_eq!(
            app.tags.pending_tag_sync_paths().unwrap(),
            std::slice::from_ref(&photo)
        );

        std::fs::rename(&nested, base.join("outside")).unwrap();
        app.tag_scan.start(None).unwrap();
        wait_until(|| !app.tag_scan.status().running);
        assert_eq!(app.browse.tag_tree().unwrap().count, 0);
        assert_eq!(app.tags.pending_tag_sync_paths().unwrap(), [photo]);
        assert!(app.shutdown(Duration::from_secs(4)));
    }

    #[test]
    #[ignore = "requires OXY_TAG_BROWSE_FIXTURE pointing to a prepared real photo library"]
    fn tag_scan_real_fixture() {
        use crate::browse::types::{AssetSort, SortDirection, TagBrowseQuery};
        let root = PathBuf::from(std::env::var_os("OXY_TAG_BROWSE_FIXTURE").unwrap())
            .canonicalize()
            .unwrap();
        let state = tempfile::tempdir().unwrap();
        let (app, _) = OxyApp::open(AppPaths {
            data_dir: state.path().join("data"),
            preview_dir: state.path().join("cache"),
        })
        .unwrap();
        app.browse.library.add_root(&root).unwrap();
        let started = Instant::now();
        app.tag_scan.start(Some(root.clone())).unwrap();
        let mut sidecar_ms = None;
        wait_until(|| {
            let status = app.tag_scan.status();
            if status.reading_embedded {
                sidecar_ms.get_or_insert_with(|| started.elapsed().as_secs_f64() * 1000.0);
            }
            !status.running
        });
        let sidecar_ms = sidecar_ms.unwrap();
        let scan = app.tag_scan.status();
        let scan_ms = started.elapsed().as_secs_f64() * 1000.0;

        let started = Instant::now();
        let tree = app.browse.tag_tree().unwrap();
        let tree_ms = started.elapsed().as_secs_f64() * 1000.0;
        let query = |directory| TagBrowseQuery {
            revision: tree.revision.clone(),
            tag_key: None,
            root: Some(root.clone()),
            directory,
            sort: AssetSort::Name,
            direction: SortDirection::Ascending,
            ..Default::default()
        };
        let started = Instant::now();
        let home = app.browse.tag_page(query(None), 0).unwrap();
        let home_ms = started.elapsed().as_secs_f64() * 1000.0;
        let started = Instant::now();
        let mixed = app.browse.tag_page(query(Some(root.clone())), 0).unwrap();
        let mixed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let started = Instant::now();
        let filtered = app
            .browse
            .tag_page(
                TagBrowseQuery {
                    minimum_rating: Some(4),
                    color_labels: vec!["Red".into()],
                    pick_labels: vec!["accepted".into()],
                    ..query(Some(root.clone()))
                },
                0,
            )
            .unwrap();
        let filtered_ms = started.elapsed().as_secs_f64() * 1000.0;
        assert!(filtered.photo_count <= mixed.photo_count);
        assert!(
            tree.count > 0
                && home.total > 0
                && mixed.photo_count > 0
                && mixed.total > mixed.photo_count
        );
        assert_eq!(scan.failed, 0);
        let started = Instant::now();
        app.tag_scan.start(Some(root)).unwrap();
        wait_until(|| !app.tag_scan.status().running);
        let rescan_ms = started.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(app.tag_scan.status().failed, 0);
        assert_eq!(app.tag_scan.status().processed, scan.processed);
        println!(
            "processed={} failures={} tagged={} folders={} root_photos={} filtered_photos={} sidecar_ms={sidecar_ms:.2} scan_ms={scan_ms:.2} rescan_ms={rescan_ms:.2} tree_ms={tree_ms:.2} home_ms={home_ms:.2} mixed_ms={mixed_ms:.2} filtered_ms={filtered_ms:.2}",
            scan.processed,
            scan.failed,
            tree.count,
            home.total,
            mixed.photo_count,
            filtered.photo_count
        );
        assert!(app.shutdown(Duration::from_secs(4)));
    }

    #[test]
    fn tag_cache_tables_are_added_to_populated_schema_two_and_clear_preserves_user_facts() {
        use crate::tags::Tags;
        let temp = tempfile::tempdir().unwrap();
        let db = temp.path().join("test.sqlite");
        let asset = temp.path().join("example.jpg");
        {
            let store = Arc::new(Store::open(&db).unwrap());
            let tags = Tags::new(store.clone());
            let tag = tags.create_custom_tag(None, "archive").unwrap();
            tags.set_asset_tag(std::slice::from_ref(&asset), tag.id, true)
                .unwrap();
            let connection = store.write();
            crate::library::repo::insert_root(&connection, &temp.path().to_string_lossy()).unwrap();
            // A populated schema-2 store as it appeared before tag browsing.
            let triggers = connection.prepare("SELECT name FROM sqlite_master WHERE type='trigger' AND (name GLOB 'tag_browse_*' OR name GLOB 'tag_vocabulary_*')").unwrap()
                .query_map([], |row| row.get::<_, String>("name")).unwrap()
                .collect::<Result<Vec<_>, _>>().unwrap();
            for trigger in triggers {
                connection
                    .execute_batch(&format!("DROP TRIGGER {trigger}"))
                    .unwrap();
            }
            connection
                .execute_batch(
                    "DROP TABLE tag_observations; DROP TABLE tag_browse_revision;
                     DROP TABLE tag_vocabulary_revision;
                     DROP TABLE embedded_metadata_cache",
                )
                .unwrap();
        }
        for _ in 0..2 {
            let store = Arc::new(Store::open(&db).unwrap());
            let tags = Tags::new(store.clone());
            let original = tags.summaries(vec![asset.clone()]).unwrap();
            assert_eq!(original.vocabulary[0].usage_count, Some(1));
            assert_eq!(original.assets[0].ids, [original.vocabulary[0].id]);
            {
                let mut connection = store.write();
                connection.execute("INSERT INTO tag_observations(asset_path,source_size,source_modified,keywords)
                    VALUES (?1,1,1,'[\"observed\"]')", [asset.to_string_lossy()]).unwrap();
                connection.execute(
                    "INSERT INTO embedded_metadata_cache(path, source_revision, facts) VALUES (?1, '3:photo', '{}')",
                    [asset.to_string_lossy()],
                ).unwrap();
                assert!(
                    crate::resources::embedded_metadata::contains(&connection, &asset, "photo")
                        .unwrap()
                );
                crate::storage::schema::clear_cache(&mut connection).unwrap();
                assert_eq!(
                    crate::library::repo::list_roots(&connection).unwrap().len(),
                    1
                );
                assert!(
                    super::super::observations::browse_observations(&connection)
                        .unwrap()
                        .is_empty()
                );
                assert!(
                    !crate::resources::embedded_metadata::contains(&connection, &asset, "photo")
                        .unwrap()
                );
            }
            assert_eq!(
                tags.asset_tag_assignments(std::slice::from_ref(&asset))
                    .unwrap()[0]
                    .assigned_count,
                1
            );
            assert_eq!(
                tags.pending_tag_sync_paths().unwrap(),
                std::slice::from_ref(&asset)
            );
            let refreshed = tags.summaries(vec![asset.clone()]).unwrap();
            assert!(Arc::ptr_eq(&original.vocabulary, &refreshed.vocabulary));
        }
    }
}
