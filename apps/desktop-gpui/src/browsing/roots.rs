//! Active and background trees have independent sessions and revision counters.
use super::library::Operation;
use crate::Viewer;
use gpui::Context;
use oxy_core::contracts::{DirectoryTreeNode, DirectoryTreeSnapshot};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

pub(super) type Node = (usize, PathBuf, bool, bool);

#[derive(Default)]
pub struct Roots {
    pub(super) order: std::cell::RefCell<super::folders::OrderingCache>,
    pub(super) parked: HashMap<PathBuf, Tree>,
    unavailable: HashMap<PathBuf, String>,
    pub(super) retried: HashSet<PathBuf>,
    unchecked: std::collections::VecDeque<PathBuf>,
    checking: HashSet<PathBuf>,
    retry_navigation: HashMap<PathBuf, usize>,
    pub(crate) after: bool,
}
pub(super) struct Tree {
    pub id: String,
    pub revision: Option<u64>,
    pub nodes: Vec<Node>,
}
fn flatten(node: DirectoryTreeNode, depth: usize, rows: &mut Vec<Node>) {
    rows.push((
        depth,
        node.entry.path,
        node.expanded,
        node.entry.has_children,
    ));
    if node.expanded
        && let Some(children) = node.children
    {
        for child in children {
            flatten(child, depth + 1, rows);
        }
    }
}

impl Roots {
    fn next_check(&mut self) -> Option<PathBuf> {
        if self.checking.len() >= 3 {
            return None;
        }
        let index = self
            .unchecked
            .iter()
            .position(|p| !self.checking.contains(p))?;
        let path = self.unchecked.remove(index)?;
        self.checking.insert(path.clone());
        Some(path)
    }

    // A cached page cannot establish reachability. A newer queued request
    // (refresh, retry or a tree failure) supersedes the in-flight check.
    fn checked(&mut self, root: &Path, result: Result<(), String>) -> Option<usize> {
        if !self.checking.remove(root) || self.unchecked.iter().any(|p| p == root) {
            return None;
        }
        let retry = self.retry_navigation.remove(root);
        match result {
            Ok(()) => {
                self.unavailable.remove(root);
                self.retried.remove(root);
            }
            Err(error) => {
                self.unavailable.insert(root.to_owned(), error);
                if retry.is_some() {
                    self.retried.insert(root.to_owned());
                }
            }
        }
        retry
    }

    pub(crate) fn failure(&self, path: &Path) -> Option<&str> {
        self.unavailable.get(path).map(String::as_str)
    }

    #[cfg(feature = "quality-check")]
    pub(crate) fn offline_counts(&self) -> (usize, usize) {
        (self.unavailable.len(), self.retried.len())
    }

    pub fn forget(&mut self, path: &Path) {
        self.unchecked.retain(|p| p != path);
        self.retry_navigation.remove(path);
        self.checking.remove(path);
        self.parked.remove(path);
        self.unavailable.remove(path);
        self.retried.remove(path);
    }
}
impl Viewer {
    pub(super) fn park_tree(&mut self) {
        let l = &mut self.library;
        if let (Some(root), Some(id)) = (&l.root, &l.session)
            && l.roots.contains(root)
        {
            self.roots.parked.insert(
                root.clone(),
                Tree {
                    id: id.clone(),
                    revision: l.revision.take(),
                    nodes: std::mem::take(&mut l.nodes),
                },
            );
        }
    }
    pub fn receive_tree(&mut self, tree: DirectoryTreeSnapshot, cx: &mut Context<Self>) {
        if self.library.session.as_ref() == Some(&tree.session_id) {
            self.library.apply_tree(tree);
            if self.library.revealing && !self.library.tree_busy {
                self.reveal_directory(cx);
            }
        } else if let Some(t) = self.roots.parked.get_mut(&tree.root.entry.path)
            && t.id == tree.session_id
            && t.revision.is_none_or(|rev| rev < tree.revision)
        {
            t.revision = Some(tree.revision);
            t.nodes.clear();
            flatten(tree.root, 0, &mut t.nodes);
        }
    }
    pub(crate) fn tree_failed(&mut self, session: &str, directory: &Path, cx: &mut Context<Self>) {
        let root = if self.library.session.as_deref() == Some(session) {
            // A failed expansion collapses the node. Don't auto-expand it again.
            if self
                .library
                .directory
                .as_ref()
                .is_some_and(|p| p.starts_with(directory))
            {
                self.library.revealing = false;
            }
            self.library.root.clone()
        } else {
            self.roots
                .parked
                .iter()
                .find(|(_, tree)| tree.id == session)
                .map(|(root, _)| root.clone())
        };
        if let Some(root) = root {
            self.recheck_root(root, cx);
        }
    }

    pub(super) fn recheck_root(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        if self.library.roots.contains(&root)
            && self.roots.failure(&root).is_none()
            && !self.roots.unchecked.contains(&root)
        {
            self.roots.unchecked.push_front(root);
            self.check_next_root(cx);
        }
    }

    pub fn check_roots(&mut self, cx: &mut Context<Self>) {
        self.roots.retry_navigation.clear();
        self.roots
            .retried
            .retain(|p| self.library.roots.contains(p));
        self.roots
            .unavailable
            .retain(|p, _| self.library.roots.contains(p));
        self.roots
            .parked
            .retain(|p, _| self.library.roots.contains(p));
        self.roots.unchecked = self.library.roots.iter().cloned().collect();
        self.check_next_root(cx);
    }

    fn check_next_root(&mut self, cx: &mut Context<Self>) {
        // Keep slower network volumes independent without spawning a worker for every root.
        while let Some(root) = self.roots.next_check() {
            let path = root.clone();
            self.run_worker(
                "gpui-check-roots",
                move |_| oxy_core::library::LibraryService::check_root(&path),
                move |view, result, cx| {
                    if view.closing.is_some() {
                        return;
                    }
                    if !view.library.roots.contains(&root) {
                        view.roots.forget(&root);
                    } else if let Some(navigation) = view.roots.checked(&root, result)
                        && view.library.generation == navigation
                    {
                        if view.roots.failure(&root).is_some() {
                            view.library.failed_root = Some(root);
                        } else if view.can_load()
                            && let Some((root, dir)) =
                                view.history.destination(std::slice::from_ref(&root))
                        {
                            view.browse(Operation::Resume(root, dir), cx);
                        }
                    }
                    view.check_next_root(cx);
                },
                cx,
            );
        }
    }
    pub fn retry_root(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(root) = self.library.roots.get(i).cloned() else {
            return;
        };
        self.roots
            .retry_navigation
            .insert(root.clone(), self.library.generation);
        self.roots.unchecked.retain(|p| p != &root);
        self.roots.unchecked.push_front(root);
        self.check_next_root(cx);
    }
    pub fn parked_folder(
        &mut self,
        root_index: usize,
        node: usize,
        expand: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.library.roots.get(root_index) else {
            return;
        };
        let Some(tree) = self.roots.parked.get(root) else {
            return;
        };
        let Some((_, path, expanded, _)) = tree.nodes.get(node) else {
            return;
        };
        let id = tree.id.clone();
        let path = path.clone();
        if expand {
            let next = !*expanded;
            self.run_worker(
                "gpui-background-tree",
                move |app| app.browse.set_directory_expanded(id, path, next),
                |v, result, cx| match result {
                    Ok(tree) => v.receive_tree(tree, cx),
                    Err(e) => v.library.notice = Some(e),
                },
                cx,
            );
        } else {
            self.browse(Operation::Directory(id, path), cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "quality-check")]
    #[test]
    fn offline_view_keeps_the_cached_page_until_a_real_retry_succeeds() {
        use crate::app::{profile::Profile, services::Services};
        use gpui::AppContext;
        use std::{
            sync::Arc,
            time::{Duration, Instant},
        };

        let temp = tempfile::tempdir().unwrap();
        let profile = Profile::under(temp.path());
        let drive = temp.path().canonicalize().unwrap().join("camera");
        let parked = drive.with_file_name("detached");
        std::fs::create_dir(&drive).unwrap();
        image::RgbImage::new(16, 12)
            .save(drive.join("photo.jpg"))
            .unwrap();
        let (app, events) = oxy_core::OxyApp::open(profile.paths()).unwrap();
        let app = Arc::new(app);
        let roots = app.library_service.add_root(&drive).unwrap();
        crate::browsing::library::page(&app, Operation::Open(drive.clone()), 1, Default::default())
            .unwrap();
        std::fs::rename(&drive, &parked).unwrap();

        let services =
            Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
        let cx = gpui::TestAppContext::single();
        let model = cx.update(|cx| {
            cx.new(|cx| {
                let mut v = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
                v.library.roots = roots;
                // Simulate a disconnection after startup checks. Only the failed
                // tree expansion can signal loss of the source on this visit.
                v.resume_library(cx);
                v
            })
        });
        let wait = |ready: fn(&Viewer) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                cx.run_until_parked();
                cx.update(|cx| {
                    model.update(cx, |v, cx| {
                        if v.services.changes.try_recv().is_ok() {
                            v.apply_changes(cx);
                        }
                    });
                });
                if cx.read(|cx| ready(model.read(cx))) {
                    break;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait(|v| !v.library.busy && v.session.len() == 1 && v.roots.offline_counts() == (1, 0));
        // A second cached page must not undo the completed check.
        cx.update(|cx| model.update(cx, Viewer::resume_library));
        wait(|v| !v.library.busy && v.session.len() == 1);
        cx.read(|cx| assert_eq!(model.read(cx).roots.offline_counts(), (1, 0)));
        cx.update(|cx| model.update(cx, |v, cx| v.retry_root(0, cx)));
        wait(|v| v.roots.offline_counts() == (1, 1));
        cx.read(|cx| assert_eq!(model.read(cx).session.path(0), drive.join("photo.jpg")));
        std::fs::rename(&parked, &drive).unwrap();
        cx.update(|cx| model.update(cx, |v, cx| v.retry_root(0, cx)));
        wait(|v| !v.library.busy && v.roots.offline_counts() == (0, 0));
        cx.quit();
        assert!(app.shutdown(Duration::from_secs(5)));
    }

    #[test]
    fn only_the_latest_check_can_clear_offline_and_relink() {
        let mut roots = Roots::default();
        let root = PathBuf::from("camera");
        roots.unchecked.push_back(root.clone());
        assert_eq!(roots.next_check().unwrap(), root);
        roots.checked(&root, Err("missing".into()));
        assert_eq!(roots.failure(&root), Some("missing"));

        roots.retry_navigation.insert(root.clone(), 7);
        roots.unchecked.push_front(root.clone());
        assert_eq!(roots.next_check().unwrap(), root);
        assert_eq!(roots.checked(&root, Err("still missing".into())), Some(7));
        assert!(roots.retried.contains(&root));

        roots.unchecked.push_back(root.clone());
        assert_eq!(roots.next_check().unwrap(), root);
        roots.unchecked.push_back(root.clone());
        assert!(roots.next_check().is_none());
        roots.checked(&root, Ok(()));
        assert_eq!(roots.failure(&root), Some("still missing"));
        assert!(roots.retried.contains(&root));
        assert_eq!(roots.next_check().unwrap(), root);
        roots.checked(&root, Ok(()));
        assert!(roots.failure(&root).is_none());
        assert!(!roots.retried.contains(&root));
    }
}
