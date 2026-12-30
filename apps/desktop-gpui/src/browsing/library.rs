//! Browse through core snapshots. Only accepted pages can change the active directory.
use crate::workspace::slots::{FIRST_PAGE, NEXT_PAGE};
use oxy_core::{
    OxyApp,
    contracts::{AssetQuery, AssetSummary, DirectoryTreeNode, DirectoryTreeSnapshot},
};
use std::path::PathBuf;

mod paging;
pub(crate) use paging::PendingStep;

#[derive(Clone)]
pub struct Cursor {
    session: String,
    directory: PathBuf,
    offset: usize,
    revision: Option<u64>,
    sort: oxy_core::contracts::AssetSort,
    direction: oxy_core::contracts::SortDirection,
}

pub enum Operation {
    Resume(PathBuf, PathBuf),
    Migrated {
        id: String,
        root: PathBuf,
        directory: PathBuf,
        focus: Option<PathBuf>,
        selected: Vec<PathBuf>,
    },
    Refresh(String, PathBuf),
    Revalidated(String, PathBuf),
    Open(PathBuf),
    Imported(PathBuf),
    More(Cursor),
    Directory(String, PathBuf),
}

#[derive(Default)]
pub struct Selection {
    focus: Option<String>,
    pending: std::collections::HashSet<String>,
}

impl Selection {
    fn from_mapping(mut ids: Vec<Option<String>>) -> Self {
        let focus = ids.pop().flatten();
        Self {
            focus,
            pending: ids.into_iter().flatten().collect(),
        }
    }
    fn empty(&self) -> bool {
        self.pending.is_empty() && self.focus.is_none()
    }
}

pub struct PageJob {
    operation: Operation,
    layout: crate::workspace::Layout,
    result: async_channel::Sender<Result<Page, String>>,
}

impl PageJob {
    pub fn run(self, app: &OxyApp) {
        let size = if matches!(self.operation, Operation::More(_)) {
            NEXT_PAGE
        } else {
            FIRST_PAGE
        };
        let _ = self
            .result
            .try_send(page(app, self.operation, size, self.layout));
    }
}

pub struct Page {
    timing: crate::perf::ListingTiming,
    activation: Option<oxy_core::browse::PreparedMediaDirectory>,
    total: usize,
    snapshot_revision: Option<u64>,
    permanent: bool,
    root: PathBuf,
    selection: Selection,
    pub items: Vec<AssetSummary>,
    pub session: String,
    pub directory: PathBuf,
    pub next: Option<Cursor>,
}

#[derive(Default)]
pub struct Library {
    pub(crate) updated: std::collections::BTreeSet<(String, PathBuf, u64)>,
    pub(crate) snapshot_revision: Option<u64>,
    pub total: usize,
    pub permanent: bool,
    pub failed: Option<Cursor>,
    pub root: Option<PathBuf>,
    pub revealing: bool,
    pub(crate) outline: Option<super::outline::Outline<(usize, super::folders::FolderRow)>>,
    pub(crate) outline_stamp: Option<super::folders::Snapshot>,
    pub(crate) reveal_row: Option<usize>,
    pub roots: Vec<PathBuf>,
    pub restore: Option<PathBuf>,
    pub pending_paths: std::collections::HashSet<PathBuf>,
    pub returning: bool,
    pub session: Option<String>,
    pub directory: Option<PathBuf>,
    // Show the requested row immediately. File commands still use the committed page.
    pub navigating: Option<PathBuf>,
    pub nodes: Vec<(usize, PathBuf, bool, bool)>,
    pub revision: Option<u64>,
    pub generation: usize,
    pub paging: bool,
    pub(crate) pending_page: Option<Cursor>,
    pub tree_busy: bool,
    pub tree_dirty: bool,
    pub next: Option<Cursor>,
    pub busy: bool,
    pub notice: Option<String>,
    pub failed_root: Option<PathBuf>,
}

impl Library {
    fn start_page(&mut self, operation: &Operation, session: &crate::workspace::Session) {
        // The old callback loses its generation on navigation. Keep the
        // committed folder pageable until a replacement actually arrives.
        if self.navigating.is_some() {
            if let Some(cursor) = self.pending_page.take() {
                self.next = cursor.resume(session, self.total);
            }
        } else {
            self.next = None;
            self.failed = None;
            self.pending_page = match operation {
                Operation::More(cursor) => Some(cursor.clone()),
                _ => None,
            };
        }
        self.paging = self.pending_page.is_some();
    }

    pub fn can_navigate(&self) -> bool {
        !self.busy || self.paging || self.navigating.is_some()
    }

    pub fn selected_directory(&self) -> Option<&PathBuf> {
        self.navigating.as_ref().or(self.directory.as_ref())
    }

    fn thumbnail_range(
        &self,
        grid: &super::grid::Grid,
        session: &crate::workspace::Session,
        more: bool,
    ) -> Option<std::ops::Range<usize>> {
        if !grid.shown {
            return None;
        }
        let count = session.tiles().len();
        // An empty filter result has no virtual rows to restart the warm
        // cursor. The previous page may have drained before this one arrived.
        if count == 0 {
            return (session.prefix() > 0).then_some(0..0);
        }
        // Seed a fresh grid at the top until layout supplies the real range.
        (!more && session.selected.is_none() && self.restore.is_none() && grid.migrated.empty())
            .then_some(0..count.min(oxy_core::resources::thumbnails::THUMBNAIL_SLOTS))
    }

    // Validation can finish before the page worker returns. Match notifications
    // against the accepted first page, never the previously displayed folder.
    fn take_update(&mut self) -> Option<Operation> {
        if self.busy && !self.paging {
            return None;
        }
        let updates = std::mem::take(&mut self.updated);
        let revision = self.snapshot_revision?;
        let (session, directory, _) =
            updates.into_iter().find(|(session, directory, replaced)| {
                *replaced == revision
                    && Some(session) == self.session.as_ref()
                    && Some(directory) == self.directory.as_ref()
            })?;
        self.snapshot_revision = None;
        Some(Operation::Revalidated(session, directory))
    }
}

pub fn page(
    core: &OxyApp,
    operation: Operation,
    size: usize,
    mut layout: crate::workspace::Layout,
) -> Result<Page, String> {
    let mut selection = Selection::default();
    let (session, directory, offset, revision) = match operation {
        Operation::Migrated {
            id,
            root,
            directory,
            focus,
            mut selected,
        } => {
            selected.extend(focus.iter().cloned());
            let mut ids = core.folder_migration.map_selection(&id, &selected)?;
            if focus.is_none() {
                ids.push(None);
            }
            selection = Selection::from_mapping(ids);
            (core.browse.open_folder(root)?.id, directory, None, None)
        }
        Operation::Resume(root, directory) => {
            let folder = core.browse.open_folder(root)?;
            (folder.id, directory, None, None)
        }
        Operation::More(cursor) => {
            layout.sort = cursor.sort;
            layout.direction = cursor.direction;
            (
                cursor.session,
                cursor.directory,
                Some(cursor.offset),
                cursor.revision,
            )
        }
        Operation::Refresh(id, path) => {
            core.browse
                .refresh_directory(id.clone(), Some(path.clone()))?;
            (id, path, None, None)
        }
        Operation::Directory(id, path) | Operation::Revalidated(id, path) => (id, path, None, None),
        Operation::Open(root) | Operation::Imported(root) => {
            let folder = core.browse.open_folder(root)?;
            (folder.id, folder.root_path, None, None)
        }
    };
    let query = AssetQuery {
        page_size: Some(size),
        sort: layout.sort,
        direction: layout.direction,
        ..Default::default()
    };
    let result = core.browse.list_assets(
        session.clone(),
        Some(directory.clone()),
        query,
        offset,
        revision,
    )?;
    if revision.is_some() && revision != result.snapshot_revision {
        return Err("Folder listing changed. Refresh the folder.".into());
    }
    // The listing already resolved the directory and populated the snapshot.
    let activation = offset
        .is_none()
        .then(|| {
            core.browse
                .prepare_active_directory(session.clone(), directory.clone())
        })
        .transpose()?;
    let root = core
        .files
        .session_root(&session)
        .map_err(|e| e.to_string())?;
    let permanent = offset.is_none()
        && oxy_core::files::deletion_mode_for_path(&root)
            == oxy_core::contracts::FileDeletionMode::Permanent;
    Ok(Page {
        timing: (&result.progress).into(),
        activation,
        total: result.page.total,
        snapshot_revision: result.snapshot_revision,
        root,
        permanent,
        selection,
        items: result.page.items,
        session: session.clone(),
        directory: directory.clone(),
        next: result.page.next_cursor.map(|offset| Cursor {
            session,
            directory,
            offset,
            revision: result.snapshot_revision,
            sort: layout.sort,
            direction: layout.direction,
        }),
    })
}

impl crate::Viewer {
    pub(crate) fn apply_directory_update(&mut self, cx: &mut gpui::Context<Self>) {
        if self.catalog.active {
            self.library.updated.clear();
        } else if !self.library.updated.is_empty()
            && self.grid.shown
            && self.can_load()
            && let Some(operation) = self.library.take_update()
        {
            self.browse(operation, cx);
        }
    }

    pub fn resume_library(&mut self, cx: &mut gpui::Context<Self>) {
        if let Some((root, dir)) = self.history.destination(&self.library.roots) {
            self.browse(Operation::Resume(root, dir), cx);
        } else {
            self.clear_folder(cx);
        }
    }

    pub fn browse(&mut self, operation: Operation, cx: &mut gpui::Context<Self>) {
        let layout = self.layout;
        let more = matches!(operation, Operation::More(_));
        let target = match &operation {
            Operation::Open(dir) | Operation::Resume(_, dir) | Operation::Directory(_, dir)
                if !self.library.returning =>
            {
                Some(dir.clone())
            }
            _ => None,
        };
        if self.library.busy
            && (more
                || !self.library.can_navigate()
                || !self.library.paging && (target.is_none() || self.library.navigating == target))
        {
            return;
        }
        self.library.navigating = target;
        let fallback = match &operation {
            Operation::Resume(root, dir) if root != dir => Some(root.clone()),
            _ => None,
        };
        let opening = match &operation {
            Operation::Imported(p) | Operation::Open(p) | Operation::Resume(p, _) => {
                Some(p.clone())
            }
            Operation::Refresh(..) => self.library.root.clone(),
            _ => None,
        };
        let operation = match operation {
            Operation::Open(root) if self.roots.parked.contains_key(&root) => {
                Operation::Directory(self.roots.parked[&root].id.clone(), root)
            }
            Operation::Resume(root, dir) if self.roots.parked.contains_key(&root) => {
                Operation::Directory(self.roots.parked[&root].id.clone(), dir)
            }
            _ => operation,
        };
        let imported = matches!(operation, Operation::Imported(_));
        let migrated = matches!(operation, Operation::Migrated { .. });
        let refreshing = matches!(
            operation,
            Operation::Refresh(..) | Operation::Revalidated(..)
        );
        let returning = std::mem::take(&mut self.library.returning);
        if refreshing {
            self.library.pending_paths = self.grid.targets(&self.session).into_iter().collect();
            self.library.restore = self.session.current().map(ToOwned::to_owned);
        } else if !more
            && !returning
            && !matches!(&operation, Operation::Open(dir) | Operation::Resume(_, dir) if self.library.restore.as_deref().and_then(|p|p.parent())==Some(dir.as_path()))
        {
            self.library.restore = None;
            self.library.pending_paths.clear();
        }
        if !more {
            self.grid.pending_step = None;
            self.catalog.leave();
            self.library.notice = None;
        }
        self.library.start_page(&operation, &self.session);
        self.library.generation += 1;
        let generation = self.library.generation;
        let (tx, rx) = async_channel::bounded(1);
        self.library.busy = true;
        self.library.failed_root = None;

        cx.notify();
        let _ = self.services.pages.force_send(PageJob {
            operation,
            layout,
            result: tx,
        });
        cx.spawn(async move |this, cx| {
            let result = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Library worker stopped".into()));
            let _ = this.update(cx, |view, cx| {
                if view.library.generation != generation {
                    return;
                }
                view.library.navigating = None;
                view.library.busy = false;
                view.library.paging = false;
                let retry = view.library.pending_page.take();
                let start = retry.as_ref().map_or(0, |c| c.offset);
                let result = result.and_then(|page| {
                    if more
                        && view.library.snapshot_revision.is_some()
                        && (view.library.snapshot_revision != page.snapshot_revision
                            || view.library.session.as_ref() != Some(&page.session)
                            || view.library.directory.as_ref() != Some(&page.directory)
                            || view.library.total != page.total
                            || page.items.len() != NEXT_PAGE.min(page.total.saturating_sub(start))
                            || view.session.loaded(start)
                            || page
                                .items
                                .iter()
                                .any(|item| view.session.index(&item.path).is_some()))
                    {
                        return Err("Folder listing changed. Refresh the folder.".into());
                    }
                    Ok(page)
                });
                match result {
                    Ok(page) => {
                        if !more && let Some(probe) = &mut view.probe {
                            probe.accept_page(page.timing);
                        }
                        view.library.failed = None;
                        if let Some(activation) = page.activation {
                            activation.activate();
                        }
                        if imported {
                            view.layout.guide = view.layout.guide.imported();
                        }
                        if !more {
                            view.library.snapshot_revision = page.snapshot_revision;
                            let filters = std::mem::take(&mut view.session.filters);
                            let query = std::mem::take(&mut view.session.query);
                            let shown = view.grid.shown;
                            view.clear_folder(cx);
                            view.grid.migrated = page.selection;
                            if refreshing || migrated || returning {
                                view.session.filters = filters;
                                view.session.filter(query);
                                view.grid.shown = shown;
                            } else {
                                view.layout.sidebar = true;
                            }
                            if view.library.session.as_ref() != Some(&page.session) {
                                view.park_tree();
                                if let Some(tree) = view
                                    .roots
                                    .parked
                                    .remove(&page.root)
                                    .filter(|t| t.id == page.session)
                                {
                                    view.library.nodes = tree.nodes;
                                    view.library.revision = tree.revision;
                                } else {
                                    view.library.nodes.clear();
                                    view.library.revision = None;
                                }
                            }
                            if view.library.roots.contains(&page.root) {
                                view.history.visit(&page.root, &page.directory);
                                if view.probe.is_none()
                                    && !view.smoke
                                    && let Some(revision) = page.snapshot_revision
                                    && let Err(e) = view.services.core.tag_scan.warm(
                                        page.root.clone(),
                                        page.directory.clone(),
                                        revision,
                                    )
                                {
                                    view.library.notice = Some(e);
                                }
                                if let Some(&portrait) = view.history.portrait.get(&page.root) {
                                    view.layout.portrait = portrait;
                                }
                            }
                            view.library.permanent = page.permanent;
                            view.library.root = Some(page.root);
                            view.library.session = Some(page.session);
                            view.library.directory = Some(page.directory.clone());
                            if view.library.root.as_ref() != Some(&page.directory)
                                && view.library.nodes.is_empty()
                            {
                                view.library.revealing = true;
                                view.tree(None, cx);
                            } else {
                                view.library.revealing = false;
                                view.tree(Some((page.directory, true)), cx);
                            }
                        }
                        view.library.total = page.total;
                        if page.items.is_empty() && !more {
                            view.library.notice =
                                Some(view.layout.text("No photos in this folder").into());
                        }
                        let mut focus = None;
                        for (i, item) in (start..).zip(&page.items) {
                            if view.grid.migrated.pending.remove(&item.id) {
                                view.grid.selected.insert(i);
                                view.grid.order.push(i);
                            }
                            if view.grid.migrated.focus.as_ref() == Some(&item.id) {
                                view.grid.migrated.focus = None;
                                view.grid.anchor = Some(i);
                                focus = Some(i);
                            }
                        }
                        view.session.insert_page(start, page.items);
                        // A random read can reach the last page with many holes left.
                        // Resume at the first hole, skipping pages already merged.
                        view.library.next =
                            if let Some(cursor) = retry.filter(|c| c.revision.is_some()) {
                                cursor.resume(&view.session, page.total)
                            } else {
                                page.next
                            };
                        if more {
                            view.library.remap_snapshot_viewport(
                                &view.session,
                                &mut view.grid,
                                view.catalog.active,
                            );
                            view.finish_snapshot_step(cx);
                        }
                        if view.library.next.is_none() {
                            view.grid.migrated = Selection::default();
                        }
                        if let Some(i) = focus {
                            view.load(i, cx);
                        }
                        view.restore_paths(start, view.library.next.is_none(), cx);
                        if !view.grid.shown
                            && view.library.restore.is_none()
                            && view.session.selected.is_none()
                            && view.grid.migrated.empty()
                            && view.grid.selected.is_empty()
                        {
                            if let Some(&i) = view.session.visible.first() {
                                view.grid.select(&view.session.visible, i, false, false);
                                view.load(i, cx);
                            } else if view.library.next.is_none() {
                                view.grid.shown = true;
                            }
                        }
                        if let Some(range) =
                            view.library
                                .thumbnail_range(&view.grid, &view.session, more)
                        {
                            view.grid.visible = range;
                            view.pump(cx);
                        }
                    }
                    Err(_) if fallback.is_some() => {
                        if let Some(root) = fallback {
                            view.browse(Operation::Open(root), cx);
                        }
                    }
                    Err(e) => {
                        if let Some(root) = opening {
                            view.recheck_root(root, cx);
                        }
                        view.library.notice = Some(e);
                        view.grid.pending_step = None;
                        if more {
                            view.library.failed = retry;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn tree(&mut self, change: Option<(PathBuf, bool)>, cx: &mut gpui::Context<Self>) {
        let Some(id) = self.library.session.clone() else {
            return;
        };
        if change.is_none() && self.library.tree_busy {
            self.library.tree_dirty = true;
            return;
        }
        self.library.tree_busy = true;
        let service = std::sync::Arc::clone(&self.services.core.browse);
        let (tx, rx) = async_channel::bounded(1);
        if self
            .services
            .core
            .runtime
            .spawn_named("gpui-tree".into(), move || {
                let result = match change {
                    Some((path, expand)) => service.set_directory_expanded(id, path, expand),
                    None => service.get_directory_tree(id),
                };
                let _ = tx.try_send(result);
            })
            .is_err()
        {
            self.library.tree_busy = false;
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = rx.recv().await;
            let _ = this.update(cx, |view, cx| {
                view.library.tree_busy = false;
                if let Ok(Ok(tree)) = result {
                    view.library.apply_tree(tree);
                    if view.library.revealing {
                        view.reveal_directory(cx);
                    }
                }
                if std::mem::take(&mut view.library.tree_dirty) {
                    view.tree(None, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Library {
    pub(super) fn apply_tree(&mut self, tree: DirectoryTreeSnapshot) {
        if self.session.as_ref() != Some(&tree.session_id)
            || self.revision.is_some_and(|rev| rev > tree.revision)
        {
            return;
        }
        self.revision = Some(tree.revision);
        self.nodes.clear();
        fn visit(library: &mut Library, node: DirectoryTreeNode, depth: usize) {
            library.nodes.push((
                depth,
                node.entry.path,
                node.expanded,
                node.entry.has_children,
            ));
            if node.expanded
                && let Some(children) = node.children
            {
                for child in children {
                    visit(library, child, depth + 1);
                }
            }
        }
        visit(self, tree.root, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::profile::Profile;
    use std::time::Duration;

    #[test]
    fn empty_filter_restarts_folder_warming_after_each_page_drains() {
        use crate::{browsing::grid::Grid, inspector::management::Management, workspace::Session};
        use oxy_core::contracts::PreviewPriority;

        let library = Library::default();
        let mut grid = Grid {
            shown: true,
            ..Default::default()
        };
        let mut session = Session::default();
        let mut summaries = Management::default();
        session.filter("missing".into());
        assert_eq!(library.thumbnail_range(&grid, &session, false), None);
        for (i, name) in ["a.jpg", "b.jpg"].into_iter().enumerate() {
            session.append(vec![name.into()]);
            let range = library.thumbnail_range(&grid, &session, i != 0).unwrap();
            assert_eq!(range, 0..0);
            let prefix = session.prefix();
            let next = |grid: &mut Grid| {
                grid.thumbnails.next(
                    session.tiles(),
                    range.clone(),
                    1,
                    prefix,
                    Some(&session.visible),
                    |j| grid.images.contains_key(&j),
                )
            };
            assert_eq!(next(&mut grid), Some((i, PreviewPriority::Preload)));
            grid.images.insert(i, None);
            assert_eq!(next(&mut grid), None);
            assert!(summaries.summaries_due(grid.images.len(), prefix));
            summaries.cursor = prefix;
        }
        session.filter(String::new());
        assert_eq!(library.thumbnail_range(&grid, &session, true), None);
        assert_eq!(library.thumbnail_range(&grid, &session, false), Some(0..2));
    }

    #[test]
    fn cached_page_survives_disconnection_and_tree_reports_failed_expansion() {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile::under(dir.path());
        let volume = dir.path().canonicalize().unwrap().join("card");
        let root = volume.join("DCIM").join("10461211");
        std::fs::create_dir_all(&root).unwrap();
        let photo = root.join("one.jpg");
        image::RgbImage::new(16, 12).save(&photo).unwrap();
        let resume = || Operation::Resume(root.clone(), root.clone());
        {
            let (app, _) = OxyApp::open(profile.paths()).unwrap();
            app.library_service.add_root(&root).unwrap();
            let first = page(&app, resume(), 1, Default::default()).unwrap();
            assert_eq!(first.items[0].path, photo);
            assert!(app.shutdown(Duration::from_secs(5)));
        }
        std::fs::rename(&volume, volume.with_file_name("detached")).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        assert!(oxy_core::library::LibraryService::check_root(&root).is_err());
        let cached = page(&app, resume(), 1, Default::default()).unwrap();
        assert_eq!(cached.items[0].path, photo);
        app.browse
            .set_directory_expanded(cached.session.clone(), root.clone(), true)
            .unwrap();
        loop {
            if let oxy_core::events::CoreEvent::DirectoryTreeLoadFailed {
                session_id,
                directory,
            } = events.recv_timeout(Duration::from_secs(5)).unwrap()
            {
                assert_eq!(session_id, cached.session);
                assert_eq!(directory, root);
                break;
            }
        }
        assert!(app.shutdown(Duration::from_secs(5)));
    }

    #[test]
    fn cached_empty_folder_picks_up_videos_on_the_first_visit() {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile::under(dir.path());
        let root = dir.path().canonicalize().unwrap().join("clips");
        std::fs::create_dir(&root).unwrap();
        let open = || Operation::Open(root.clone());
        {
            let (app, _) = OxyApp::open(profile.paths()).unwrap();
            assert_eq!(page(&app, open(), 1, Default::default()).unwrap().total, 0);
            assert!(app.shutdown(Duration::from_secs(4)));
        }
        for name in ["01 奇跡.mp4", "02.MP4"] {
            std::fs::write(root.join(name), b"video").unwrap();
        }
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let first = page(&app, open(), 1, Default::default()).unwrap();
        assert_eq!(first.snapshot_revision, Some(0));
        assert!(first.items.is_empty());
        let mut library = Library {
            busy: true,
            ..Default::default()
        };
        loop {
            if let oxy_core::events::CoreEvent::DirectoryBrowseProgress(progress) =
                events.recv_timeout(Duration::from_secs(5)).unwrap()
                && progress.stage == "updated"
            {
                assert_eq!(progress.replaced_snapshot_revision, first.snapshot_revision);
                library.updated.insert((
                    progress.session_id,
                    progress.directory,
                    progress.replaced_snapshot_revision.unwrap(),
                ));
                break;
            }
        }
        // A fast scan can notify the UI before the cached page is installed.
        assert!(library.take_update().is_none());
        library.session = Some(first.session);
        library.directory = Some(first.directory);
        library.snapshot_revision = first.snapshot_revision;
        library.busy = false;
        let updated = page(&app, library.take_update().unwrap(), 1, Default::default()).unwrap();
        assert_ne!(updated.snapshot_revision, first.snapshot_revision);
        assert_eq!(updated.total, 2);
        assert_eq!(updated.items[0].kind, oxy_core::contracts::AssetKind::Video);
        assert!(library.take_update().is_none());
        let next = page(
            &app,
            Operation::More(updated.next.unwrap()),
            1,
            Default::default(),
        )
        .unwrap();
        assert_eq!(next.items[0].name, "02.MP4");
        assert!(app.shutdown(Duration::from_secs(4)));
    }

    #[test]
    fn late_validation_does_not_replace_a_different_folder_or_fresh_page() {
        let mut library = Library {
            session: Some("current".into()),
            directory: Some("clips".into()),
            snapshot_revision: Some(7),
            ..Default::default()
        };
        library
            .updated
            .insert(("previous".into(), "clips".into(), 7));
        library
            .updated
            .insert(("current".into(), "other".into(), 7));
        library
            .updated
            .insert(("current".into(), "clips".into(), 6));
        assert!(library.take_update().is_none());
        let matching = ("current".into(), "clips".into(), 7);
        library.updated.insert(matching.clone());
        assert!(matches!(
            library.take_update(),
            Some(Operation::Revalidated(..))
        ));
        library.updated.insert(matching);
        assert!(library.take_update().is_none());
    }

    #[test]
    fn migrated_child_uses_verified_ids_across_pages_and_preserves_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile::under(dir.path());
        let (app, _) = OxyApp::open(profile.paths()).unwrap();
        let root = dir.path().canonicalize().unwrap().join("card");
        let source = root.join("shoot");
        let child = source.join("day1");
        let dest = root.with_file_name("local");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::create_dir(&dest).unwrap();
        let photos = [child.join("a.jpg"), child.join("b.jpg")];
        for photo in &photos {
            image::RgbImage::new(12, 12).save(photo).unwrap();
        }
        app.library_service.add_root(&root).unwrap();
        let session = app.browse.open_folder(root).unwrap().id;
        let request = app
            .folder_migration
            .start(&session, &source, &dest)
            .unwrap();
        let start = std::time::Instant::now();
        let status = loop {
            let status = app.folder_migration.statuses().unwrap().remove(0);
            if status.switched {
                break status;
            }
            assert!(start.elapsed() < Duration::from_secs(10), "{status:?}");
            std::thread::sleep(Duration::from_millis(10));
        };
        assert!(status.recovery.unwrap().join("day1/b.jpg").exists());
        let page1 = page(
            &app,
            Operation::Migrated {
                id: request.id,
                root: status.destination.clone(),
                directory: status.destination.join("day1"),
                focus: Some(photos[1].clone()),
                selected: photos.to_vec(),
            },
            1,
            Default::default(),
        )
        .unwrap();
        let page2 = page(
            &app,
            Operation::More(page1.next.unwrap()),
            1,
            Default::default(),
        )
        .unwrap();
        let mut selection = page1.selection;
        for item in page1.items.iter().chain(&page2.items) {
            assert!(selection.pending.remove(&item.id));
            assert_eq!(
                selection.focus.as_ref() == Some(&item.id),
                item.name == "b.jpg"
            );
        }
        assert!(selection.pending.is_empty());
        assert!(app.shutdown(Duration::from_secs(4)));
    }

    #[test]
    fn superseded_listing_cannot_retarget_the_active_directory() {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile::under(dir.path());
        let folder = dir.path().join("photos");
        std::fs::create_dir_all(folder.join("nested")).unwrap();
        let folder = folder.canonicalize().unwrap();
        let photo = folder.join("nested/current.jpg");
        image::RgbImage::new(8, 8).save(&photo).unwrap();
        let (app, _) = OxyApp::open(profile.paths()).unwrap();
        let session = app.browse.open_folder(folder.clone()).unwrap().id;
        let winner = page(
            &app,
            Operation::Directory(session.clone(), folder.join("nested")),
            1,
            Default::default(),
        )
        .unwrap();
        winner.activation.unwrap().activate();
        let stale = page(
            &app,
            Operation::Directory(session, folder),
            1,
            Default::default(),
        )
        .unwrap();
        drop(stale);
        assert_eq!(
            app.metadata_service
                .details(photo.clone())
                .unwrap()
                .details
                .asset
                .path,
            photo
        );
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn root_survives_reopen_and_browsing_is_non_recursive_and_paged() {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile::under(dir.path());
        let folder = dir.path().join("photos");
        std::fs::create_dir_all(folder.join("nested")).unwrap();
        let folder = folder.canonicalize().unwrap();
        for name in ["a.jpg", "b.jpg", "nested/c.jpg"] {
            image::RgbImage::new(16, 12)
                .save(folder.join(name))
                .unwrap();
        }
        {
            let (app, _) = OxyApp::open(profile.paths()).unwrap();
            app.library_service.add_root(&folder).unwrap();
            assert!(app.shutdown(Duration::from_secs(3)));
        }
        let (app, _) = OxyApp::open(profile.paths()).unwrap();
        assert_eq!(
            app.library_service.roots().unwrap(),
            std::slice::from_ref(&folder)
        );
        let first = page(&app, Operation::Open(folder.clone()), 1, Default::default()).unwrap();
        assert_eq!(first.items[0].path, folder.join("a.jpg"));
        let second = page(
            &app,
            Operation::More(first.next.unwrap()),
            1,
            Default::default(),
        )
        .unwrap();
        assert_eq!(second.items[0].path, folder.join("b.jpg"));
        assert!(second.next.is_none());
        assert!(app.shutdown(Duration::from_secs(3)));
    }
}
