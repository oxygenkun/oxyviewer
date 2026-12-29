use crate::{
    Viewer,
    browsing::catalog::Browse,
    browsing::directory::Folder,
    operations::Action,
    settings::Setting,
    shell::actions::{Command, MOD},
    ui::components::*,
    ui::theme::*,
    workspace::name,
};
use gpui::{Context, Div, div, prelude::*, px};

use gpui_kit::{
    assets::IconName,
    component::{ActiveTheme, scroll::ScrollableElement},
};
impl Viewer {
    pub(super) fn sidebar(
        &self,
        width: f32,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let l = &self.layout;
        let spacing = l.density.panel_spacing();
        let tags = self.catalog.active;
        let failed_root = self.library.failed_root.as_ref().and_then(|root| {
            self.roots
                .failure(root)
                .map(|error| format!("{} · {error}", name(root)))
        });
        let count = self.browse_count();
        let add = self.can_load() && !self.library.busy;
        let highlight = matches!(l.guide, crate::shell::guidance::Guide::Folder)
            || (l.guide == crate::shell::guidance::Guide::New
                && self.session.len() == 0
                && self.library.roots.is_empty());
        use gpui_kit::component::sidebar::{SidebarItem, SidebarMenu, SidebarMenuItem};
        let compact = window.viewport_size().width <= px(700.);
        let nav = SidebarMenu::new()
            .gap(space().xxs)
            .children(
                [
                    (
                        "browse",
                        "Browse",
                        IconName::Images,
                        Some(count),
                        !tags,
                        Command::Grid,
                    ),
                    (
                        "browse-tags",
                        "Tags",
                        IconName::Tags,
                        self.catalog.photo_count(),
                        tags,
                        Command::Catalog(Browse::Reload),
                    ),
                ]
                .into_iter()
                .map(|(id, label, glyph, n, active, repeat)| {
                    let cmd = if active {
                        repeat
                    } else {
                        Command::Catalog(Browse::Toggle)
                    };
                    SidebarMenuItem::new(l.text(label))
                        .id(id)
                        // Kit applies its rem height after custom styles.
                        .min_h(l.density.sidebar_row())
                        .max_h(l.density.sidebar_row())
                        .py_0()
                        .px(space().sm)
                        .gap_x(px(9.))
                        .text_size(HEADING)
                        .line_height(gpui::relative(1.4))
                        .icon(icon(glyph, 15.))
                        .active(active)
                        .suffix(move |_, cx| {
                            n.map_or_else(div, |count| nav_count(count, cx.theme()))
                        })
                        .on_click(move |_, window, cx| window.dispatch_action(Box::new(cmd), cx))
                }),
            )
            .render("workspace-navigation", window, cx)
            .into_any_element();
        let mut panel = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .overflow_hidden()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().sidebar_border)
            .pt(spacing.sm)
            .pb(spacing.md)
            .px(if compact { spacing.sm } else { spacing.md })
            .child(div().mx(px(3.)).mb(spacing.md).flex_none().child(nav));
        if tags {
            panel = panel.child(self.tag_sidebar(cx));
        } else {
            panel = panel
                .child(
                    row()
                        .h(px(if compact { 28. } else { 24. }))
                        .flex_none()
                        .px(px(if compact { 0. } else { 7. }))
                        .gap(px(1.))
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_size(CAPTION)
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(cx.theme().muted_foreground)
                                .child(l.text("Folders")),
                        )
                        .when(width >= 210., |r| {
                            r.children(
                                [
                                    ("folder-search", "Search folders…", Folder::Search, FIND),
                                    (
                                        "folder-reveal",
                                        "Reveal current folder",
                                        Folder::Reveal,
                                        IconName::LocateFixed,
                                    ),
                                    (
                                        "folder-collapse",
                                        "Collapse all folders",
                                        Folder::Collapse,
                                        IconName::ListChevronsDownUp,
                                    ),
                                ]
                                .map(|(id, key, action, glyph)| {
                                    let available = if action == Folder::Search {
                                        !self.library.roots.is_empty()
                                            || self.folder_search.input.is_some()
                                    } else {
                                        self.library.session.is_some()
                                    };
                                    button(
                                        id,
                                        l.text(key),
                                        Command::Folder(action),
                                        add && available,
                                    )
                                    .min_w_0()
                                    .w(px(20.))
                                    .h(px(22.))
                                    .toggled(
                                        action == Folder::Search
                                            && self.folder_search.input.is_some(),
                                    )
                                    .child(icon(glyph, 13.).text_color(cx.theme().muted_foreground))
                                }),
                            )
                        })
                        .child(
                            button(
                                "refresh",
                                l.text("Refresh"),
                                Command::File(Action::Refresh),
                                add && (self.library.session.is_some()
                                    || !self.library.roots.is_empty()),
                            )
                            .min_w_0()
                            .w(px(20.))
                            .h(px(22.))
                            .child(
                                icon(IconName::RefreshCw, 13.)
                                    .text_color(cx.theme().muted_foreground),
                            ),
                        )
                        .child(
                            button(
                                "library-add",
                                l.text("Add library folder"),
                                Command::AddFolder,
                                add,
                            )
                            .min_w_0()
                            .w(px(20.))
                            .h(px(22.))
                            .when(highlight, |d| d.bg(cx.theme().primary))
                            .child(icon(PLUS, 14.).text_color(if highlight {
                                cx.theme().background
                            } else {
                                cx.theme().muted_foreground
                            })),
                        )
                        .child(self.folder_menu(width < 210.)),
                )
                .when(
                    self.library.roots.is_empty()
                        && self.library.directory.is_none()
                        && self.session.len() == 0,
                    |d| {
                        d.child(
                            button(
                                "add-folder-prompt",
                                l.text("Add library folder"),
                                Command::AddFolder,
                                add,
                            )
                            .h(px(40.))
                            .my(px(7.))
                            .mx(space().xs)
                            .px(px(if compact { 4. } else { 9. }))
                            .justify_start()
                            .border_color(cx.theme().border)
                            .child(
                                row()
                                    .w_full()
                                    .gap(space().sm)
                                    .text_color(cx.theme().muted_foreground)
                                    .child(icon(ADD_FOLDER, 15.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .truncate()
                                            .text_size(CAPTION)
                                            .child(l.text("Add a photo folder here")),
                                    ),
                            ),
                        )
                    },
                )
                .when_some(self.folder_input(), ParentElement::child)
                .when(!self.folder_search.query.is_empty(), |panel| {
                    panel.child(self.folder_matches(cx))
                })
                .when(
                    self.folder_search.query.is_empty()
                        && (!self.library.nodes.is_empty() || !self.library.roots.is_empty()),
                    |panel| panel.child(self.folders(cx).mb(px(21.))),
                )
                .when(self.library.busy && !self.library.paging, |d| {
                    d.child(
                        div()
                            .px_2()
                            .text_color(cx.theme().muted_foreground)
                            .child(self.layout.text("Reading folder…")),
                    )
                })
                .when_some(
                    self.folder_search
                        .error()
                        .map(|e| l.text(e))
                        .or(self.library.notice.as_deref())
                        .or(failed_root.as_deref()),
                    |d, message| {
                        d.child(
                            div()
                                .overflow_y_scrollbar()
                                .id("folder-notice")
                                .h_auto()
                                .max_h(px(48.))
                                .px_2()
                                .text_color(cx.theme().muted_foreground)
                                .child(message.to_owned()),
                        )
                    },
                );
            if count > 0 && self.library.directory.is_none() {
                panel = panel.child(
                    scrollable_list(
                        "session",
                        &self.scroll,
                        count,
                        cx.processor(|view, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|row| {
                                    let index = view.session.visible[row];
                                    let path = view.session.path(index);
                                    let selected = view.session.selected == Some(index);
                                    let control = button(
                                        ("file", index),
                                        path.to_string_lossy().into_owned(),
                                        Command::Select(index),
                                        view.can_load(),
                                    );
                                    tree_row(
                                        view.layout.density,
                                        0,
                                        selected,
                                        view.can_load(),
                                        cx.theme(),
                                    )
                                    .pl(space().sm)
                                    .child(tree_button(
                                        control,
                                        selected,
                                        PHOTO,
                                        div().truncate().child(name(path)),
                                        cx.theme(),
                                    ))
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .flex_1()
                    .min_h_0()
                    .w_full(),
                );
            }
            if self.library.nodes.is_empty()
                && self.library.roots.is_empty()
                && (count == 0 || self.library.directory.is_some())
            {
                panel = panel.child(div().flex_1());
            }
            let page_label = self.layout.text(if self.library.failed.is_some() {
                "Retry"
            } else {
                "Load more photos"
            });
            panel = panel.when(
                self.library.next.is_some() || self.library.failed.is_some(),
                |d| {
                    d.child(
                        button(
                            "load-more",
                            page_label,
                            Command::More,
                            self.can_load() && !self.library.busy,
                        )
                        .w_full()
                        .text_color(cx.theme().primary)
                        .child(page_label),
                    )
                },
            );
        }
        panel
            .when(self.shortcuts, |p| {
                p.child(
                    div()
                        .overflow_y_scrollbar()
                        .id("guide")
                        .h_auto()
                        .max_h(px(174.))
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .children(
                            [
                                (self.layout.text("Open photos"), format!("{MOD}O")),
                                (self.layout.text("Add folder"), format!("{MOD}⇧O")),
                                (self.layout.text("Find"), format!("{MOD}F")),
                                (self.layout.text("Grid / Loupe"), "G / E".into()),
                                (
                                    self.layout.text("Pick / Reject / Clear"),
                                    "P / X / U".into(),
                                ),
                                (self.layout.text("Sidebar"), format!("{MOD}B")),
                                (self.layout.text("Inspector"), format!("{MOD}I")),
                                (self.layout.text("Full screen"), "F11".into()),
                            ]
                            .into_iter()
                            .chain(
                                self.bindings
                                    .guide(self.grid.shown)
                                    .map(|(action, keys)| (l.text(action), keys)),
                            )
                            .map(|(label, key)| {
                                row()
                                    .px_2()
                                    .h(px(26.))
                                    .justify_between()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(div().min_w_0().truncate().child(label))
                                    .child(keycap(key))
                            }),
                        ),
                )
            })
            .when(!tags && self.session.len() > 0 && self.show_filters, |p| {
                p.child(self.filter_controls(cx.theme()))
            })
            .child(
                row()
                    .h(px(34.))
                    .flex_none()
                    .px(px(5.))
                    .gap_0()
                    .child(
                        button(
                            "settings",
                            l.text("Settings"),
                            Command::Settings(Setting::Toggle),
                            true,
                        )
                        .child(icon(SETTINGS, 15.).text_color(cx.theme().muted_foreground))
                        .when(self.settings.available(), |b| {
                            b.child(div().text_color(cx.theme().primary).child("•"))
                        }),
                    )
                    .child(
                        button(
                            "keys",
                            l.text("Keyboard shortcuts"),
                            Command::Shortcuts,
                            true,
                        )
                        .aria_expanded(self.shortcuts)
                        .child(icon(KEYS, 15.).text_color(cx.theme().muted_foreground)),
                    )
                    .when(!tags && self.session.len() > 0, |p| {
                        p.child(
                            button("filters", l.text("Filters"), Command::Filters, true)
                                .aria_expanded(self.show_filters)
                                .child(icon(IconName::SlidersHorizontal, 15.).text_color(
                                    if self.session.filtered() {
                                        cx.theme().primary
                                    } else {
                                        cx.theme().muted_foreground
                                    },
                                )),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        button(
                            "fullscreen",
                            l.text("Toggle full screen"),
                            Command::FullScreen,
                            true,
                        )
                        .child(icon(EXPAND, 15.).text_color(cx.theme().muted_foreground)),
                    ),
            )
    }
}
