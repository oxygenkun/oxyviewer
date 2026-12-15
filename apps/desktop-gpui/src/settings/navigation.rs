//! The tab list and the active page scroll independently.
use super::Setting;
use crate::{
    Viewer,
    shell::actions::Command,
    ui::{components::*, theme::*},
};
use gpui::{Axis, Div, div, prelude::*, px};
use gpui_kit::{
    assets::IconName,
    base::{Tab, Tabs},
    component::{
        ActiveTheme, Theme,
        group_box::GroupBoxVariant,
        scroll::ScrollableElement,
        setting::{
            SelectIndex, SettingGroup, SettingItem, SettingPage, Settings as KitSettings,
            SettingsState,
        },
        tooltip::Tooltip,
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    General,
    Display,
    Media,
    Library,
    Apps,
    Shortcuts,
    About,
}
impl Section {
    pub(crate) const ALL: [Self; 7] = [
        Self::General,
        Self::Display,
        Self::Media,
        Self::Library,
        Self::Apps,
        Self::Shortcuts,
        Self::About,
    ];
    fn label(self) -> (&'static str, IconName) {
        match self {
            Self::General => ("General", IconName::SlidersHorizontal),
            Self::Display => ("Display", IconName::Monitor),
            Self::Media => ("Media", IconName::Database),
            Self::Library => ("Library", FOLDER),
            Self::Apps => ("Apps", IconName::ExternalLink),
            Self::Shortcuts => ("Shortcuts", KEYS),
            Self::About => ("About", IconName::Info),
        }
    }
}
impl Viewer {
    pub(super) fn prepare_navigation(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        if self.settings.navigation_state.is_none() {
            let state = cx.new(|cx| SettingsState::new(window, cx));
            cx.observe_in(&state, window, |view, state, window, cx| {
                if !view.settings.open || view.settings.navigation_state.as_ref() != Some(&state) {
                    return;
                }
                let ix = state.read(cx).selected_index().page_ix;
                if let Some(&page) = Section::ALL.get(ix)
                    && page != view.settings.page
                {
                    view.setting(Setting::Page(page), window, cx);
                    cx.notify();
                }
            })
            .detach();
            // Kit creates the sidebar focus handle during its first layout.
            cx.defer_in(window, |view, window, cx| {
                use gpui::Focusable;
                if view.settings.open
                    && f32::from(window.viewport_size().width) > 700.
                    && view.modal_focus.is_focused(window)
                    && let Some(state) = &view.settings.navigation_state
                {
                    window.focus(&state.focus_handle(cx), cx);
                }
            });
            self.settings.navigation_state = Some(state);
            self.settings.navigation_page = None;
        }
        let state = self.settings.navigation_state.as_ref().unwrap();
        let page_ix = self.settings.page as usize;
        // A Kit click can schedule a frame before the observer runs. Only
        // project a new application selection, never overwrite a pending click.
        if self.settings.navigation_page == Some(self.settings.page) {
            return;
        }
        self.settings.navigation_page = Some(self.settings.page);
        if state.read(cx).selected_index().page_ix != page_ix {
            state.update(cx, |s, cx| {
                s.set_selected_index(
                    SelectIndex {
                        page_ix,
                        group_ix: None,
                    },
                    cx,
                );
            });
        }
    }

    fn wide_settings(&self, viewer: gpui::WeakEntity<Viewer>) -> KitSettings {
        let state = self
            .settings
            .navigation_state
            .as_ref()
            .expect("settings prepared before layout");
        KitSettings::new("preferences")
            .state(state)
            .searchable(false)
            .sidebar_width(px(186.))
            .sidebar_size_range(px(156.)..px(252.))
            .with_group_variant(GroupBoxVariant::Normal)
            .pages(Section::ALL.into_iter().map(|page| {
                let viewer = viewer.clone();
                let (title, glyph) = page.label();
                let mut title = self.layout.text(title).to_owned();
                if page == Section::About && self.settings.available() {
                    title.push_str(" •");
                }
                SettingPage::new(title)
                    .icon(icon(glyph, 15.))
                    .resettable(false)
                    .group(
                        SettingGroup::new().item(
                            SettingItem::render(move |_, _, cx| {
                                viewer.upgrade().map_or_else(div, |v| {
                                    let view = v.read(cx);
                                    if view.settings.page == page {
                                        view.settings_content(cx.theme())
                                    } else {
                                        div()
                                    }
                                })
                            })
                            .id(("page-content", page as usize)),
                        ),
                    )
            }))
    }

    pub fn settings_panel(
        &self,
        compact: bool,
        theme: &Theme,
        viewer: gpui::WeakEntity<Viewer>,
    ) -> Div {
        #[cfg(any(debug_assertions, feature = "quality-check"))]
        if self.dashboard.open {
            return self.queue_panel();
        }
        let l = &self.layout;
        let body = if compact {
            self.compact_settings(theme).into_any_element()
        } else {
            self.wide_settings(viewer).into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                row()
                    .flex_none()
                    .h(px(if compact { 60. } else { 72. }))
                    .px_4()
                    .bg(theme.title_bar)
                    .border_b_1()
                    .border_color(theme.border)
                    .rounded_t(theme.radius_tokens().xl - px(1.))
                    .child(
                        div()
                            .flex_1()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_size(TITLE)
                                    .child(l.text("Settings")),
                            )
                            .when(!compact, |d| {
                                d.child(
                                    div()
                                        .text_size(CAPTION)
                                        .text_color(theme.muted_foreground)
                                        .child(l.text("Manage how OxyViewer works")),
                                )
                            }),
                    )
                    .child(
                        button(
                            "refresh-settings",
                            l.text("Refresh"),
                            Command::Settings(Setting::Reload),
                            !self.settings.busy,
                        )
                        .child(icon(IconName::RefreshCw, 14.)),
                    )
                    .child(
                        button(
                            "close-settings",
                            l.text("Close"),
                            Command::Settings(Setting::Toggle),
                            true,
                        )
                        .child(icon(CLEAR, 16.)),
                    ),
            )
            .child(div().flex().flex_1().min_h_0().child(body))
    }
    fn compact_settings(&self, theme: &Theme) -> Div {
        let current = self.settings.page;
        let l = &self.layout;
        // Keep all seven targets in reach when translated tab labels outgrow the sheet.
        let icons_only = !l.chinese || l.font_percent > 100;
        let tabs = Tabs::new("settings-tabs")
            .aria_label(l.text("Settings"))
            .axis(Axis::Horizontal)
            .flex()
            .gap(px(4.))
            .p(px(8.))
            .min_w_full()
            .children(Section::ALL.into_iter().map(|page| {
                let (title, glyph) = page.label();
                let active = page == current;
                let color = if active {
                    theme.foreground
                } else {
                    theme.muted_foreground
                };
                let label = l.text(title);
                Tab::new(("settings-tab", page as usize))
                    .selected(active)
                    .accessibility_label(label)
                    .set_position(page as usize + 1, Section::ALL.len())
                    .on_click(move |_, window, cx| {
                        window
                            .dispatch_action(Box::new(Command::Settings(Setting::Page(page))), cx);
                    })
                    .when(icons_only, |b| {
                        b.tooltip(move |window, cx| Tooltip::new(label).build(window, cx))
                    })
                    .flex_none()
                    .gap(px(4.))
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.transparent)
                    .cursor_pointer()
                    .focus_visible(|s| control_focus(s, theme))
                    .when(!active, |b| b.hover(|s| s.bg(theme.list_hover)))
                    .active(|s| s.bg(theme.button_active))
                    .h(px(SETTING_ROW))
                    .px(px(8.))
                    .when(!icons_only, Styled::justify_start)
                    .when(active, |b| {
                        b.bg(theme.sidebar_accent)
                            .border_color(theme.border)
                            .shadow_sm()
                    })
                    .child(icon(glyph, 15.).text_color(if active { theme.primary } else { color }))
                    .when(!icons_only, |b| {
                        b.child(div().text_size(BODY).text_color(color).child(l.text(title)))
                    })
                    .when(icons_only, |b| b.flex_1().px_0())
                    .when(page == Section::About && self.settings.available(), |b| {
                        b.child("•")
                    })
            }));
        let navigation = div()
            .flex_none()
            .bg(theme.sidebar)
            .border_color(theme.border)
            .child(tabs);
        let navigation = navigation.h(px(60.)).border_b_1().overflow_x_scrollbar();
        let content = div()
            .overflow_y_scrollbar()
            .id(("settings-content", current as usize))
            .flex_1()
            .min_h_0()
            .min_w_0()
            .rounded_br(theme.radius_tokens().xl - px(1.))
            .rounded_bl(theme.radius_tokens().xl - px(1.))
            .bg(theme.popover)
            .p_4()
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_size(PAGE_TITLE)
                    .mb_4()
                    .child(l.text(current.label().0)),
            )
            .child(self.settings_content(theme));
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(navigation)
            .child(content)
    }
}
