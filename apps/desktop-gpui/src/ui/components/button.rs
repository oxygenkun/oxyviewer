use super::{FOLDER, icon};
use crate::{
    shell::actions::{Command, MOD},
    ui::theme::*,
    workspace::Panel,
};
use gpui::{ElementId, prelude::*, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Disableable, Selectable, Sizable, Theme,
    button::{Button, ButtonVariant, ButtonVariants},
};

pub fn panel_toggle(panel: Panel, label: &'static str, expanded: bool, theme: &Theme) -> Button {
    let (id, open, close) = match panel {
        Panel::Sidebar => ("sidebar", IconName::PanelLeftOpen, IconName::PanelLeftClose),
        Panel::Inspector => ("info", IconName::PanelRightOpen, IconName::PanelRightClose),
    };
    button(id, label, Command::Toggle(panel), true)
        .size(px(29.))
        .aria_expanded(expanded)
        .child(icon(if expanded { close } else { open }, 16.).text_color(theme.muted_foreground))
}

pub fn form_button(control: Button) -> Button {
    form_action(control, ButtonVariant::Default)
}

pub fn form_action(control: Button, variant: ButtonVariant) -> Button {
    let outline = matches!(variant, ButtonVariant::Default | ButtonVariant::Danger);
    control
        .with_variant(variant)
        .when(outline, Button::outline)
        .px(space().sm)
}

/// Kit owns hover, press, focus, accessibility and tooltip behavior. Route
/// every activation through the same commands as the native menu and keys.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<gpui::SharedString>,
    command: Command,
    enabled: bool,
) -> Button {
    let label = label.into();
    command_button(id, label.clone(), command, enabled).tooltip(label)
}

pub(crate) fn command_button(
    id: impl Into<ElementId>,
    label: gpui::SharedString,
    command: Command,
    enabled: bool,
) -> Button {
    Button::new(id)
        .ghost()
        .xsmall()
        .compact()
        .accessibility_label(label)
        .disabled(!enabled)
        .tab_stop(enabled)
        .tab_index(0)
        .min_w(px(CONTROL))
        .h(px(CONTROL))
        .px_0()
        .flex_none()
        .on_click(move |_, window, cx| window.dispatch_action(Box::new(command), cx))
}

/// Kit distinguishes selected paint from the state announced to assistive technology.
pub fn choice(button: Button, selected: bool) -> Button {
    button.selected(selected).toggled(selected)
}

pub fn choose_photos_button(enabled: bool, layout: crate::workspace::Layout) -> Button {
    button(
        "choose",
        layout.text("Choose photos…"),
        Command::Open,
        enabled,
    )
    .primary()
    .small()
    .mt_2()
    .px_3()
    .h(px(FIELD))
    .child(icon(FOLDER, 16.))
    .child(layout.text("Choose photos…"))
    .child(format!("{MOD}O"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_canvas_button_builds_before_and_during_file_selection() {
        // GPUI checks for duplicate hover styles when constructing the element.
        let _ = choose_photos_button(true, Default::default());
        let _ = choose_photos_button(false, Default::default());
    }
}
