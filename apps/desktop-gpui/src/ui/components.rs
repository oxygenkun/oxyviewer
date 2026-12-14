use crate::{
    shell::actions::{Command, MOD},
    ui::theme::*,
};
use gpui::{Div, ElementId, FontWeight, div, prelude::*, px, rgb};
use gpui_kit::component::{
    Disableable, Selectable, Sizable, Theme,
    button::{Button, ButtonVariants},
    scroll::ScrollableElement,
};

pub use gpui_kit::assets::IconName::{
    Ellipsis as MORE, FolderOpen as FOLDER, FolderPlus as ADD_FOLDER, Grid3x2 as GRID,
    Image as PHOTO, Keyboard as KEYS, Maximize as EXPAND, Plus as PLUS, Search as FIND,
    Settings as SETTINGS, X as CLEAR,
};

pub fn icon(name: gpui_kit::assets::IconName, edge: f32) -> gpui_kit::component::Icon {
    gpui_kit::component::Icon::new(name)
        .with_size(px(edge))
        .flex_none()
}

pub fn row() -> Div {
    div().flex().items_center().gap(px(6.)).min_w_0()
}

/// UniformList owns the viewport. Bind Kit's overlay to the same handle so
/// dragging the thumb and revealing a selection update the same visible rows.
#[track_caller]
pub fn scrollable_list<R: IntoElement>(
    id: impl Into<ElementId>,
    scroll: &gpui::UniformListScrollHandle,
    count: usize,
    render: impl Fn(std::ops::Range<usize>, &mut gpui::Window, &mut gpui::App) -> Vec<R> + 'static,
) -> Div {
    div()
        .relative()
        .child(
            gpui::uniform_list(id, count, render)
                .track_scroll(scroll)
                .size_full(),
        )
        .vertical_scrollbar(scroll)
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

/// Directory and tag rows share one hover surface across the disclosure and title.
pub fn tree_row(selected: bool, theme: &Theme) -> Div {
    row()
        .relative()
        .rounded(theme.radius)
        .gap_0()
        .when(!selected, |d| d.hover(|s| s.bg(theme.sidebar_accent)))
        .when(selected, |d| {
            d.bg(theme.sidebar_accent).child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(8.))
                    .w(px(1.))
                    .h(px(13.))
                    .bg(theme.primary),
            )
        })
}

pub fn segments(theme: &Theme) -> Div {
    row()
        .gap_0()
        .p(px(2.))
        .rounded(theme.radius + px(2.))
        .bg(theme.tab_bar_segmented)
}

pub fn popup(theme: &Theme) -> Div {
    div()
        .occlude()
        .rounded(theme.radius_lg)
        .shadow_lg()
        .bg(theme.popover)
        .text_color(theme.popover_foreground)
        .border_1()
        .border_color(theme.border)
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

pub fn keycap(label: impl Into<gpui::SharedString>) -> gpui_kit::component::kbd::Kbd {
    gpui_kit::component::kbd::Kbd::label(label)
}

pub fn heading(label: &'static str) -> Div {
    div()
        .text_size(HEADING)
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

pub fn badges(marks: &crate::workspace::Marks) -> Div {
    use oxy_core::contracts::PickLabel;
    let color = marks.color.as_ref().and_then(|value| {
        COLORS
            .iter()
            .find(|(label, _)| label.eq_ignore_ascii_case(value))
    });
    row()
        .gap_1()
        .text_size(CAPTION)
        .font_family(MONO)
        .when_some(marks.pick, |d, p| {
            let (label, c) = match p {
                PickLabel::Accepted => ("✓", COLORS[2].1),
                PickLabel::Pending => ("−", COLORS[1].1),
                PickLabel::Rejected => ("×", COLORS[0].1),
            };
            d.child(div().text_color(rgb(c)).child(label))
        })
        .when(marks.rating > 0, |d| {
            d.child(
                div()
                    .text_color(rgb(RATING))
                    .child(format!("★{}", marks.rating)),
            )
        })
        .when_some(color, |d, (_, value)| {
            d.child(div().rounded_full().size(px(7.)).bg(rgb(*value)))
        })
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
