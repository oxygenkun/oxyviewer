//! Folder commands share the same menu, focus path and Core tree as the sidebar.
use super::library::Operation;
use crate::{
    Viewer,
    shell::actions::Command,
    ui::{
        components::*,
        theme::{ROW_GAP, space},
    },
};
use gpui::Focusable;
use gpui::{Context, Div, Window, div, prelude::*, px};
use gpui_kit::component::{
    ActiveTheme, Disableable, Sizable,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    menu::{ContextMenuExt, DropdownMenu},
};

mod search;
pub use search::Search;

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
    Match(usize, usize),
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
                                    && let Some(first) = v.folder_search.matches.first_hit =>
                            {
                                v.run(
                                    &Command::Folder(Folder::Match(
                                        v.folder_search.revision,
                                        first,
                                    )),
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
            Folder::Match(revision, i) => {
                if revision == self.folder_search.revision
                    && let Some((root, dir)) = self.folder_search.matches.get(i)
                {
                    self.browse(Operation::Resume(root.to_owned(), dir.to_owned()), cx);
                    window.focus(&self.focus, cx);
                }
            }
        }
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
            div()
                .flex_none()
                .mt(space().xxs)
                .mx(space().xs)
                .mb(px(7.))
                .child(
                    search_input(Input::new(input).small(), 29.)
                        .pl(space().sm)
                        .pr(ROW_GAP)
                        .gap(ROW_GAP)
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
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .when_some(s.label(), |d, label| d.child(self.layout.text(label)))
            .child(
                scrollable_list(
                    "matching-folders",
                    &s.scroll,
                    s.matches.len,
                    cx.processor(|view, range: std::ops::Range<usize>, window, cx| {
                        range
                            .filter_map(|i| {
                                let (root, path) = view.folder_search.matches.get(i)?;
                                let id = gpui::SharedString::from(format!(
                                    "result:{}:{}",
                                    root.display(),
                                    path.display()
                                ));
                                let enabled = view.can_load() && view.library.can_navigate();
                                let (control, label) = super::folders::folder_button(
                                    id.clone(),
                                    path,
                                    Command::Folder(Folder::Match(view.folder_search.revision, i)),
                                    enabled,
                                    window,
                                    cx,
                                );
                                let depth = path
                                    .strip_prefix(root)
                                    .map_or(0, |p| p.components().count());
                                let selected = view
                                    .library
                                    .selected_directory()
                                    .is_some_and(|selected| selected == path);
                                Some(
                                    tree_row(
                                        view.layout.density,
                                        depth,
                                        selected,
                                        enabled,
                                        cx.theme(),
                                    )
                                    .id(id)
                                    .child(tree_disclosure(None, false, cx.theme()))
                                    .child(tree_button(
                                        control,
                                        selected,
                                        gpui_kit::assets::IconName::Folder,
                                        label,
                                        cx.theme(),
                                    ))
                                    .context_menu(
                                        view.directory_menu(root.to_owned(), path.to_owned(), cx),
                                    ),
                                )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .min_h_0(),
            )
    }
}
