//! Folder commands share the same menu, focus path and Core tree as the sidebar.
use super::library::Operation;
use crate::{Viewer, shell::actions::Command, ui::components::*};
use gpui::Focusable;
use gpui::{Context, Div, Window, div, prelude::*, px};
use gpui_kit::component::{
    ActiveTheme, Disableable, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    menu::DropdownMenu,
};
use std::{collections::HashMap, path::PathBuf};

#[derive(Clone, Copy, Default, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Order {
    #[default]
    Import,
    Ascending,
    Descending,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Folder {
    Order(Order),
    Drag,
    Collapse,
    Reveal,
    Search,
    Match(usize),
}

#[derive(Default)]
pub struct Search {
    pub input: Option<gpui::Entity<InputState>>,
    revision: usize,
    pub query: String,
    pending: bool,
    indexing: bool,
    first_hit: usize,
    matches: Vec<(PathBuf, PathBuf)>,
    sessions: HashMap<PathBuf, String>,
    scroll: gpui::UniformListScrollHandle,
}

impl Search {
    pub fn close(&mut self) {
        self.revision += 1;
        self.input = None;
        self.matches.clear();
        self.query.clear();
        self.pending = false;
        self.indexing = false;
    }
}

impl Viewer {
    pub fn folder_menu(&self, compact: bool) -> impl IntoElement + use<> {
        let layout = self.layout;
        let focus = self.focus.clone();
        let label = layout.text("Folder actions");
        let session = self.library.session.is_some();
        Button::new("folder-options")
            .ghost()
            .xsmall()
            .compact()
            .w(px(20.))
            .h(px(22.))
            .icon(MORE)
            .accessibility_label(label)
            .tooltip(label)
            .disabled(!self.can_load())
            .dropdown_menu_with_anchor(gpui::Anchor::TopLeft, move |menu, window, _| {
                let cmd = |op| Box::new(Command::Folder(op));
                let mut menu = option_menu(menu, window).action_context(focus.clone());
                if compact {
                    menu = menu
                        .menu(layout.text("Search folders…"), cmd(Folder::Search))
                        .menu_with_disabled(
                            layout.text("Reveal current folder"),
                            cmd(Folder::Reveal),
                            !session,
                        )
                        .menu_with_disabled(
                            layout.text("Collapse all folders"),
                            cmd(Folder::Collapse),
                            !session,
                        )
                        .separator();
                }
                for (order, key) in [
                    (Order::Import, "Import order"),
                    (Order::Ascending, "Name (ascending)"),
                    (Order::Descending, "Name (descending)"),
                ] {
                    menu = menu.menu_with_check(
                        layout.text(key),
                        layout.folder_order == order,
                        cmd(Folder::Order(order)),
                    );
                }
                menu.separator()
                    .menu_with_check(
                        layout.text("Drag to reorder folders"),
                        layout.folder_drag,
                        cmd(Folder::Drag),
                    )
                    .separator()
                    .menu(layout.text("Open photos"), Box::new(Command::Open))
            })
    }

    pub fn folder_command(&mut self, command: Folder, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            Folder::Order(order) => {
                self.layout.folder_order = order;
                if order != Order::Import {
                    self.layout.folder_drag = false;
                }
            }
            Folder::Drag => {
                self.layout.folder_drag = !self.layout.folder_drag;
                if self.layout.folder_drag {
                    self.layout.folder_order = Order::Import;
                }
            }
            Folder::Collapse => {
                self.library.revealing = false;
                for tree in self.roots.parked.values_mut() {
                    let id = tree.id.clone();
                    let app = self.services.core.clone();
                    let _ = self.services.core.runtime.spawn_named(
                        "gpui-collapse-inactive".into(),
                        move || {
                            let _ = app.browse.collapse_directory_tree(id);
                        },
                    );
                }
                if let Some(id) = self.library.session.clone() {
                    self.run_worker(
                        "gpui-collapse",
                        move |app| app.browse.collapse_directory_tree(id),
                        |v, result, _| match result {
                            Ok(tree) => v.library.apply_tree(tree),
                            Err(e) => v.library.notice = Some(e),
                        },
                        cx,
                    );
                }
            }
            Folder::Reveal => {
                self.folder_search.close();
                self.library.revealing = true;
                self.reveal_directory(cx);
            }
            Folder::Search => {
                if self.folder_search.input.is_some() {
                    self.folder_search.close();
                } else {
                    let label = self.layout.text("Search folders…");
                    let state = cx.new(|cx| InputState::new(window, cx).placeholder(label));
                    cx.subscribe_in(&state, window, |v, editor, event: &InputEvent, w, cx| {
                        if v.folder_search.input.as_ref() != Some(editor) {
                            return;
                        }
                        match event {
                            InputEvent::Change => {
                                v.search_folders(editor.read(cx).value().to_string(), cx);
                            }
                            InputEvent::PressEnter { .. }
                                if !editor.read(cx).is_composing()
                                    && !v.folder_search.matches.is_empty() =>
                            {
                                v.run(
                                    &Command::Folder(Folder::Match(v.folder_search.first_hit)),
                                    w,
                                    cx,
                                );
                            }
                            _ => {}
                        }
                    })
                    .detach();
                    state.update(cx, |s, cx| s.focus(window, cx));
                    self.folder_search.input = Some(state);
                }
            }
            Folder::Match(i) => {
                if let Some((root, dir)) = self.folder_search.matches.get(i).cloned() {
                    self.folder_search.close();
                    self.browse(Operation::Resume(root, dir), cx);
                }
            }
        }
    }

    pub(crate) fn search_folders(&mut self, text: String, cx: &mut Context<Self>) {
        let search = &mut self.folder_search;
        search.revision += 1;
        let revision = search.revision;
        search.query = text.trim().to_owned();
        search.matches.clear();
        search.indexing = false;
        search.pending = !search.query.is_empty();
        cx.notify();
        if !search.pending {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(200))
                .await;
            let _ = this.update(cx, |v, cx| {
                if v.folder_search.revision != revision {
                    return;
                }
                let mut sessions = v.folder_search.sessions.clone();
                let query = v.folder_search.query.clone();
                let roots = v.library.roots.clone();
                v.run_worker(
                    "gpui-folder-search",
                    move |core| {
                        let mut matches = Vec::new();
                        let mut first_hit = None;
                        let mut seen = std::collections::HashSet::new();
                        let mut indexing = false;
                        let mut error = None;
                        for root in roots {
                            if core.runtime.is_stopping() {
                                break;
                            }
                            let result = (|| {
                                let id = match sessions.get(&root) {
                                    Some(id) => id.clone(),
                                    None => {
                                        let id = core.browse.open_folder(root.clone())?.id;
                                        sessions.insert(root.clone(), id.clone());
                                        id
                                    }
                                };
                                core.browse.search_directories(id, query.clone())
                            })();
                            match result {
                                Ok(Some(items)) => {
                                    for item in items {
                                        first_hit.get_or_insert(item.ancestors.len());
                                        for node in
                                            item.ancestors.into_iter().chain([item.directory])
                                        {
                                            if seen.insert((root.clone(), node.path.clone())) {
                                                matches.push((root.clone(), node.path));
                                            }
                                        }
                                    }
                                }
                                Ok(None) => indexing = true,
                                Err(e) => error = Some(e),
                            }
                        }
                        Ok((matches, first_hit, sessions, indexing, error))
                    },
                    move |v, result, _| {
                        let s = &mut v.folder_search;
                        if s.revision != revision {
                            return;
                        }
                        s.pending = false;
                        match result {
                            Ok((matches, first_hit, sessions, indexing, error)) => {
                                s.first_hit = first_hit.unwrap_or_default();
                                s.matches = matches;
                                s.sessions = sessions;
                                s.indexing = indexing;
                                v.library.notice = error;
                                s.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                            }
                            Err(e) => v.library.notice = Some(e),
                        }
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    pub fn folder_input_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.folder_search
            .input
            .as_ref()
            .is_some_and(|i| i.focus_handle(cx).is_focused(window))
    }
    pub fn folder_input(&self) -> Option<Div> {
        let input = self.folder_search.input.as_ref()?;
        Some(
            div().flex_none().mt(px(2.)).mx(px(4.)).mb(px(7.)).child(
                search_input(Input::new(input).small(), 29.)
                    .pl(px(8.))
                    .pr(px(6.))
                    .gap(px(6.))
                    .aria_label(self.layout.text("Search folders…"))
                    .prefix(icon(FIND, 13.))
                    .suffix(
                        button(
                            "close-folder-search",
                            self.layout.text("Close"),
                            Command::Folder(Folder::Search),
                            true,
                        )
                        .min_w_0()
                        .size(px(17.))
                        .child(icon(CLEAR, 13.)),
                    ),
            ),
        )
    }

    pub fn folder_matches(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.folder_search;
        let label = if s.pending {
            "Searching…"
        } else if s.indexing {
            "Indexing…"
        } else {
            "No matching folders"
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .when(s.matches.is_empty() || s.indexing, |d| {
                d.child(self.layout.text(label))
            })
            .child(
                scrollable_list(
                    "matching-folders",
                    &s.scroll,
                    s.matches.len(),
                    cx.processor(|view, range: std::ops::Range<usize>, window, cx| {
                        range
                            .map(|i| {
                                let (root, path) = &view.folder_search.matches[i];
                                let full = path.to_string_lossy().into_owned();
                                let enabled = !view.library.busy || view.library.paging;
                                let (control, label) = super::folders::folder_button(
                                    gpui::SharedString::from(format!(
                                        "result:{}:{full}",
                                        root.display()
                                    )),
                                    path,
                                    Command::Folder(Folder::Match(i)),
                                    enabled,
                                    window,
                                    cx,
                                );
                                let depth = path
                                    .strip_prefix(root)
                                    .map_or(0, |p| p.components().count());
                                let selected = view.library.directory.as_ref() == Some(path);
                                tree_row(depth, selected, enabled, cx.theme())
                                    .child(tree_disclosure(None, false, cx.theme()))
                                    .child(tree_button(
                                        control,
                                        selected,
                                        gpui_kit::assets::IconName::Folder,
                                        label,
                                        cx.theme(),
                                    ))
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .min_h_0(),
            )
    }
}
