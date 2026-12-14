//! Active and background trees have independent sessions and revision counters.
use super::library::Operation;
use crate::Viewer;
use gpui::Context;
use oxy_core::contracts::{DirectoryTreeNode, DirectoryTreeSnapshot};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

pub(super) type Node = (usize, PathBuf, bool, bool);

#[derive(Default)]
pub struct Roots {
    pub(super) order: std::cell::RefCell<super::folders::OrderingCache>,
    pub(super) parked: HashMap<PathBuf, Tree>,
    pub(super) unavailable: HashMap<PathBuf, String>,
    pub(super) retried: HashSet<PathBuf>,
    generation: u64,
    unchecked: std::collections::VecDeque<PathBuf>,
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
    pub(crate) fn failure(&self, path: &std::path::Path) -> Option<&str> {
        self.unavailable.get(path).map(String::as_str)
    }

    #[cfg(feature = "quality-check")]
    pub(crate) fn offline_counts(&self) -> (usize, usize) {
        (self.unavailable.len(), self.retried.len())
    }

    pub fn forget(&mut self, path: &std::path::Path) {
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
    pub fn check_roots(&mut self, cx: &mut Context<Self>) {
        self.roots.generation += 1;
        let generation = self.roots.generation;
        self.roots
            .unavailable
            .retain(|p, _| self.library.roots.contains(p));
        self.roots
            .parked
            .retain(|p, _| self.library.roots.contains(p));
        self.roots.unchecked = self.library.roots.iter().cloned().collect();
        // Keep slower network volumes independent without spawning a worker for every root.
        for _ in 0..3 {
            self.check_next_root(generation, cx);
        }
    }

    fn check_next_root(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(root) = self.roots.unchecked.pop_front() else {
            return;
        };
        let path = root.clone();
        self.run_worker(
            "gpui-check-roots",
            move |_| oxy_core::library::LibraryService::check_root(&path),
            move |view, result, cx| {
                if generation != view.roots.generation || view.closing.is_some() {
                    return;
                }
                if view.library.roots.contains(&root) {
                    match result {
                        Ok(_) => {
                            view.roots.unavailable.remove(&root);
                            view.roots.retried.remove(&root);
                        }
                        Err(e) => {
                            view.roots.unavailable.insert(root, e);
                        }
                    }
                }
                view.check_next_root(generation, cx);
            },
            cx,
        );
    }
    pub fn retry_root(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(root) = self.library.roots.get(i).cloned() else {
            return;
        };
        let dir = self
            .history
            .destination(std::slice::from_ref(&root))
            .map_or_else(|| root.clone(), |p| p.1);
        self.roots.retried.insert(root.clone());
        self.browse(Operation::Resume(root, dir), cx);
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
