use super::{Setting, panel::settings_group};
use crate::{
    Viewer,
    shell::actions::Command,
    ui::{components::*, theme::*},
};
use gpui::{Div, div, prelude::*, px};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Radio, RadioGroup};
use gpui_kit::component::{Disableable, Sizable, Theme};

impl Viewer {
    pub(super) fn general_settings(&self, ready: bool, theme: &Theme) -> Div {
        let l = &self.layout;
        let group = |id, title| settings_group(id).mt_3().title(heading(title));
        let languages = RadioGroup::new("language")
            .axis(gpui::Axis::Horizontal)
            .aria_label(l.text("Language"))
            .child(
                segments(theme).children(
                    [(true, "中文"), (false, "English")]
                        .into_iter()
                        .enumerate()
                        .map(|(index, (chinese, label))| {
                            let active = l.chinese == chinese;
                            Radio::new(label)
                                .accessibility_label(label)
                                .set_position(index + 1, 2)
                                .checked(active)
                                .on_change(move |_, _, window, cx| {
                                    window.dispatch_action(
                                        Box::new(Command::Settings(Setting::Language(chinese))),
                                        cx,
                                    );
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap_1()
                                .flex_1()
                                .h(px(FIELD))
                                .rounded(theme.radius)
                                .border_1()
                                .border_color(theme.transparent)
                                .focus_visible(|s| s.border_color(theme.ring))
                                .when(!active, |b| b.hover(|s| s.bg(theme.secondary_hover)))
                                .when(active, |b| b.bg(theme.tab_active))
                                .child(label)
                                .when(active, |b| {
                                    b.child(icon(IconName::Check, 14.).text_color(theme.primary))
                                })
                        }),
                ),
            );
        let font = row()
            .min_h(px(SETTING_ROW))
            .child(div().flex_1().child(l.text("Text size")))
            .when_some(self.settings.font_input.as_ref(), |d, input| {
                d.child(
                    div().w(gpui::rems(9.)).child(
                        gpui_kit::component::input::NumberInput::new(input)
                            .small()
                            .accessibility_label(l.text("Text size"))
                            .suffix("%")
                            .disabled(!ready),
                    ),
                )
            });
        let appearance = row()
            .min_h(px(SETTING_ROW))
            .border_t_1()
            .border_color(theme.border)
            .child(div().flex_1().child(l.text("Theme")))
            .child(
                div()
                    .size(px(14.))
                    .rounded(theme.radius_tokens().sm)
                    .bg(theme.background),
            )
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(l.text("Dark")),
            );
        div()
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(l.text("Language, text size and appearance")),
            )
            .child(group("language-group", l.text("Language")).child(languages))
            .child(
                group("appearance-group", l.text("Appearance"))
                    .child(font)
                    .child(appearance),
            )
            .child(
                settings_group("guide-group").mt_3().child(
                    row()
                        .justify_between()
                        .child(heading(l.text("Folder guide")))
                        .child(
                            button(
                                "guide-reset",
                                l.text("Restart guide"),
                                Command::Settings(Setting::ResetGuide),
                                true,
                            )
                            .px_2()
                            .border_1()
                            .border_color(theme.border)
                            .child(l.text("Restart guide")),
                        ),
                ),
            )
    }
}
