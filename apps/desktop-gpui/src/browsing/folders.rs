//! Insert the current tree in place of its root. Only visible rows build controls.
use super::{directory::Order, library::Library};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::button::ButtonVariants;
use icu_collator::{
    Collator, CollatorPreferences,
    options::{CollatorOptions, Strength},
    preferences::CollationNumericOrdering,
};
use icu_locale_core::locale;
use std::path::PathBuf;

fn root_order(roots: &[PathBuf], order: Order, chinese: bool) -> Vec<usize> {
    let mut indices: Vec<_> = (0..roots.len()).collect();
    if order == Order::Import || roots.len() < 2 {
        return indices;
    }
    let locale = if chinese {
        locale!("zh")
    } else {
        locale!("en")
    };
    let mut preferences = CollatorPreferences::from(locale.clone());
    preferences.numeric_ordering = Some(CollationNumericOrdering::True);
    let mut options = CollatorOptions::default();
    options.strength = Some(Strength::Primary);
    let by_name =
        Collator::try_new(preferences, options).expect("bundled English and Chinese collations");
    let by_path =
        Collator::try_new(locale.into(), Default::default()).expect("bundled directory collations");
    let names: Vec<_> = roots.iter().map(|p| name(p)).collect();
    indices.sort_by(|&a, &b| {
        let cmp = by_name.compare(&names[a], &names[b]).then_with(|| {
            by_path.compare(&roots[a].to_string_lossy(), &roots[b].to_string_lossy())
        });
        if order == Order::Descending {
            cmp.reverse()
        } else {
            cmp
        }
    });
    indices
}

#[derive(Default)]
pub(super) struct OrderingCache {
    roots: Vec<PathBuf>,
    order: Order,
    chinese: bool,
    indices: Vec<usize>,
}
impl Viewer {
    fn folder_order(&self) -> std::cell::Ref<'_, [usize]> {
        let roots = &self.library.roots;
        let order = self.layout.folder_order;
        let chinese = self.layout.chinese;
        let cache = &self.roots.order;
        {
            let mut current = cache.borrow_mut();
            if current.roots != *roots || current.order != order || current.chinese != chinese {
                *current = OrderingCache {
                    roots: roots.clone(),
                    order,
                    chinese,
                    indices: root_order(roots, order, chinese),
                };
            }
        }
        std::cell::Ref::map(cache.borrow(), |c| c.indices.as_slice())
    }
}

use crate::{
    Viewer,
    inspector::management::Manage,
    shell::{actions::Command, drag},
    ui::{components::*, theme::*},
    workspace::name,
};
use gpui::{Context, Div, div, prelude::*, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::{button::Button, menu::ContextMenuExt};

// Kit owns the tooltip and its lifetime. Only enable it for a clipped name.
// Measure the actual text column so indentation, icons and root controls count.
pub(super) fn folder_button(
    id: impl Into<gpui::ElementId>,
    path: &std::path::Path,
    command: Command,
    enabled: bool,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> (Button, Div) {
    let id = id.into();
    let clipped = window.use_keyed_state(id.clone(), cx, |_, _| false);
    let full: gpui::SharedString = path.to_string_lossy().into_owned().into();
    let label: gpui::SharedString = name(path).into();
    let control = command_button(id, full.clone(), command, enabled)
        .when(*clipped.read(cx), |b| b.tooltip(full));
    let text = div()
        .flex_1()
        .min_w_0()
        .text_size(CAPTION)
        .child(div().w_full().truncate().child(label.clone()))
        .on_children_prepainted(move |bounds, window, cx| {
            let Some(column) = bounds.first() else {
                return;
            };
            let style = window.text_style();
            let line = window.text_system().shape_line(
                label.clone(),
                CAPTION.to_pixels(window.rem_size()),
                &[style.to_run(label.len())],
                None,
            );
            let next = column.size.width > px(0.) && line.width > column.size.width + px(1.);
            if *clipped.read(cx) != next {
                let clipped = clipped.clone();
                cx.defer(move |cx| {
                    clipped.update(cx, |value, cx| {
                        *value = next;
                        cx.notify();
                    });
                });
            }
        });
    (control, text)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FolderRow {
    root: Option<usize>,
    node: Option<usize>,
    background: Option<usize>,
}

#[derive(PartialEq)]
pub(crate) struct Snapshot {
    session: Option<String>,
    revision: Option<u64>,
    len: usize,
    roots: Vec<RootRevision>,
}
type RootRevision = (usize, PathBuf, Option<(String, Option<u64>)>);

impl FolderRow {
    fn command(self, expand: bool) -> Command {
        match (self.node, self.background) {
            (Some(node), Some(root)) => Command::Parked(root, node, expand),
            (Some(node), None) => Command::Tree(node, expand),
            (None, _) => Command::OpenRoot(self.root.expect("registered folder")),
        }
    }
}

struct Rows {
    active: Option<usize>,
    spans: Vec<(usize, FolderRow)>,
    len: usize,
}
impl Rows {
    fn new(library: &Library, order: &[usize], trees: &super::roots::Roots) -> Self {
        let current = library.nodes.first().map(|n| &n.1);
        let mut rows = Self {
            active: None,
            spans: Vec::new(),
            len: 0,
        };
        if current.is_some_and(|p| !library.roots.contains(p)) {
            rows.active = Some(0);
            rows.spans.push((
                0,
                FolderRow {
                    root: None,
                    node: Some(0),
                    background: None,
                },
            ));
            rows.len += library.nodes.len();
        }
        for &i in order {
            let path = &library.roots[i];
            let active = current == Some(path);
            let n = if active {
                rows.active = Some(rows.len);
                library.nodes.len()
            } else {
                trees.parked.get(path).map_or(0, |t| t.nodes.len())
            };
            rows.spans.push((
                rows.len,
                FolderRow {
                    root: Some(i),
                    node: (n > 0).then_some(0),
                    background: (!active && n > 0).then_some(i),
                },
            ));
            rows.len += n.max(1);
        }
        rows
    }
    fn at(&self, index: usize) -> FolderRow {
        let (start, mut row) = self.spans[self.spans.partition_point(|(s, _)| *s <= index) - 1];
        if index > start {
            row.root = None;
            row.node = Some(index - start);
        }
        row
    }
}

impl Viewer {
    pub fn reveal_directory(&mut self, cx: &mut Context<Self>) {
        let Some(target) = &self.library.directory else {
            self.library.revealing = false;
            return;
        };
        for (i, (_, path, expanded, children)) in self.library.nodes.iter().enumerate() {
            if path == target {
                let order = self.folder_order();
                let row = Rows::new(&self.library, &order, &self.roots)
                    .active
                    .unwrap_or_default()
                    + i;
                drop(order);
                // The first snapshot can arrive before the TreeState exists.
                self.library.reveal_row = Some(row);
                self.library.revealing = false;
                return;
            }
            if target.starts_with(path) && *children && !expanded {
                self.tree(Some((path.clone(), true)), cx);
                return;
            }
        }
    }

    fn root_controls(&self, i: usize) -> Div {
        let enabled = !self.library.busy && !self.management.saving;
        row()
            .gap_0()
            .when(i > 0 && self.layout.folder_drag, |d| {
                d.child(
                    button(
                        ("up-root", i),
                        self.layout.text("Move up"),
                        Command::Edit(Manage::Up(i)),
                        enabled,
                    )
                    .child(icon(IconName::ArrowUp, 13.)),
                )
            })
            .child(
                button(
                    ("remove-root", i),
                    self.layout.text("Remove folder from library"),
                    Command::Edit(Manage::Remove(i)),
                    enabled,
                )
                .child(icon(IconName::Minus, 13.)),
            )
    }

    pub(crate) fn prepare_folders(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        use gpui_kit::base::TreeItem;
        if self.catalog.active || (self.library.nodes.is_empty() && self.library.roots.is_empty()) {
            return;
        }
        let mut tree =
            self.library.outline.take().unwrap_or_else(|| {
                super::outline::Outline::new(window, cx, Self::toggle_folder_entry)
            });
        let order = self.folder_order();
        let l = &self.library;
        let revisions = order
            .iter()
            .map(|&i| {
                let path = &l.roots[i];
                let parked = self.roots.parked.get(path);
                (i, path.clone(), parked.map(|t| (t.id.clone(), t.revision)))
            })
            .collect::<Vec<_>>();
        let stamp = Snapshot {
            session: l.session.clone(),
            revision: l.revision,
            len: l.nodes.len(),
            roots: revisions,
        };
        if tree.dirty || self.library.outline_stamp.as_ref() != Some(&stamp) {
            let rows = Rows::new(l, &order, &self.roots);
            tree.replace(
                (0..rows.len).map(|i| {
                    let row = rows.at(i);
                    let (depth, path, expanded, children) =
                        self.folder_data(row).expect("row from current snapshot");
                    // Root identity disambiguates a path also registered as a nested root.
                    let root = row
                        .root
                        .or(row.background)
                        .map(|i| &l.roots[i])
                        .or(l.nodes.first().map(|n| &n.1));
                    let id = format!("{root:?}/{path:?}");
                    (
                        depth,
                        TreeItem::new(id, name(path))
                            .expanded(expanded)
                            .folder(children),
                        (i, row),
                    )
                }),
                cx,
            );
        }
        drop(order);
        self.library.outline_stamp = Some(stamp);
        if let Some(row) = self.library.reveal_row.take() {
            tree.scroll(cx)
                .scroll_to_item(row, gpui::ScrollStrategy::Center);
        }
        self.library.outline = Some(tree);
    }

    fn toggle_folder_entry(
        &mut self,
        id: &gpui::SharedString,
        expand: bool,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tree) = self.library.outline.as_mut() else {
            return;
        };
        tree.dirty = true;
        let Some(&(_, row)) = tree.rows.get(id) else {
            return;
        };
        if self
            .folder_data(row)
            .is_some_and(|(_, _, expanded, _)| expanded != expand)
            && self.can_load()
            && (!self.library.busy || self.library.paging)
        {
            self.run(&row.command(true), window, cx);
        }
    }

    pub fn folders(&self, cx: &Context<Self>) -> Div {
        let Some(tree) = &self.library.outline else {
            return div();
        };
        tree.element(cx, |v, id, window, cx| {
            let Some(&(i, row)) = v
                .library
                .outline
                .as_ref()
                .and_then(|tree| tree.rows.get(id))
            else {
                return div().into_any_element();
            };
            v.folder_row(i, row, window, cx)
        })
    }
    fn folder_data(&self, row: FolderRow) -> Option<(usize, &PathBuf, bool, bool)> {
        if let Some(i) = row.root {
            self.library.roots.get(i)?;
        }
        if let Some(node) = row.node {
            let nodes = if let Some(i) = row.background {
                &self.roots.parked.get(self.library.roots.get(i)?)?.nodes
            } else {
                &self.library.nodes
            };
            let (depth, path, expanded, children) = nodes.get(node)?;
            Some((*depth, path, *expanded, *children))
        } else {
            Some((0, self.library.roots.get(row.root?)?, false, true))
        }
    }

    fn folder_row(
        &self,
        i: usize,
        row_id: FolderRow,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some((depth, path, expanded, children)) = self.folder_data(row_id) else {
            return div().into_any_element();
        };
        let open = row_id.command(false);
        let selected = self.library.directory.as_ref() == Some(path);
        let enabled = self.can_load() && (!self.library.busy || self.library.paging);
        let toggle = row_id.command(true);
        let (control, label) = folder_button(("folder", i), path, open, enabled, window, cx);
        let entry = crate::ui::components::tree_row(selected, cx.theme())
            .id(("folder-row", i))
            .w_full()
            .h(px(FIELD))
            .rounded(cx.theme().radius)
            .gap_0()
            .pl(px((depth as f32 * 16.).min(72.)))
            .child(
                button(
                    ("expand", i),
                    self.layout.text("Expand folder"),
                    toggle,
                    children && enabled,
                )
                .min_w(px(19.))
                .w(px(19.))
                .when(children, |b| {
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
                control
                    .with_variant(gpui_kit::component::button::ButtonVariant::Text)
                    .aria_selected(selected)
                    .min_w_0()
                    .flex_1()
                    .justify_start()
                    .child(icon(FOLDER, 14.).text_color(if selected {
                        cx.theme().foreground
                    } else {
                        cx.theme().muted_foreground
                    }))
                    .child(label)
                    .when(selected, |b| {
                        b.child(div().size(px(5.)).rounded_full().bg(cx.theme().primary))
                    }),
            );
        let root = row_id
            .root
            .or(row_id.background)
            .map(|i| &self.library.roots[i])
            .or(self.library.root.as_ref())
            .unwrap_or(path);
        let mut entry = entry;
        if let Some(i) = row_id.root {
            if self.roots.unavailable.contains_key(path) {
                entry = entry.child(
                    button(
                        ("retry-root", i),
                        self.layout.text("Retry"),
                        Command::RetryRoot(i),
                        enabled,
                    )
                    .child(icon(IconName::RefreshCw, 13.).text_color(cx.theme().danger)),
                );
                if self.roots.retried.contains(path) {
                    entry = entry.child(
                        button(
                            ("relink-root", i),
                            self.layout.text("Relink…"),
                            Command::RelinkRoot(i),
                            enabled,
                        )
                        .child(icon(IconName::Folder, 13.)),
                    );
                }
            }
            entry = entry.child(self.root_controls(i));
            if self.layout.folder_drag {
                let target = path.clone();
                entry = entry
                    .on_drag(drag::Root(path.clone()), |drag, _, _, cx| {
                        cx.new(|_| drag::Badge(name(&drag.0)))
                    })
                    .on_drag_move(
                        cx.listener(|view, e: &gpui::DragMoveEvent<drag::Root>, _, _| {
                            if e.bounds.contains(&e.event.position) {
                                view.roots.after = e.event.position.y > e.bounds.center().y;
                            }
                        }),
                    )
                    .on_drop(cx.listener(move |view, drag: &drag::Root, _, cx| {
                        view.reorder_root(&drag.0, &target, cx);
                    }))
                    .drag_over::<drag::Root>(|s, _, _, cx| s.bg(cx.theme().list_active));
            }
        }
        entry
            .context_menu(self.directory_menu(root.clone(), path.clone(), cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_order_uses_numeric_names_without_changing_import_order() {
        let roots = ["foo/Trip10", "foo/trip2", "bar/trip2"].map(PathBuf::from);
        assert_eq!(root_order(&roots, Order::Ascending, false), [2, 1, 0]);
        assert_eq!(root_order(&roots, Order::Descending, false), [0, 1, 2]);
        assert_eq!(root_order(&roots, Order::Import, false), [0, 1, 2]);
    }
    #[test]
    fn chinese_names_use_pinyin_and_numeric_order() {
        let roots = ["中2", "阿10", "阿2", "北"].map(PathBuf::from);
        assert_eq!(root_order(&roots, Order::Ascending, true), [2, 1, 3, 0]);
    }
    #[test]
    fn tree_replaces_registered_root_and_preserves_command_indices() {
        let mut library = Library {
            roots: vec!["A".into(), "B".into(), "C".into()],
            nodes: vec![(0, "B".into(), true, true), (1, "B/D".into(), false, false)],
            ..Default::default()
        };
        let rows = Rows::new(&library, &[0, 1, 2], &Default::default());
        assert_eq!(rows.len, 4);
        assert_eq!(rows.at(0).root, Some(0));
        assert_eq!(
            rows.at(1),
            FolderRow {
                root: Some(1),
                background: None,
                node: Some(0)
            }
        );
        assert_eq!(
            rows.at(2),
            FolderRow {
                root: None,
                background: None,
                node: Some(1)
            }
        );
        assert_eq!(rows.at(3).root, Some(2));
        library.nodes[0].1 = "Temporary".into();
        let rows = Rows::new(&library, &[0, 1, 2], &Default::default());
        assert_eq!(rows.len, 5);
        assert_eq!(
            rows.at(0),
            FolderRow {
                root: None,
                background: None,
                node: Some(0)
            }
        );
        assert_eq!(rows.at(2).root, Some(0));
        library.nodes.clear();
        assert_eq!(
            Rows::new(&library, &[0, 1, 2], &Default::default())
                .at(2)
                .root,
            Some(2)
        );
    }
}
