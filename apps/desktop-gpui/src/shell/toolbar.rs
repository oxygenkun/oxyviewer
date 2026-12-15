use crate::{
    Viewer,
    shell::actions::{Command, MOD},
    ui::components::*,
    ui::theme::*,
    workspace::{Columns, Panel},
};
use gpui::{Anchor, Context, div, prelude::*, px};

use crate::settings::{SORTS, Setting};
use gpui_kit::assets::IconName;
use gpui_kit::base::Popup;
use gpui_kit::component::{
    ActiveTheme, Disableable, Sizable, Theme,
    button::{Button, ButtonGroup, ButtonVariants},
    menu::DropdownMenu,
    scroll::ScrollableElement,
    toolbar::Toolbar,
};
use oxy_core::contracts::{AssetSort, SortDirection};

impl Columns {
    pub fn width(self) -> f32 {
        self.left + self.center + self.right
    }
    fn toolbar_inset(self) -> f32 {
        if self.width() <= 700. { 8. } else { 11. }
    }
    fn toolbar_side(self) -> f32 {
        if self.width() <= 900. { 60. } else { 97. }
    }
    pub fn search_width(self) -> f32 {
        let gap = if self.width() <= 700. { 6. } else { 9. };
        (self.center - 2. * (self.toolbar_inset() + gap + self.toolbar_side())).clamp(0., 370.)
    }
    // The inspector can leave a narrow work area even in a large window.
    // Reserve the fixed marking controls plus room for translated sort labels.
    fn compact_sort(self, font_percent: u16) -> bool {
        self.center < 320. + 164. * f32::from(font_percent) / 100.
    }
    pub fn view_anchor(self, loupe: bool) -> f32 {
        self.left + self.center - self.toolbar_inset() - self.toolbar_side()
            + if loupe { 44. } else { 16. }
    }
}
impl Viewer {
    pub(crate) fn toolbar(
        &self,
        cols: Columns,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let suggestions = (self.finding && !self.settings.open && !self.operations.open)
            .then(|| self.search_popup(cols, cx));
        let theme = cx.theme();
        let wide = cols.width() > 900.;
        let l = &self.layout;
        let query = &self.session.query;
        let tags = self.session.filters.tags.len();
        let search = row()
            .w(px(cols.search_width()))
            .gap(px(7.))
            .pl(px(10.))
            .pr(px(7.))
            .h(px(FIELD))
            .flex_none()
            .rounded(theme.radius)
            .bg(theme.background)
            .border_1()
            .border_color(theme.border)
            .when(
                self.finding && !self.settings.open && !self.operations.open,
                |d| control_focus(d, theme),
            )
            .when(!self.finding, |d| d.hover(|s| s.border_color(theme.input)))
            .child(icon(FIND, 15.).text_color(theme.muted_foreground))
            .when_some(self.session.filters.tags.first(), |d, &id| {
                let path = self.search_tag_path(id);
                let pending = self.management.search.pending_token;
                let limit = if !wide {
                    65.
                } else if cols.center <= 600. {
                    70.
                } else {
                    130.
                };
                let width =
                    (cols.search_width() - if tags > 1 { 145. } else { 115. }).clamp(24., limit);
                d.child(
                    button(
                        ("search-token", id as usize),
                        path.clone(),
                        Command::SearchTag(id),
                        true,
                    )
                    .min_w_0()
                    .max_w(px(width))
                    .h(px(24.))
                    .px(px(2.))
                    .bg(theme.sidebar)
                    .border_1()
                    .border_color(if pending == Some(id) {
                        theme.primary
                    } else {
                        theme.border
                    })
                    .accessibility_label(format!("{} {path}", l.text("Remove search tag")))
                    .child(
                        row()
                            .gap(px(4.))
                            .max_w(px(width - 6.))
                            .text_size(CAPTION)
                            .child(div().min_w_0().truncate().child(path))
                            .child(icon(CLEAR, 12.)),
                    ),
                )
                .when(tags > 1, |d| {
                    d.child(
                        button(
                            "more-search-tags",
                            l.text("Selected tags"),
                            Command::Find,
                            true,
                        )
                        .aria_expanded(self.finding)
                        .h(px(24.))
                        .when(pending.is_some_and(|other| other != id), |b| {
                            b.border_1().border_color(theme.primary)
                        })
                        .child(format!("+{}", tags - 1)),
                    )
                })
            })
            .when(self.finding, |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(search_input(self.field().appearance(false), FIELD).px_0()),
                )
            })
            .when(!self.finding, |d| {
                d.child(
                    button("find", l.text("Filename or #tag"), Command::Find, true)
                        .flex_1()
                        .min_w_0()
                        .h(px(FIELD))
                        .justify_start()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(CAPTION)
                                .flex_1()
                                .text_color(if query.is_empty() {
                                    theme.muted_foreground
                                } else {
                                    theme.foreground
                                })
                                .child(if query.is_empty() {
                                    l.text("Filename or #tag").to_owned()
                                } else {
                                    query.clone()
                                }),
                        )
                        .when(
                            wide && cols.center > 600. && query.is_empty() && tags == 0,
                            |b| b.child(keycap(format!("{MOD} K"))),
                        ),
                )
            })
            .when(!query.is_empty() || tags > 0, |d| {
                d.child(
                    button("clear", l.text("Clear search"), Command::ClearFind, true)
                        .child(icon(CLEAR, 14.)),
                )
            });
        let views = ButtonGroup::new("photo-views")
            .compact()
            .p(px(2.))
            .rounded(theme.radius)
            .bg(theme.tab_bar_segmented)
            .children(
                [
                    ("grid", "Grid (G)", Command::Grid, GRID),
                    ("loupe", "Loupe (E)", Command::Loupe, FIND),
                ]
                .into_iter()
                .map(|(id, title, cmd, glyph)| {
                    let active = (cmd == Command::Grid) == self.grid.shown;
                    choice(
                        button(
                            id,
                            l.text(title),
                            cmd,
                            cmd == Command::Grid || !self.session.visible.is_empty(),
                        ),
                        active,
                    )
                    .w(px(28.))
                    .h(px(24.))
                    .child(icon(glyph, 15.).text_color(if active {
                        theme.tab_active_foreground
                    } else {
                        theme.tab_foreground
                    }))
                }),
            );
        Toolbar::new("toolbar")
            .xsmall()
            .gap_0()
            .flex_none()
            .h(px(TOOLBAR))
            .bg(theme.title_bar)
            .border_b_1()
            .border_color(theme.title_bar_border)
            .px(px(cols.toolbar_inset()))
            .justify_between()
            .content(
                row().w(px(cols.toolbar_side())).child(
                    button(
                        "sidebar",
                        l.text("Toggle sidebar"),
                        Command::Toggle(Panel::Sidebar),
                        true,
                    )
                    .size(px(29.))
                    .aria_expanded(cols.left > 0.)
                    .child(
                        icon(
                            if cols.left > 0. {
                                IconName::PanelLeftClose
                            } else {
                                IconName::PanelLeftOpen
                            },
                            16.,
                        )
                        .text_color(theme.muted_foreground),
                    ),
                ),
            )
            .content(
                Popup::new("search-popup", search)
                    .anchor(Anchor::TopCenter)
                    .offset(px((TOOLBAR - FIELD) * 0.5 + 2.))
                    .flex_none()
                    .when_some(suggestions, Popup::content),
            )
            .content(
                row()
                    .w(px(cols.toolbar_side()))
                    .gap(px(8.))
                    .justify_end()
                    .child(views)
                    .when(wide, |d| {
                        d.child(
                            button(
                                "info",
                                l.text("Toggle inspector"),
                                Command::Toggle(Panel::Inspector),
                                true,
                            )
                            .size(px(29.))
                            .aria_expanded(cols.right > 0.)
                            .child(
                                icon(
                                    if cols.right > 0. {
                                        IconName::PanelRightClose
                                    } else {
                                        IconName::PanelRightOpen
                                    },
                                    16.,
                                )
                                .text_color(theme.muted_foreground),
                            ),
                        )
                    }),
            )
    }

    fn sort_menu(&self, compact: bool, arrow: IconName) -> impl IntoElement + use<> {
        let layout = self.layout;
        let label = layout.text("Sort folder");
        let focus = self.focus.clone();
        Button::new("sort")
            .ghost()
            .xsmall()
            .compact()
            .dropdown_caret(!compact)
            .disabled(self.library.busy)
            .accessibility_label(label)
            .tooltip(label)
            .when(compact, |b| b.icon(arrow).size(px(CONTROL)))
            .when(!compact, |b| {
                b.label(layout.text(&format!("{:?}", layout.sort)).to_owned())
            })
            .dropdown_menu_with_anchor(gpui::Anchor::TopRight, move |menu, window, _| {
                let mut menu = option_menu(menu, window).action_context(focus.clone());
                for (i, sort) in SORTS.iter().enumerate() {
                    let selected =
                        std::mem::discriminant(sort) == std::mem::discriminant(&layout.sort);
                    menu = menu.menu_with_check(
                        layout.text(&format!("{sort:?}")).to_owned(),
                        selected,
                        Box::new(Command::Settings(Setting::Sort(i))),
                    );
                }
                if compact {
                    menu = menu.separator().menu(
                        layout.text("Reverse order"),
                        Box::new(Command::Settings(Setting::Direction)),
                    );
                }
                menu
            })
    }
    pub(super) fn filterbar(&self, cols: Columns, theme: &Theme) -> impl IntoElement + use<> {
        let compact = cols.compact_sort(self.layout.font_percent);
        let ascending = matches!(self.layout.direction, SortDirection::Ascending);
        let arrow = match (self.layout.sort, ascending) {
            (AssetSort::Name, true) => IconName::ArrowDownAZ,
            (AssetSort::Name, false) => IconName::ArrowDownZA,
            (_, true) => IconName::ArrowUp,
            (_, false) => IconName::ArrowDown,
        };
        row()
            .overflow_x_scrollbar()
            .id("filterbar")
            .flex_none()
            .h(px(FILTERBAR))
            .px(px(if compact { 8. } else { 13. }))
            .gap_0()
            .bg(theme.background)
            .border_b_1()
            .border_color(theme.border)
            .child(div().flex_1().min_w_0())
            .child(self.markings(true, theme))
            .child(
                row()
                    .gap_1()
                    .flex_none()
                    .ml(px(if compact { 8. } else { 12. }))
                    .pl(px(if compact { 8. } else { 12. }))
                    .border_l_1()
                    .border_color(theme.border)
                    .when(!compact, |r| {
                        r.child(
                            icon(IconName::SlidersHorizontal, 14.)
                                .text_color(theme.muted_foreground),
                        )
                    })
                    .child(self.sort_menu(compact, arrow))
                    .when(!compact, |r| {
                        r.child(
                            button(
                                "direction",
                                self.layout.text("Reverse order"),
                                Command::Settings(Setting::Direction),
                                !self.library.busy,
                            )
                            .child(icon(arrow, 15.).text_color(theme.muted_foreground)),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use crate::workspace::Layout;
    #[test]
    fn sort_collapses_for_panel_pressure_and_large_text() {
        let layout = Layout::default();
        assert!(layout.columns(560.).compact_sort(100));
        assert!(layout.columns(940.).compact_sort(100));
        assert!(!layout.columns(1000.).compact_sort(100));
        assert!(layout.columns(1000.).compact_sort(125));
        assert!(!layout.columns(1200.).compact_sort(125));
    }

    #[test]
    fn centered_search_and_view_buttons_fit_at_breakpoints() {
        for (width, search) in [
            (1200., 370.),
            (1040., 300.),
            (900., 370.),
            (680., 294.),
            (560., 216.),
        ] {
            let cols = Layout::default().columns(width);
            assert_eq!(cols.search_width(), search);
            assert!(cols.view_anchor(false) - 14. >= cols.left + (cols.center + search) / 2.);
            assert_eq!(cols.view_anchor(true) - cols.view_anchor(false), 28.);
        }
    }
}
