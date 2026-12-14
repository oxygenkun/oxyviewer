//! Browse the committed tag index without opening or recursively scanning a root.
use super::saved::Saved;
use crate::{
    Viewer,
    shell::actions::Command,
    ui::components::{button, heading, icon, row},
    workspace::{Marks, name},
};
use gpui::{Context, Div, div, prelude::*, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::{
    Disableable, Sizable,
    breadcrumb::{Breadcrumb, BreadcrumbItem},
    input::{Input, InputEvent, InputState},
    menu::DropdownMenu,
};
use oxy_core::contracts::{
    TagBrowseItem, TagBrowseQuery, TagBrowseTree, TagFolderLayout, TagMatchMode,
};
use std::{collections::HashSet, path::PathBuf};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Browse {
    Toggle,
    Reload,
    Select(usize),
    Expand(usize),
    Crumb(usize),
    FocusFolder(usize),
    Folder(usize),
    Parent,
    More,
    Layout,
    Locate,
    Reset,
}

#[derive(Default)]
pub struct Catalog {
    regular: Option<Saved>,
    saved: Option<Saved>,
    expanded: HashSet<String>,
    needle: String,
    pub input: Option<gpui::Entity<InputState>>,
    pub dirty: bool,
    pub active: bool,
    outline: Option<super::outline::Outline<(usize, bool)>>,
    tree: Option<TagBrowseTree>,
    query: TagBrowseQuery,
    busy: bool,
    folder_count: usize,
    serial: u64,
    next: Option<usize>,
    notice: Option<String>,
    history: Vec<(Option<PathBuf>, Option<PathBuf>)>,
}

impl Catalog {
    #[cfg(feature = "quality-check")]
    pub(crate) fn sample_tree(&mut self) {
        self.active = true;
        self.expanded.insert("places".into());
        self.tree = Some(TagBrowseTree {
            revision: "fixture".into(),
            count: 2,
            roots: Vec::new(),
            nodes: ["places", "places 2", "places|shanghai"]
                .map(|key| oxy_core::contracts::TagBrowseNode {
                    key: key.into(),
                    name: key.rsplit('|').next().unwrap().into(),
                    path: key.into(),
                    parent_key: key.rsplit_once('|').map(|(p, _)| p.into()),
                    count: 1,
                })
                .into(),
        });
    }
    #[cfg(feature = "quality-check")]
    pub(crate) fn visible_nodes(&self) -> usize {
        self.outline.as_ref().unwrap().rows.len()
    }

    pub(super) fn loading(&self) -> bool {
        self.active && self.busy
    }

    pub(crate) fn folder_count(&self) -> usize {
        self.folder_count
    }

    pub(crate) fn selected_tag_path(&self) -> Option<&str> {
        let key = self.query.tag_key.as_ref()?;
        let nodes = &self.tree.as_ref()?.nodes;
        let index = nodes.binary_search_by(|node| node.key.cmp(key)).ok()?;
        Some(&nodes[index].path)
    }

    pub fn leave(&mut self) {
        self.serial += 1;
        self.active = false;
        self.busy = false;
        self.input = None;
        self.needle.clear();
        self.outline = None;
    }
}

impl Viewer {
    pub(crate) fn browse_count(&self) -> usize {
        if self.catalog.active {
            self.catalog
                .regular
                .as_ref()
                .map_or(0, |saved| saved.visible_count)
        } else {
            self.session.visible.len()
        }
    }

    pub fn catalog_action(&mut self, action: Browse, cx: &mut Context<Self>) {
        use Browse::*;
        if !self.can_load()
            || self.library.busy && !self.library.paging
            || !self.catalog.active && action != Toggle
        {
            return;
        }
        if action == Toggle && self.catalog.active {
            self.catalog.saved = Some(Saved::capture(self));
            self.catalog.leave();
            self.clear_folder(cx);
            if let Some(mut saved) = self.catalog.regular.take() {
                let directory = saved.directory.take();
                saved.install(self);
                if let Some((root, dir)) = directory {
                    self.library.returning = true;
                    self.browse(super::library::Operation::Resume(root, dir), cx);
                } else {
                    self.restore_paths(0, true, cx);
                }
            }
            return;
        }
        if action == Toggle {
            self.catalog.regular = Some(Saved::capture(self));
            self.park_tree();
            self.clear_folder(cx);
            if let Some(saved) = self.catalog.saved.take() {
                saved.install(self);
            }
        }
        if action == Locate {
            self.catalog.saved = Some(Saved::capture(self));
        }
        let state = &mut self.catalog;
        if action == Locate {
            if let Some(dir) = self.session.current().and_then(|p| p.parent()) {
                self.library.restore = self.session.current().map(ToOwned::to_owned);
                let dir = dir.to_owned();
                state.leave();
                if let Some(saved) = state.regular.take() {
                    saved.restore_sort(&mut self.layout);
                }
                let root = self
                    .library
                    .roots
                    .iter()
                    .filter(|p| dir.starts_with(p))
                    .max_by_key(|p| p.components().count())
                    .cloned()
                    .unwrap_or_else(|| dir.clone());
                self.browse(crate::browsing::library::Operation::Resume(root, dir), cx);
            }
            return;
        }
        if state.busy && action != Reload {
            return;
        }
        state.active = true;
        let mut offset = 0;
        match action {
            Toggle | Reload => {
                state.query.layout = if self.layout.tag_tree {
                    TagFolderLayout::Tree
                } else {
                    TagFolderLayout::Flat
                };
                let file = super::search::split(&self.session.query).0;
                state.query.search = (!file.is_empty()).then(|| file.to_owned());
                let f = &self.session.filters;
                state.query.tag_keys = self
                    .management
                    .tags
                    .iter()
                    .filter(|t| f.tags.contains(&t.id))
                    .map(|t| t.path.to_lowercase())
                    .collect();
                state.query.tag_match = if f.any {
                    TagMatchMode::Any
                } else {
                    TagMatchMode::All
                };
                state.dirty = false;
                state.query.minimum_rating = (f.minimum > 0).then_some(f.minimum);
                state.query.color_labels = f.colors.iter().map(ToString::to_string).collect();
                state.query.pick_labels = f.picks.iter().map(|v| v.as_str().to_owned()).collect();
            }
            Reset => {
                state.query.tag_key = None;
                state.query.directory = None;
                state.query.root = None;
                state.history.clear();
            }
            Select(i) => {
                let Some(node) = state.tree.as_ref().and_then(|t| t.nodes.get(i)) else {
                    return;
                };
                if state.query.tag_key.as_ref() == Some(&node.key)
                    && state.query.directory.is_none()
                {
                    return;
                }
                state.query.tag_key = Some(node.key.clone());
                state.history.clear();
                state.query.directory = None;
                state.query.root = None;
            }
            Expand(i) => {
                if let Some(tree) = &mut state.outline {
                    tree.dirty = true;
                }
                if let Some(node) = state.tree.as_ref().and_then(|t| t.nodes.get(i))
                    && !state.expanded.remove(&node.key)
                {
                    state.expanded.insert(node.key.clone());
                }
                return;
            }
            Crumb(i) => {
                let Some((root, dir)) = state.history.get(i).cloned() else {
                    return;
                };
                state.history.truncate(i);
                state.query.root = root;
                state.query.directory = dir;
            }
            FocusFolder(i) => {
                if i < self.grid.folders.len() {
                    self.clear_selection(cx);
                    self.grid.focused_folder = Some(i);
                }
                return;
            }
            Folder(i) => {
                let Some(folder) = self.grid.folders.get(i) else {
                    return;
                };
                state
                    .history
                    .push((state.query.root.clone(), state.query.directory.clone()));
                state.query.directory = Some(folder.path.clone());
                state.query.root = Some(folder.root.clone());
            }
            Parent => {
                let Some((root, dir)) = state.history.pop() else {
                    return;
                };
                state.query.directory = dir;
                state.query.root = root;
            }
            Layout => {
                state.query.layout = if state.query.layout == TagFolderLayout::Flat {
                    TagFolderLayout::Tree
                } else {
                    TagFolderLayout::Flat
                };
                self.layout.tag_tree = state.query.layout == TagFolderLayout::Tree;
                state.query.directory = None;
                state.query.root = None;
                state.history.clear();
            }
            More => {
                let Some(next) = state.next else {
                    return;
                };
                offset = next;
            }
            Locate => return,
        }
        state.query.sort = self.layout.sort;
        state.query.direction = self.layout.direction;
        state.busy = true;
        state.serial += 1;
        let serial = state.serial;
        state.notice = None;
        let mut query = state.query.clone();
        if offset == 0 {
            state.next = None;
            state.folder_count = 0;
            let keep = matches!(action, Reload | Toggle);
            let focus = if action == Reload {
                self.session.current().map(ToOwned::to_owned)
            } else if keep {
                self.library.restore.take()
            } else {
                None
            };
            let pending_paths = if action == Reload {
                self.grid.targets(&self.session).into_iter().collect()
            } else if keep {
                std::mem::take(&mut self.library.pending_paths)
            } else {
                Default::default()
            };
            self.library = crate::browsing::library::Library {
                roots: std::mem::take(&mut self.library.roots),
                generation: self.library.generation + 1,
                restore: focus,
                pending_paths,
                ..Default::default()
            };
            let filters = std::mem::take(&mut self.session.filters);
            let text = std::mem::take(&mut self.session.query);
            let shown = self.grid.shown;
            self.clear_folder(cx);
            self.session.indexed = true;
            self.session.filters = filters;
            self.session.filter(text);
            self.grid.shown = shown || !keep;
        }
        self.run_worker(
            "gpui-tag-browser",
            move |core| {
                let tree = if offset == 0 {
                    let tree = core.browse.tag_tree()?;
                    query.revision = tree.revision.clone();
                    Some(tree)
                } else {
                    None
                };
                let page = core.browse.tag_page(query.clone(), offset)?;
                let media = match (&query.root, &query.directory) {
                    (Some(root), Some(dir)) if offset == 0 => Some(
                        core.browse
                            .prepare_tag_display_directory(root.clone(), dir.clone())?,
                    ),
                    _ => None,
                };
                let permanent = offset == 0
                    && query.root.as_deref().is_some_and(|root| {
                        oxy_core::files::deletion_mode_for_path(root)
                            == oxy_core::contracts::FileDeletionMode::Permanent
                    });
                Ok((tree, query, page, permanent, media))
            },
            move |view, result, cx| {
                if view.catalog.serial != serial || !view.catalog.active {
                    return;
                }
                view.catalog.busy = false;
                let (tree, query, page, permanent, media) = match result {
                    Ok(v) => v,
                    Err(e) => {
                        view.catalog.notice = Some(e);
                        view.catalog.next = None;
                        return;
                    }
                };
                // A stale page must never redirect the current preview and metadata queues.
                if let Some(media) = media {
                    media.activate();
                }
                if let Some(tree) = tree {
                    view.library.permanent = permanent;
                    view.catalog.tree = Some(tree);
                    if let Some(outline) = &mut view.catalog.outline {
                        outline.dirty = true;
                    }
                    view.catalog.query = query;
                }
                view.catalog.folder_count = page.total.saturating_sub(page.photo_count);
                view.library.total = page.photo_count;
                view.catalog.next = page.next_cursor;
                let start = view.session.len();
                for item in page.items {
                    match item {
                        TagBrowseItem::Folder { folder } => view.grid.folders.push(folder),
                        TagBrowseItem::Asset { asset } => view.session.push(
                            asset.path,
                            Marks {
                                rating: asset.rating.unwrap_or_default(),
                                pick: asset.pick_label,
                                color: asset.color_label,
                                ..Default::default()
                            },
                        ),
                    }
                }
                view.restore_paths(start, view.catalog.next.is_none(), cx);
                if view.session.selected.is_none() && view.library.restore.is_none() {
                    view.grid.shown = true;
                }
            },
            cx,
        );
    }

    pub fn prepare_catalog(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        if !self.catalog.active {
            return;
        }
        if self.catalog.input.is_none() {
            let label = self.layout.text("Search tags…");
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(label));
            cx.subscribe(&input, |v, editor, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) && !editor.read(cx).is_composing() {
                    v.catalog.needle = editor.read(cx).value().trim().to_lowercase();
                    if let Some(tree) = &mut v.catalog.outline {
                        tree.dirty = true;
                        tree.scroll(cx).scroll_to_item(0, gpui::ScrollStrategy::Top);
                    }
                    cx.notify();
                }
            })
            .detach();
            self.catalog.input = Some(input);
        }
        self.prepare_tag_tree(window, cx);
        if !self.catalog.dirty
            && !self.catalog.busy
            && self.catalog.next.is_some()
            && self.library.restore.is_some()
            && self.can_load()
        {
            self.catalog_action(Browse::More, cx);
        }
        if self.catalog.dirty && !self.catalog.busy && self.grid.shown && self.can_load() {
            self.catalog_action(Browse::Reload, cx);
        }
    }
    fn prepare_tag_tree(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        use gpui_kit::base::TreeItem;
        let state = &mut self.catalog;
        let tree = state.outline.get_or_insert_with(|| {
            super::outline::Outline::new(window, cx, |view, id, expand, window, cx| {
                let state = &mut view.catalog;
                let Some(tree) = state.outline.as_mut() else {
                    return;
                };
                tree.dirty = true;
                if let Some(&(i, true)) = tree.rows.get(id)
                    && state.needle.is_empty()
                    && state.expanded.contains(id.as_str()) != expand
                {
                    view.run(&Command::Catalog(Browse::Expand(i)), window, cx);
                }
            })
        });
        if !tree.dirty {
            return;
        }
        let nodes = state.tree.as_ref().map_or(&[][..], |t| t.nodes.as_slice());
        let parents: HashSet<_> = nodes
            .iter()
            .filter_map(|n| n.parent_key.as_deref())
            .collect();
        let searching = !state.needle.is_empty();
        tree.replace(
            visible_tags(nodes, &state.needle, &state.expanded)
                .into_iter()
                .map(|i| {
                    let tag = &nodes[i];
                    let parent = parents.contains(tag.key.as_str());
                    let expanded = searching || state.expanded.contains(&tag.key);
                    (
                        tag.key.matches('|').count(),
                        TreeItem::new(tag.key.clone(), tag.path.clone())
                            .folder(parent)
                            .expanded(expanded),
                        (i, parent),
                    )
                }),
            cx,
        );
    }

    fn tag_row(&self, id: &gpui::SharedString, cx: &gpui::App) -> gpui::AnyElement {
        use Browse::*;
        let state = &self.catalog;
        let Some(&(i, parent)) = state.outline.as_ref().and_then(|o| o.rows.get(id)) else {
            return div().into_any_element();
        };
        let Some(tag) = state
            .tree
            .as_ref()
            .and_then(|t| t.nodes.get(i))
            .filter(|t| t.key == id.as_str())
        else {
            return div().into_any_element();
        };
        let on = state.query.tag_key.as_ref() == Some(&tag.key);
        let expanded = state.expanded.contains(&tag.key) || !state.needle.is_empty();
        row()
            .pl(px(12. * tag.key.matches('|').count().min(6) as f32))
            .child(
                button(
                    ("expand-tag", i),
                    tag.path.clone(),
                    Command::Catalog(Expand(i)),
                    parent && state.needle.is_empty() && !state.busy,
                )
                .when(parent, |b| {
                    b.child(icon(
                        if expanded {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        },
                        13.,
                    ))
                }),
            )
            .child(
                button(
                    ("tag-node", i),
                    tag.path.clone(),
                    Command::Catalog(Select(i)),
                    !state.busy,
                )
                .flex_1()
                .min_w_0()
                .justify_start()
                .h(px(28.))
                .toggled(on)
                .when(on, |b| b.text_color(cx.theme().primary))
                .child(div().flex_1().min_w_0().truncate().child(tag.name.clone()))
                .child(tag.count.to_string()),
            )
            .into_any_element()
    }

    pub(crate) fn tag_pathbar(&self, cx: &gpui::App) -> Div {
        use Browse::*;
        let state = &self.catalog;
        let title = |dir: &Option<PathBuf>| {
            dir.as_deref().map_or_else(
                || {
                    state.selected_tag_path().map_or_else(
                        || self.layout.text("All tags").to_owned(),
                        |path| path.replace('|', " › "),
                    )
                },
                name,
            )
        };
        let ancestors: Vec<_> = state.history.iter().map(|(_, dir)| title(dir)).collect();
        let layout = self
            .layout
            .text(if state.query.layout == TagFolderLayout::Tree {
                "Tree"
            } else {
                "Flat"
            });
        row()
            .flex_none()
            .h(px(34.))
            .px_2()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                button(
                    "up-tag",
                    self.layout.text("Parent folder"),
                    Command::Catalog(Parent),
                    !state.busy && !state.history.is_empty(),
                )
                .child(icon(IconName::ArrowUp, 13.)),
            )
            .child({
                let mut crumbs = Breadcrumb::new()
                    .id("catalog-path")
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden();
                for (i, label) in ancestors
                    .iter()
                    .enumerate()
                    .skip(ancestors.len().saturating_sub(3))
                {
                    crumbs = crumbs.child(
                        BreadcrumbItem::new(label.clone())
                            .min_w_0()
                            .truncate()
                            .disabled(state.busy)
                            .on_click(move |_, window, cx| {
                                window.dispatch_action(Box::new(Command::Catalog(Crumb(i))), cx);
                            }),
                    );
                }
                crumbs.child(
                    BreadcrumbItem::new(title(&state.query.directory))
                        .min_w_0()
                        .truncate(),
                )
            })
            .when(!state.history.is_empty(), |r| {
                // The 1.0 breadcrumb items are pointer-only. Keep the entire trail
                // keyboard reachable and usable when the path bar clips long names.
                let focus = self.focus.clone();
                r.child(
                    gpui_kit::component::button::Button::new("ancestor-menu")
                        .accessibility_label(self.layout.text("Folders"))
                        .icon(IconName::Ellipsis)
                        .xsmall()
                        .disabled(state.busy)
                        .dropdown_menu(move |menu, _, _| {
                            ancestors.iter().enumerate().fold(
                                menu.action_context(focus.clone()),
                                |menu, (i, label)| {
                                    menu.menu(label.clone(), Box::new(Command::Catalog(Crumb(i))))
                                },
                            )
                        }),
                )
            })
            .child(
                button("tag-layout", layout, Command::Catalog(Layout), !state.busy)
                    .px_2()
                    .child(layout),
            )
    }

    pub fn tag_sidebar(&self, cx: &mut Context<Self>) -> Div {
        use Browse::*;
        let state = &self.catalog;
        let item = |id: &'static str, label: &'static str, action| {
            button(id, label, Command::Catalog(action), !state.busy)
                .px_1()
                .child(label)
        };
        let tree = state
            .outline
            .as_ref()
            .expect("catalog prepared before layout");
        let mut panel = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                row()
                    .h(px(30.))
                    .child(heading(self.layout.text("Tags")))
                    .child(div().flex_1())
                    .child(item("reload-tags", "↻", Reload)),
            )
            .child(
                row().child(
                    item("tag-reset", self.layout.text("All tags"), Reset)
                        .toggled(state.query.tag_key.is_none()),
                ),
            )
            .when_some(state.input.as_ref(), |d, input| {
                d.child(
                    Input::new(input)
                        .small()
                        .aria_label(self.layout.text("Search tags…")),
                )
            })
            .child(tree.element(cx, |view, id, _, cx| view.tag_row(id, cx)));
        if state.busy {
            panel = panel.child(self.layout.text("Reading index…"));
        }
        if let Some(e) = &state.notice {
            panel = panel.child(e.clone());
        }
        if state.next.is_some() {
            panel = panel.child(item("tag-next", self.layout.text("Load more"), More));
        }
        if self.session.current().is_some() {
            panel = panel.child(item(
                "tag-locate",
                self.layout.text("Show in folder"),
                Locate,
            ));
        }
        panel
    }
}

fn visible_tags(
    nodes: &[oxy_core::contracts::TagBrowseNode],
    needle: &str,
    expanded: &HashSet<String>,
) -> Vec<usize> {
    let mut matches = HashSet::new();
    if !needle.is_empty() {
        for node in nodes
            .iter()
            .filter(|n| n.path.to_lowercase().contains(needle))
        {
            let mut key = node.key.as_str();
            loop {
                matches.insert(key);
                let Some((parent, _)) = key.rsplit_once('|') else {
                    break;
                };
                key = parent;
            }
        }
    }
    // Core orders the whole key lexically. For example "ab" can sit between
    // "a" and "a|child". Tree needs preorder, with original action indices.
    let mut children = std::collections::HashMap::<_, Vec<usize>>::new();
    for (index, node) in nodes.iter().enumerate().rev() {
        children
            .entry(node.parent_key.as_deref())
            .or_default()
            .push(index);
    }
    let mut stack = children.remove(&None).unwrap_or_default();
    let mut visible = Vec::new();
    while let Some(i) = stack.pop() {
        let key = &nodes[i].key;
        if !needle.is_empty() && !matches.contains(key.as_str()) {
            continue;
        }
        visible.push(i);
        if (!needle.is_empty() || expanded.contains(key))
            && let Some(indices) = children.get(&Some(key.as_str()))
        {
            stack.extend(indices);
        }
    }
    visible
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collapsed_tree_search_preserves_ancestors() {
        let nodes =
            ["a", "ab", "a|b", "a|b|c", "z"].map(|key| oxy_core::contracts::TagBrowseNode {
                key: key.into(),
                name: key.into(),
                path: key.into(),
                parent_key: key.rsplit_once('|').map(|(p, _)| p.into()),
                count: 1,
            });
        assert_eq!(visible_tags(&nodes, "", &HashSet::new()), [0, 1, 4]);
        assert_eq!(
            visible_tags(&nodes, "", &HashSet::from(["a".to_string()])),
            [0, 2, 1, 4]
        );
        assert_eq!(visible_tags(&nodes, "c", &HashSet::new()), [0, 2, 3]);
    }
}
