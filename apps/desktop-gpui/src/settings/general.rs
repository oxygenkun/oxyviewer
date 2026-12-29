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
        let group = |id| settings_group(id, l.density).mt(l.density.panel_spacing().md);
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
                                .gap(space().xs)
                                .flex_1()
                                .h(l.density.setting_row() - space().xs)
                                .map(|b| choice_surface(b, theme, active, theme.tab_active))
                                .when(!active, |b| {
                                    b.text_color(theme.muted_foreground).hover(|s| {
                                        s.bg(theme.secondary_hover).text_color(theme.foreground)
                                    })
                                })
                                .child(label)
                                .when(active, |b| {
                                    b.child(icon(IconName::Check, 14.).text_color(theme.primary))
                                })
                        }),
                ),
            );
        let font = row()
            .min_h(l.density.setting_row())
            .child(div().flex_1().child(l.text("Text size")))
            .when_some(self.settings.font_input.as_ref(), |d, input| {
                d.child(
                    div().w(gpui::rems(9.)).child(
                        gpui_kit::component::input::NumberInput::new(input)
                            .small()
                            .h(px(FORM_CONTROL))
                            .text_size(BODY)
                            .accessibility_label(l.text("Text size"))
                            .suffix("%")
                            .disabled(!ready),
                    ),
                )
            });
        let appearance = row()
            .min_h(l.density.setting_row())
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
            .child(
                group("language-group")
                    .title(heading(l.text("Language")))
                    .child(languages),
            )
            .child(
                group("appearance-group")
                    .title(heading(l.text("Appearance")))
                    .child(font)
                    .child(appearance),
            )
            .child(
                group("guide-group").child(
                    panel_header(l.text("Folder guide")).child(
                        button(
                            "guide-reset",
                            l.text("Restart guide"),
                            Command::Settings(Setting::ResetGuide),
                            true,
                        )
                        .map(form_button)
                        .child(l.text("Restart guide")),
                    ),
                ),
            )
    }
}
