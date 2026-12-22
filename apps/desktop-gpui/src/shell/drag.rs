//! Resolve native file drops off the UI thread. Register directories in drop order and keep successful imports.
use crate::{Viewer, browsing::library::Operation};
use gpui::{Context, ExternalDragPayload, ExternalPaths, FileDragPaths, Window, div, prelude::*};
use gpui_kit::component::ActiveTheme;
use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
};

#[derive(Default)]
pub struct Prepared {
    source: Option<usize>,
    files: Arc<OnceLock<FileDragPaths>>,
}
pub struct Root(pub PathBuf);
pub struct Badge(pub String);
impl Render for Badge {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(cx.theme().popover)
            .text_color(cx.theme().foreground)
            .rounded(cx.theme().radius)
            .p_2()
            .child(self.0.clone())
    }
}

// Grid and filmstrip prime a native drag on mouse-down, including ordinary
// clicks. Keep video and mixed selections out of this photo-only operation.
fn can_prepare_drag(paths: &[PathBuf]) -> bool {
    !paths
        .iter()
        .any(|path| oxy_media::video::is_video_candidate(path))
}

impl Viewer {
    pub fn prepare_drag(&mut self, index: usize, cx: &mut Context<Self>) {
        self.grid.drag = Prepared::default();
        if !self.can_load() || self.operations.busy {
            return;
        }
        let paths = if self.grid.shown && self.grid.selected.contains(&index) {
            self.grid.targets(&self.session)
        } else {
            vec![self.session.path(index).to_owned()]
        };
        if !can_prepare_drag(&paths) {
            return;
        }
        self.grid.drag.source = Some(index);
        let files = Arc::clone(&self.grid.drag.files);
        self.run_worker(
            "gpui-drag",
            move |_| {
                let paths =
                    oxy_core::files::drag::prepare_drag_paths(paths).map_err(|e| e.to_string())?;
                #[cfg(windows)]
                let paths = oxy_core::files::drag::shell_drag_paths(&paths);
                let _ = files.set(FileDragPaths::new(
                    paths.into_iter().map(|path| (path, false)),
                ));
                Ok(())
            },
            move |view, result, _| {
                if view.grid.drag.source == Some(index)
                    && let Err(e) = result
                {
                    view.operations.notice = Some(e);
                }
            },
            cx,
        );
    }
    pub fn drag_payload(&self, index: usize) -> Option<ExternalDragPayload> {
        if self.grid.drag.source != Some(index) || !self.can_load() {
            return None;
        }
        self.grid
            .drag
            .files
            .get()
            .cloned()
            .map(ExternalDragPayload::Files)
    }
    pub fn drop_files(&mut self, files: &ExternalPaths, _: &mut Window, cx: &mut Context<Self>) {
        if !self.can_load() || self.operations.busy || self.library.busy {
            return;
        }
        self.import_paths(files.paths().to_vec(), cx);
    }

    pub fn import_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.register_paths(paths, false, cx);
    }

    pub(super) fn retry_imports(&mut self, cx: &mut Context<Self>) {
        let paths = self.imports.failed.iter().map(|(p, _)| p.clone()).collect();
        self.register_paths(paths, true, cx);
    }

    fn register_paths(&mut self, paths: Vec<PathBuf>, retry: bool, cx: &mut Context<Self>) {
        if self.picking
            || paths.is_empty()
            || self.management.saving
            || self.operations.busy
            || (self.library.busy && !self.library.paging)
        {
            return;
        }
        self.picking = true;
        if !retry {
            self.imports.dismiss();
        }
        self.imports.generation += 1;
        self.imports.visible = true;
        self.imports.failed.clear();
        self.imports.registering = paths.clone();
        let generation = self.imports.generation;
        self.run_worker(
            "gpui-drop",
            move |app| {
                let mut roots = None;
                let mut photos = Vec::new();
                let mut registered = Vec::new();
                let mut errors = Vec::new();
                let mut seen = std::collections::HashSet::new();
                for path in paths {
                    if app.runtime.is_stopping() {
                        break;
                    }
                    match oxy_core::files::relocation_directory(&path) {
                        Ok(dir) if seen.insert(dir.clone()) => {
                            match app.library_service.add_root(&dir) {
                                Ok(items) => {
                                    roots = Some(items);
                                    registered.push(dir);
                                }
                                Err(e) => errors.push((path, e)),
                            }
                        }
                        Ok(_) => {}
                        Err(e) => match app.files.get_asset(path.clone()) {
                            Ok(photo) => photos.push(photo.path),
                            Err(_) => errors.push((path, e.to_string())),
                        },
                    }
                }
                Ok((roots, registered, photos, errors))
            },
            move |v, result, cx| {
                v.picking = false;
                v.imports.registering.clear();
                match result {
                    Err(e) => {
                        v.imports.dismiss();
                        v.operations.notice = Some(e);
                    }
                    Ok((roots, registered, photos, errors)) => {
                        if let Some(updated) = roots {
                            v.set_library_roots(updated, cx);
                        }
                        let imports = &mut v.imports;
                        let first = registered.first().cloned();
                        if imports.generation == generation {
                            imports.roots.extend(registered);
                            imports.failed = errors;
                            imports.complete.retain(|p, _| imports.roots.contains(p));
                            imports.settle_failures();
                            v.finish_import(cx);
                        }
                        if let Some(dir) = first {
                            v.browse(Operation::Imported(dir), cx);
                        } else if !photos.is_empty() {
                            v.open_photos(photos, cx);
                        }
                    }
                }
            },
            cx,
        );
    }

    pub(crate) fn finish_import(&mut self, cx: &mut Context<Self>) {
        let state = &self.imports;
        if !state.visible || state.pending() || !state.failed.is_empty() {
            return;
        }
        if state.roots.is_empty() {
            self.imports.dismiss();
            return;
        }
        let generation = state.generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(6))
                .await;
            let _ = this.update(cx, |v, cx| {
                if v.imports.generation == generation {
                    v.imports.dismiss();
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

pub(crate) enum IndexOutcome {
    Complete(usize),
    Failed,
}

#[derive(Default)]
pub struct Imports {
    generation: usize,
    registering: Vec<PathBuf>,
    roots: Vec<PathBuf>,
    complete: std::collections::HashMap<PathBuf, usize>,
    index_failed: std::collections::HashSet<PathBuf>,
    pub(super) failed: Vec<(PathBuf, String)>,
    pub(super) visible: bool,
    pub(super) expanded: bool,
    pub preview: Option<String>,
}

impl Imports {
    pub(super) fn dismiss(&mut self) {
        *self = Self {
            generation: self.generation + 1,
            ..Default::default()
        };
    }
    pub(crate) fn record(
        &mut self,
        updates: std::collections::HashMap<PathBuf, IndexOutcome>,
    ) -> bool {
        // A small directory can finish indexing before registration returns its canonical path.
        let was_pending = self.pending();
        if self.visible {
            for (root, outcome) in updates {
                if !self.registering.is_empty() || self.roots.contains(&root) {
                    match outcome {
                        IndexOutcome::Complete(count) => {
                            self.index_failed.remove(&root);
                            let old = self.complete.entry(root).or_default();
                            *old = (*old).max(count);
                        }
                        IndexOutcome::Failed if !self.complete.contains_key(&root) => {
                            self.index_failed.insert(root);
                        }
                        IndexOutcome::Failed => {}
                    }
                }
            }
            if self.registering.is_empty() {
                self.settle_failures();
            }
        }
        was_pending && !self.pending()
    }

    fn settle_failures(&mut self) {
        if self.index_failed.is_empty() {
            return;
        }
        // Only registered roots belong to this drop. Move failed ones into the
        // existing retry list, so a retry does not count a registration twice.
        self.roots.retain(|root| {
            if self.index_failed.contains(root) {
                self.failed
                    .push((root.clone(), "Folder indexing failed".into()));
                false
            } else {
                true
            }
        });
        self.index_failed.clear();
    }
    pub(super) fn pending(&self) -> bool {
        !self.registering.is_empty() || self.roots.iter().any(|p| !self.complete.contains_key(p))
    }
    pub(super) fn message(&self, chinese: bool) -> String {
        let folders = self.roots.len();
        let failed = self.failed.len();
        let total = folders + failed + self.registering.len();
        let count: usize = self.complete.values().sum();
        match (self.pending(), failed == 0, chinese) {
            (true, _, true) => format!("正在导入 {total} 个文件夹…"),
            (true, _, false) => format!("Importing {total} folder(s)…"),
            (_, false, true) => format!("已导入 {folders} 个文件夹，{failed} 项失败"),
            (_, false, false) => format!("Imported {folders} folder(s) · {failed} failed"),
            (_, _, true) => format!("已导入 {folders} 个文件夹，{count} 张照片"),
            (_, _, false) => format!("Imported {folders} folder(s) · {count} photos"),
        }
    }
    pub(super) fn details(
        &self,
        layout: crate::workspace::Layout,
    ) -> impl Iterator<Item = String> + '_ {
        self.registering
            .iter()
            .map(move |p| format!("{} · {}", p.display(), layout.text("Registering…")))
            .chain(self.roots.iter().map(move |p| {
                let stage = self.complete.get(p).map_or_else(
                    || layout.text("Indexing…").to_owned(),
                    |n| {
                        if layout.chinese {
                            format!("{n} 张照片")
                        } else {
                            format!("{n} photos")
                        }
                    },
                );
                format!("{} · {stage}", p.display())
            }))
            .chain(
                self.failed
                    .iter()
                    .map(move |(p, e)| format!("{} · {}", p.display(), layout.text(e))),
            )
    }
}

pub fn preview(paths: &[PathBuf]) -> String {
    let mut label = paths
        .iter()
        .take(4)
        .map(|p| crate::workspace::name(p))
        .collect::<Vec<_>>()
        .join(" · ");
    if paths.len() > 4 {
        label.push_str(&format!(" +{}", paths.len() - 4));
    }
    label
}

#[cfg(test)]
mod tests {
    use super::IndexOutcome::{Complete, Failed};
    #[test]
    fn clicking_a_video_never_primes_a_photo_drag() {
        assert!(!super::can_prepare_drag(&["clip.MP4".into()]));
        assert!(!super::can_prepare_drag(&[
            "photo.jpg".into(),
            "clip.mov".into()
        ]));
        assert!(super::can_prepare_drag(&[
            "photo.jpg".into(),
            "raw.ARW".into()
        ]));
    }

    #[test]
    fn completion_before_registration_and_unrelated_index_events() {
        let mut state = super::Imports {
            visible: true,
            registering: vec!["drop".into()],
            ..Default::default()
        };
        assert!(!state.record([("root".into(), Complete(2))].into()));
        state.registering.clear();
        state.roots = vec!["root".into(), "other".into()];
        assert!(
            !state.record(
                [
                    ("elsewhere".into(), Complete(99)),
                    ("root".into(), Complete(1))
                ]
                .into()
            )
        );
        assert!(state.record([("other".into(), Complete(3))].into()));
        assert_eq!(state.message(false), "Imported 2 folder(s) · 5 photos");
        assert!(!state.record([("other".into(), Complete(3))].into()));
        state.dismiss();
        assert!(!state.visible);
        assert!(state.complete.is_empty());
    }

    #[test]
    fn indexing_failure_before_or_after_registration_stops_waiting_and_allows_retry() {
        let mut state = super::Imports {
            visible: true,
            registering: vec!["drop".into()],
            ..Default::default()
        };
        assert!(!state.record([("first".into(), Failed), ("unrelated".into(), Failed)].into()));
        state.registering.clear();
        state.roots = vec!["first".into(), "second".into(), "third".into()];
        state.settle_failures();
        assert!(state.pending());
        assert!(state.record([("second".into(), Complete(5)), ("third".into(), Failed)].into()));
        assert!(!state.pending());
        assert_eq!(state.message(false), "Imported 1 folder(s) · 2 failed");
        assert_eq!(
            state
                .failed
                .iter()
                .map(|(p, _)| p.to_str().unwrap())
                .collect::<Vec<_>>(),
            ["first", "third"]
        );
        state.roots.extend(state.failed.drain(..).map(|(p, _)| p));
        state.settle_failures();
        assert!(state.pending());
        assert!(
            state.record([("first".into(), Complete(1)), ("third".into(), Complete(2))].into())
        );
        assert_eq!(state.message(false), "Imported 3 folder(s) · 8 photos");
    }

    #[test]
    fn drag_preview_limits_names() {
        let paths = ["a", "b", "c", "d", "e", "f"].map(std::path::PathBuf::from);
        assert_eq!(super::preview(&paths), "a · b · c · d +2");
    }
}
