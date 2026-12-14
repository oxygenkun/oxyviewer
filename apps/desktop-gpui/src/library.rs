//! Browse through core snapshots. A button requests one more page, never a recursive scan.
use oxy_core::{
    OxyApp,
    contracts::{AssetQuery, AssetSummary, DirectoryTreeNode, DirectoryTreeSnapshot},
};
use std::path::PathBuf;

#[derive(Clone)]
pub struct Cursor {
    session: String,
    directory: PathBuf,
    offset: usize,
    revision: Option<u64>,
}

pub enum Operation {
    Add(PathBuf),
    Open(PathBuf),
    More(Cursor),
    Directory(String, PathBuf),
}

pub struct Page {
    pub items: Vec<AssetSummary>,
    pub session: String,
    pub directory: PathBuf,
    pub next: Option<Cursor>,
}

#[derive(Default)]
pub struct Library {
    pub roots: Vec<PathBuf>,
    pub session: Option<String>,
    pub directory: Option<PathBuf>,
    pub nodes: Vec<(usize, PathBuf, bool, bool)>,
    pub revision: Option<u64>,
    pub generation: usize,
    pub paging: bool,
    pub tree_busy: bool,
    pub tree_dirty: bool,
    pub next: Option<Cursor>,
    pub busy: bool,
    pub notice: Option<String>,
}

pub fn page(core: &OxyApp, operation: Operation, size: usize) -> Result<Page, String> {
    let (session, directory, offset, revision) = match operation {
        Operation::More(cursor) => (
            cursor.session,
            cursor.directory,
            Some(cursor.offset),
            cursor.revision,
        ),
        Operation::Directory(id, path) => (id, path, None, None),
        Operation::Add(root) | Operation::Open(root) => {
            let folder = core.browse.open_folder(root)?;
            (folder.id, folder.root_path, None, None)
        }
    };
    if offset.is_none() {
        core.browse
            .set_active_directory(session.clone(), directory.clone())?;
    }
    let query = AssetQuery {
        page_size: Some(size),
        ..Default::default()
    };
    let result = core.browse.list_assets(
        session.clone(),
        Some(directory.clone()),
        query,
        offset,
        revision,
    )?;
    Ok(Page {
        items: result.page.items,
        session: session.clone(),
        directory: directory.clone(),
        next: result.page.next_cursor.map(|offset| Cursor {
            session,
            directory,
            offset,
            revision: result.snapshot_revision,
        }),
    })
}

impl crate::Viewer {
    pub fn browse(&mut self, operation: Operation, cx: &mut gpui::Context<Self>) {
        let more = matches!(operation, Operation::More(_));
        if self.library.busy && (!self.library.paging || more) {
            return;
        }
        self.library.paging = more;
        self.library.generation += 1;
        let generation = self.library.generation;
        let app = std::sync::Arc::clone(&self.services.core);
        let (tx, rx) = async_channel::bounded(1);
        self.library.busy = true;
        self.library.notice = None;
        if !more {
            self.library.next = None;
        }

        cx.notify();
        if let Err(error) =
            self.services
                .core
                .runtime
                .spawn_named("gpui-library".into(), move || {
                    let result = if let Operation::Add(path) = &operation {
                        app.library_service.add_root(path).map(|roots| {
                            (
                                Some(roots),
                                page(&app, operation, if more { 512 } else { 128 }),
                            )
                        })
                    } else {
                        Ok((None, page(&app, operation, if more { 512 } else { 128 })))
                    };
                    let _ = tx.try_send(result);
                })
        {
            self.library.busy = false;
            self.library.notice = Some(error.to_string());
            return;
        }
        cx.spawn(async move |this, cx| {
            let result = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Library worker stopped".into()));
            let _ = this.update(cx, |view, cx| {
                if view.library.generation != generation {
                    return;
                }
                view.library.busy = false;
                view.library.paging = false;
                let result = result.and_then(|(roots, result)| {
                    if let Some(roots) = roots {
                        view.library.roots = roots;
                    }
                    result
                });
                match result {
                    Ok(page) => {
                        if !more {
                            view.clear_folder(cx);
                            view.layout.sidebar = true;
                            if view.library.session.as_ref() != Some(&page.session) {
                                view.library.nodes.clear();
                                view.library.revision = None;
                            }
                            view.library.session = Some(page.session);
                            view.library.directory = Some(page.directory.clone());
                            view.tree(Some((page.directory, true)), cx);
                        }
                        view.library.next = page.next;
                        if page.items.is_empty() && !more {
                            view.library.notice = Some("No photos in this folder".into());
                        }
                        for item in page.items {
                            view.session.push(
                                item.path,
                                crate::workspace::Marks {
                                    rating: item.rating.unwrap_or_default(),
                                    pick: item.pick_label,
                                    color: item.color_label,
                                    ..Default::default()
                                },
                            );
                        }
                        if !more && view.session.len() > 0 {
                            view.grid.select(&view.session.visible, 0, false, false);
                            view.load(0, cx);
                        }
                    }
                    Err(e) => view.library.notice = Some(e),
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
    fn apply_tree(&mut self, tree: DirectoryTreeSnapshot) {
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
    use crate::profile::Profile;
    use std::time::Duration;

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
        let first = page(&app, Operation::Open(folder.clone()), 1).unwrap();
        assert_eq!(first.items[0].path, folder.join("a.jpg"));
        let second = page(&app, Operation::More(first.next.unwrap()), 1).unwrap();
        assert_eq!(second.items[0].path, folder.join("b.jpg"));
        assert!(second.next.is_none());
        assert!(app.shutdown(Duration::from_secs(3)));
    }
}
