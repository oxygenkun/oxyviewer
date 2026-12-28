//! Capture the selection before opening a native dialog. Filesystem work, source
//! proofs, partial commits and database-only recovery belong to FileService.
pub(crate) mod deferred;
mod menus;
mod panel;
use crate::{Viewer, browsing::library::Operation, workspace::name};
use gpui::{Context, PathPromptOptions, PromptLevel, Window};
use oxy_core::{OxyApp, contracts::FileOperation};
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Menu,
    Undo(usize),
    DismissFailure(usize),
    RetryTags,
    EditZoom,
    SetZoom,
    Close,
    Copy,
    Move,
    Delete,
    Rename,
    SaveName,
    Sync,
    ScanFolder,
    WriteFolder,
    StopSync,
    Reveal,
    OpenWith(usize),
    System,
    Recover(i64),
    Refresh,
}

#[derive(Default)]
pub struct Operations {
    pending: deferred::PendingWrites,
    pub open: bool,
    pub zoom: Option<String>,
    pub rename: Option<(PathBuf, String)>,
    pub busy: bool,
    pub(crate) deleting: bool,
    pub progress: Option<oxy_core::contracts::EmbeddedSyncProgress>,
    pub request: Option<String>,
    pub(crate) awaiting_tool: Option<Vec<PathBuf>>,
    serial: u64,
    pub stopping: bool,
    pub scan: Option<Arc<std::sync::atomic::AtomicBool>>,
    folder: Option<(PathBuf, Vec<PathBuf>, usize)>,
    pub notice: Option<String>,
}

enum Task {
    Files(FileOperation),
    Sync(Vec<PathBuf>, String),
    Recover(i64),
    External(PathBuf, Option<String>),
}

impl Task {
    fn run(self, core: &OxyApp) -> Result<String, String> {
        match self {
            Self::Files(op) => {
                let count =
                    match &op {
                        FileOperation::Copy { sources, .. }
                        | FileOperation::Move { sources, .. } => sources.len(),
                        FileOperation::Trash { paths }
                        | FileOperation::DeletePermanently { paths } => paths.len(),
                        FileOperation::Rename { .. } => 1,
                    };
                core.file_service
                    .execute(op)?
                    .recv()
                    .map_err(|e| e.to_string())??;
                Ok(format!("Completed · {count} photo(s)"))
            }
            Self::Sync(paths, request) => {
                let result = core
                    .metadata_service
                    .sync_to_embedded(paths, request)?
                    .recv()
                    .map_err(|e| e.to_string())??;
                let mut summary = format!(
                    "{} updated · {} unchanged · {} skipped · {} failed",
                    result.updated,
                    result.unchanged,
                    result.skipped,
                    result.failures.len()
                );
                if let Some(f) = result.failures.first() {
                    summary.push_str(&format!(" · {} — {}", name(&f.path), f.error));
                }
                if result.failures.iter().any(|f| f.uncertain) {
                    summary.push_str(" · Unconfirmed writes. Check originals before retrying.");
                }
                if result.completed < result.total && !result.cancelled {
                    summary.push_str(" · Interrupted");
                }
                if result.cancelled {
                    summary.push_str(" · Cancelled");
                }
                Ok(summary)
            }
            Self::Recover(id) => {
                core.file_service
                    .recover(id)?
                    .recv()
                    .map_err(|e| e.to_string())??;
                Ok(format!("Reconciled catalog record {id}"))
            }
            Self::External(path, id) => {
                use oxy_core::files::external_apps::{
                    open_with_application, open_with_system_dialog,
                };
                if let Some(id) = id {
                    let app = core.external_apps.application(&id)?;
                    open_with_application(&app.executable_path, &path)
                } else {
                    open_with_system_dialog(&path)
                }
                .map_err(|e| e.to_string())?;
                Ok(String::new())
            }
        }
    }
}

impl Viewer {
    pub fn run_worker<T: Send + 'static>(
        &self,
        label: &'static str,
        work: impl FnOnce(&OxyApp) -> Result<T, String> + Send + 'static,
        finish: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let app = Arc::clone(&self.services.core);
        let (tx, rx) = async_channel::bounded(1);
        let admission = self
            .services
            .core
            .runtime
            .spawn_named(label.into(), move || {
                let _ = tx.try_send(work(&app));
            });
        cx.spawn(async move |this, cx| {
            let result = match admission {
                Err(e) => Err(e.to_string()),
                Ok(_) => rx
                    .recv()
                    .await
                    .unwrap_or_else(|_| Err(format!("{label} stopped"))),
            };
            let _ = this.update(cx, |view, cx| {
                finish(view, result, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn scan_sync_folder(&mut self, cx: &mut Context<Self>) {
        let (Some(session), Some(dir)) =
            (self.library.session.clone(), self.library.directory.clone())
        else {
            return;
        };
        self.collect_sidecars(None, Some(session), dir, cx);
    }
    fn scan_directory(&mut self, root: PathBuf, dir: PathBuf, cx: &mut Context<Self>) {
        self.collect_sidecars(Some(root), None, dir, cx);
    }
    fn collect_sidecars(
        &mut self,
        root: Option<PathBuf>,
        session: Option<String>,
        dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let scan = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.operations.scan = Some(Arc::clone(&scan));
        self.operations.open = false;
        self.operations.busy = true;
        self.operations.notice = Some("Collecting photos with sidecars…".into());
        let epoch = self.grid.epoch;
        self.run_worker(
            "gpui-sidecars",
            move |app| {
                let session = if let Some(root) = root {
                    app.browse.open_folder(root)?.id
                } else {
                    session.ok_or("Missing session")?
                };
                let (paths, skipped) = sidecars(app, session, &dir, &scan)?;
                Ok((dir, paths, skipped))
            },
            move |view, result, _| {
                let state = &mut view.operations;
                state.busy = false;
                state.scan = None;
                state.stopping = false;
                state.notice = None;
                match result {
                    Err(e) => state.notice = Some(e),
                    Ok(_) if view.grid.epoch != epoch => {
                        state.notice = Some("Folder changed. Nothing written.".into());
                    }
                    Ok((_, paths, skipped)) if paths.is_empty() => {
                        state.notice = Some(format!("No eligible files · {skipped} skipped"));
                    }
                    Ok(batch) => {
                        state.folder = Some(batch);
                        state.open = true;
                    }
                }
            },
            cx,
        );
    }
    fn check_sync(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.operations.busy
            || self.management.saving
            || self.closing.is_some()
            || paths.is_empty()
        {
            return;
        }
        if paths.iter().all(|p| {
            oxy_core::contracts::AssetKind::from_path(p)
                == Some(oxy_core::contracts::AssetKind::Raw)
        }) {
            self.submit_operation(Task::Sync(paths, String::new()), cx);
            return;
        }
        self.operations.busy = true;
        self.run_worker(
            "gpui-embedded-check",
            |app| {
                let status = app
                    .metadata_service
                    .provider_status()?
                    .recv()
                    .map_err(|e| e.to_string())??;
                Ok(status.available)
            },
            move |view, result, cx| {
                view.operations.busy = false;
                if view.closing.is_some() {
                    return;
                }
                if matches!(result, Ok(true)) {
                    view.submit_operation(Task::Sync(paths, String::new()), cx);
                } else {
                    view.operations.awaiting_tool = Some(paths);
                    view.settings.open = true;
                    view.settings.page = crate::settings::Section::Media;
                    view.read_settings(cx);
                }
            },
            cx,
        );
    }

    pub(crate) fn resume_sync(&mut self, cx: &mut Context<Self>) {
        if !self.operations.busy
            && !self.management.saving
            && self.closing.is_none()
            && self.settings.open
            && let Some(paths) = self.operations.awaiting_tool.take()
        {
            self.settings.open = false;
            self.submit_operation(Task::Sync(paths, String::new()), cx);
        }
    }

    fn submit_operation(&mut self, mut task: Task, cx: &mut Context<Self>) {
        if self.operations.busy || self.management.saving {
            return;
        }
        self.operations.busy = true;
        if let Task::Sync(_, id) = &mut task {
            self.operations.serial += 1;
            *id = format!("gpui-embedded-{}", self.operations.serial);
            self.operations.request = Some(id.clone());
        }
        self.operations.notice = None;
        let epoch = self.grid.epoch;
        let directory = self.library.directory.is_some();
        let refresh = match &task {
            Task::External(..) => false,
            Task::Files(
                FileOperation::Trash { paths } | FileOperation::DeletePermanently { paths },
            ) => {
                self.catalog.active
                    || paths.iter().any(|p| {
                        self.session.index(p).is_some()
                            || (directory && p.parent() == self.library.directory.as_deref())
                    })
            }
            Task::Files(FileOperation::Copy { .. }) | Task::Recover(..) => directory,
            _ => true,
        };
        let deleting = match &task {
            Task::Files(
                FileOperation::Trash { paths } | FileOperation::DeletePermanently { paths },
            ) => Some(paths.clone()),
            _ => None,
        };
        self.operations.deleting = deleting.is_some();
        let mut remaining = Vec::new();
        if refresh && !directory && deleting.is_none() {
            let affected: std::collections::HashSet<_> = match &task {
                Task::Files(FileOperation::Move { sources, .. }) => {
                    sources.iter().map(PathBuf::as_path).collect()
                }
                _ => Default::default(),
            };
            for i in self.session.indices() {
                if self.session.retired(i) {
                    continue;
                }
                let path = self.session.path(i);
                let next = match &task {
                    Task::Files(FileOperation::Rename { source, new_name }) if path == source => {
                        path.with_file_name(new_name)
                    }
                    Task::Files(FileOperation::Move {
                        destination_dir, ..
                    }) if affected.contains(path) => {
                        destination_dir.join(path.file_name().unwrap_or_default())
                    }
                    _ => path.to_owned(),
                };
                remaining.push(next);
            }
        }
        self.run_worker(
            "gpui-file",
            move |core| task.run(core),
            move |view, result, cx| {
                view.operations.busy = false;
                view.operations.deleting = false;
                view.operations.request = None;
                view.operations.progress = None;
                view.operations.stopping = false;
                let success = result.is_ok();
                let deleting_photos = deleting.is_some();
                if let Some(paths) = deleting {
                    // The undo window already moved the selection. Keep the live view
                    // and its textures unless we need a fresh query or paging cursor.
                    if success {
                        for path in paths {
                            if let Some((i, image)) =
                                view.grid.retire_hidden(&mut view.session, &path)
                            {
                                if let Some(image) = image {
                                    cx.drop_image(image.image, None);
                                }
                                view.management.dirty.remove(&i);
                                view.management.failed.remove(&i);
                                if !view.catalog.active {
                                    view.library.total = view.library.total.saturating_sub(1);
                                }
                            }
                        }
                    } else {
                        view.session.restore_pending(&paths);
                    }
                }
                view.operations.notice = match result {
                    Ok(_) if deleting_photos => None,
                    Ok(message) => Some(message),
                    Err(e) => Some(format!("Check files before retrying · {e}")),
                };
                if refresh && view.grid.epoch == epoch {
                    if view.catalog.active {
                        view.catalog.dirty = true;
                        if deleting_photos && view.session.current().is_none() {
                            view.grid.shown = true;
                        }
                    } else if deleting_photos
                        && success
                        && view.library.next.is_none()
                        && !view.library.paging
                        && view.library.failed.is_none()
                    {
                        if view.session.all_retired() {
                            view.clear_folder(cx);
                        }
                    } else if view.library.directory.is_some() {
                        view.refresh(cx);
                    } else if !success {
                        // Some source files may already have moved. Never replay the request.
                        view.clear_selection(cx);
                    } else {
                        let shown = view.grid.shown;
                        view.clear_folder(cx);
                        view.grid.shown = shown && !remaining.is_empty();
                        view.add(remaining, cx);
                    }
                }
                if view.settings.open {
                    view.read_settings(cx);
                }
            },
            cx,
        );
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if let (Some(session), Some(dir)) = (&self.library.session, &self.library.directory) {
            self.browse(Operation::Refresh(session.clone(), dir.clone()), cx);
        }
    }

    pub fn file_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        use Action::*;
        if self.smoke || self.probe.is_some() {
            return;
        }
        if let Undo(id) = action {
            self.undo_removal(id, cx.background_executor().now());
            return;
        }
        if let DismissFailure(id) = action {
            self.operations.pending.dismiss_failure(id);
            return;
        }
        if action == RetryTags {
            self.services.core.tag_sync.schedule();
            return;
        }
        if action == StopSync {
            self.operations.stopping = true;
            if let Some(scan) = &self.operations.scan {
                scan.store(true, std::sync::atomic::Ordering::Release);
            }
            if let Some(p) = &self.operations.progress {
                self.services.core.jobs.cancel(&p.job_id);
            }
            return;
        }
        if action == Close {
            self.operations.folder = None;
            self.operations.zoom = None;
            self.operations.open = false;
            self.operations.rename = None;
            self.operations.notice = None;
            return;
        }
        if self.operations.busy || self.management.saving || self.picking {
            return;
        }
        if action == EditZoom && self.can_zoom() && !self.grid.shown {
            self.input = Default::default();
            self.operations.zoom = Some(self.zoom_label().trim_end_matches('%').to_owned());
            self.operations.open = true;
            return;
        }
        if action == SetZoom {
            if let Some(value) = self.operations.zoom.as_deref().and_then(percent) {
                let zoom = value > self.loupe.fit;
                self.loupe
                    .set_factor(value.max(self.loupe.fit), self.zoom && zoom);
                self.zoom = zoom;
                self.operations.zoom = None;
                self.operations.open = false;
            }
            return;
        }
        if action == ScanFolder {
            self.scan_sync_folder(cx);
            return;
        }
        if action == WriteFolder {
            if let Some((_, paths, _)) = self.operations.folder.take() {
                self.operations.open = false;
                self.check_sync(paths, cx);
            }
            return;
        }
        if action == Menu {
            self.operations.open = true;
            return;
        }
        if action == Refresh {
            self.check_roots(cx);
            if self.catalog.active {
                self.catalog_action(crate::browsing::catalog::Browse::Reload, cx);
            } else if self.library.session.is_none() {
                self.resume_library(cx);
            } else {
                self.refresh(cx);
            }
            return;
        }
        if let Recover(id) = action {
            self.submit_operation(Task::Recover(id), cx);
            return;
        }
        if action == SaveName {
            if let Some((source, new_name)) = self.operations.rename.take() {
                self.operations.open = false;
                self.submit_operation(Task::Files(FileOperation::Rename { source, new_name }), cx);
            }
            return;
        }
        let paths = self.grid.targets(&self.session);
        let Some(path) = self.session.current().map(ToOwned::to_owned) else {
            return;
        };
        if paths.is_empty() || !paths.contains(&path) {
            return;
        }
        self.operations.open = false;
        match action {
            Reveal => cx.reveal_path(&path),
            OpenWith(i) => {
                if let Ok(settings) = self.services.core.external_apps.get()
                    && let Some(app) = settings.apps.get(i)
                {
                    self.submit_operation(Task::External(path, Some(app.id.clone())), cx);
                }
            }
            System => self.submit_operation(Task::External(path, None), cx),
            Rename if paths.len() == 1 => {
                self.operations.open = true;
                self.operations.rename = Some((path.clone(), name(&path)));
            }
            Copy | Move => {
                self.picking = true;
                let choice = cx.prompt_for_paths(PathPromptOptions {
                    files: false,
                    directories: true,
                    multiple: false,
                    prompt: Some(
                        if action == Move {
                            self.layout.text("Move here")
                        } else {
                            self.layout.text("Copy here")
                        }
                        .into(),
                    ),
                });
                cx.spawn(async move |this, cx| {
                    let selected = choice.await;
                    let _ = this.update(cx, |view, cx| {
                        view.picking = false;
                        match selected {
                            Ok(Ok(Some(mut dirs))) if dirs.len() == 1 => {
                                let destination_dir = dirs.remove(0);
                                let op = if action == Move {
                                    FileOperation::Move {
                                        sources: paths,
                                        destination_dir,
                                    }
                                } else {
                                    FileOperation::Copy {
                                        sources: paths,
                                        destination_dir,
                                    }
                                };
                                view.submit_operation(Task::Files(op), cx);
                            }
                            Ok(Ok(None)) => {}
                            _ => {
                                view.operations.notice =
                                    Some("Could not choose destination".into());
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            Delete => {
                self.defer_removal(deferred::Removal::Photos(paths, self.library.permanent), cx);
            }
            Sync => {
                let mut detail = format!("{} photo(s)", paths.len());
                for p in paths.iter().take(4) {
                    detail.push_str(&format!("\n{}", p.display()));
                }
                if paths.len() > 4 {
                    detail.push_str("\n…");
                }
                let answer = window.prompt(
                    PromptLevel::Warning,
                    self.layout.text("Write XMP metadata into original files?"),
                    Some(&detail),
                    &[
                        self.layout.text("Cancel"),
                        self.layout.text("Write originals"),
                    ],
                    cx,
                );
                self.picking = true;
                cx.spawn(async move |this, cx| {
                    let confirm = matches!(answer.await, Ok(1));
                    let _ = this.update(cx, |view, cx| {
                        view.picking = false;
                        if confirm {
                            view.check_sync(paths, cx);
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => {}
        }
    }
}
fn percent(input: &str) -> Option<f32> {
    input
        .trim()
        .trim_end_matches('%')
        .trim()
        .parse::<f32>()
        .ok()
        .filter(|v| (0.01..=400.0).contains(v))
        .map(|v| v / 100.)
}

fn sidecars(
    app: &OxyApp,
    session: String,
    dir: &std::path::Path,
    stop: &std::sync::atomic::AtomicBool,
) -> Result<(Vec<PathBuf>, usize), String> {
    use oxy_core::contracts::{AssetKind, AssetQuery};
    let mut paths = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut skipped = 0;
    let mut cursor = 0;
    let mut revision = None;
    loop {
        if app.runtime.is_stopping() || stop.load(std::sync::atomic::Ordering::Acquire) {
            return Err("Cancelled".into());
        }
        let result = app.browse.list_assets(
            session.clone(),
            Some(dir.to_owned()),
            AssetQuery {
                page_size: Some(250),
                ..Default::default()
            },
            Some(cursor),
            revision,
        )?;
        if result.progress.stage == "stale"
            || result.page.next_cursor.is_some_and(|next| next <= cursor)
        {
            return Err("Folder changed. Nothing written.".into());
        }
        for photo in result.page.items {
            if !seen.insert(photo.path.clone()) {
                continue;
            }
            if photo.has_sidecar && matches!(photo.kind, AssetKind::Jpeg | AssetKind::Heif) {
                paths.push(photo.path);
            } else {
                skipped += 1;
            }
        }
        let Some(next) = result.page.next_cursor else {
            break;
        };
        cursor = next;
        revision = result.snapshot_revision;
    }
    Ok((paths, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::Duration;

    #[test]
    fn zoom_accepts_fractional_percent_and_rejects_non_finite_values() {
        assert_eq!(percent(" 125.5% "), Some(1.255));
        for invalid in ["NaN", "inf", "0", "401", ""] {
            assert!(percent(invalid).is_none());
        }
    }

    #[test]
    fn copy_move_rename_preserve_sidecars_and_refuse_collisions() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let profile = crate::app::profile::Profile::under(&root);
        let (app, _events) = OxyApp::open(profile.paths()).unwrap();
        let source = root.join("one.jpg");
        image::RgbImage::new(20, 16).save(&source).unwrap();
        fs::write(source.with_extension("xmp"), b"original sidecar").unwrap();
        let dir = root.join("copy");
        fs::create_dir(&dir).unwrap();
        let copy = || {
            Task::Files(FileOperation::Copy {
                sources: vec![source.clone()],
                destination_dir: dir.clone(),
            })
            .run(&app)
        };
        copy().unwrap();
        let copied = dir.join("one.jpg");
        assert_eq!(fs::read(&copied).unwrap(), fs::read(&source).unwrap());
        assert!(copy().is_err());
        Task::Files(FileOperation::Rename {
            source: copied,
            new_name: "two.jpg".into(),
        })
        .run(&app)
        .unwrap();
        Task::Files(FileOperation::Move {
            sources: vec![dir.join("two.jpg")],
            destination_dir: root.clone(),
        })
        .run(&app)
        .unwrap();
        assert!(!dir.join("two.xmp").exists());
        assert_eq!(fs::read(root.join("two.xmp")).unwrap(), b"original sidecar");
        assert_eq!(
            fs::read(root.join("two.jpg")).unwrap(),
            fs::read(source).unwrap()
        );
        let session = app.browse.open_folder(root.clone()).unwrap();
        fs::write(dir.join("skip.jpg"), b"nested").unwrap();
        let (eligible, _) = sidecars(&app, session.id.clone(), &root, &false.into()).unwrap();
        assert_eq!(eligible.len(), 2);
        assert!(sidecars(&app, session.id, &root, &true.into()).is_err());
        assert!(app.file_service.pending_recovery().unwrap().is_empty());
        assert!(app.shutdown(Duration::from_secs(5)));
    }
}
