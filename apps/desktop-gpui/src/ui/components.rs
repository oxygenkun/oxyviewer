use crate::{
    shell::actions::{Command, MOD},
    ui::theme::*,
};
use gpui::{Div, ElementId, FontWeight, div, prelude::*, px, rgb};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Disableable, Selectable, Sizable, Theme,
    button::{Button, ButtonVariant, ButtonVariants},
    input::Input,
    menu::{PopupMenu, PopupMenuItem},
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

// Tauri's asset and folder menus share a 216px minimum and an 8px viewport inset.
pub fn file_menu(menu: PopupMenu, window: &gpui::Window) -> PopupMenu {
    bounded_menu(menu, window, 216.)
}

pub fn option_menu(menu: PopupMenu, window: &gpui::Window) -> PopupMenu {
    bounded_menu(menu, window, 168.)
}

fn bounded_menu(menu: PopupMenu, window: &gpui::Window, minimum: f32) -> PopupMenu {
    let viewport = window.viewport_size();
    let width = (viewport.width - px(16.)).max(px(0.));
    menu.min_w(width.min(px(minimum)))
        .max_w(width.min(px(360.)))
        .max_h((viewport.height - px(16.)).max(px(0.)))
        .scrollable(true)
}

const MENU_ICON: f32 = 13.;
const MENU_ROW: f32 = 32.;

fn file_menu_icon(glyph: IconName) -> gpui_kit::component::Icon {
    // Kit supplies the other half of the icon-to-label gap.
    icon(glyph, MENU_ICON).mr_1()
}

pub fn file_submenu_icon(glyph: IconName) -> gpui_kit::component::Icon {
    // Kit owns the submenu label. Its icon slot sets the minimum row height.
    file_menu_icon(glyph).my(px((MENU_ROW - MENU_ICON) / 2.))
}

pub fn delete_menu_item(label: &'static str) -> PopupMenuItem {
    // Keep Kit's danger highlight for both pointer and keyboard selection.
    PopupMenuItem::new(label)
        .icon(file_menu_icon(IconName::Trash))
        .danger()
}

pub fn file_menu_item(glyph: IconName, label: impl Into<gpui::SharedString>) -> PopupMenuItem {
    let label = label.into();
    let text = label.clone();
    // Only replace the label slot. Kit keeps the hit target, selection and keyboard handling.
    PopupMenuItem::element(move |_, _| {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .min_h(px(MENU_ROW))
            .py(px(6.))
            .font_weight(FontWeight::NORMAL)
            .text_size(BODY)
            .line_height(gpui::relative(1.5))
            .child(div().min_w_0().truncate().child(text.clone()))
    })
    .accessibility_label(label)
    .icon(file_menu_icon(glyph))
}

/// Match the Kit focus line on Base controls without changing their layout.
pub fn control_focus<S: Styled>(control: S, theme: &Theme) -> S {
    control
        .border_color(theme.ring)
        .shadow(vec![gpui::BoxShadow {
            color: theme.ring.opacity(0.24),
            spread_radius: px(2.),
            offset: gpui::point(px(0.), px(0.)),
            blur_radius: px(0.),
            inset: false,
        }])
}

pub fn form_button(control: Button) -> Button {
    control
        .with_variant(ButtonVariant::Default)
        .outline()
        .px(px(8.))
}

pub fn form_input(input: Input) -> Input {
    Styled::h(input.small(), px(FORM_CONTROL))
        .text_size(BODY)
        .py_0()
        .px(px(8.))
}

/// Kit's inherent Input::h only sizes multiline editors. Set the style on
/// single-line searches so focus and text scaling preserve the field height.
pub fn search_input(input: Input, height: f32) -> Input {
    Styled::h(input, px(height)).text_size(CAPTION).py_0()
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

/// Keep the whole row painted, including the indent and trailing actions.
pub fn tree_row(depth: usize, selected: bool, enabled: bool, theme: &Theme) -> Div {
    row()
        .w_full()
        .h(px(SIDEBAR_ROW))
        .flex_none()
        .rounded(theme.radius)
        .gap_0()
        .pl(px(3.))
        .pr(px(6.))
        .when(enabled && !selected, |d| {
            d.hover(|s| s.bg(theme.list_hover))
        })
        .when(selected, |d| d.bg(theme.sidebar_accent))
        .child(div().w(px(TREE_INDENT * depth as f32)))
}

/// Reserve the disclosure lane for leaves without creating an empty button.
pub fn tree_disclosure(toggle: Option<Button>, expanded: bool, theme: &Theme) -> Div {
    div().flex_none().w(px(19.)).children(toggle.map(|button| {
        button
            .min_w_0()
            .w_full()
            .aria_expanded(expanded)
            .with_variant(ButtonVariant::Text)
            .child(
                icon(
                    if expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    },
                    13.,
                )
                .text_color(theme.muted_foreground),
            )
    }))
}

pub fn nav_count(count: impl ToString, theme: &Theme) -> Div {
    div()
        .flex_none()
        .text_size(CAPTION)
        .font_weight(FontWeight::NORMAL)
        .text_color(theme.muted_foreground)
        .child(count.to_string())
}

pub fn tree_button(
    control: Button,
    selected: bool,
    glyph: IconName,
    label: Div,
    theme: &Theme,
) -> Button {
    let edge = if matches!(glyph, IconName::Tag) {
        14.
    } else {
        15.
    };
    control
        .with_variant(ButtonVariant::Text)
        .aria_selected(selected)
        .px(px(2.))
        // Let the indent shrink first on paths deeper than the available panel.
        .min_w(px(40.))
        .flex_1()
        .h_full()
        .child(
            row()
                .w_full()
                .gap(px(8.))
                .text_size(CAPTION)
                .line_height(gpui::relative(1.5))
                .font_weight(if selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .child(icon(glyph, edge).text_color(if selected {
                    theme.sidebar_accent_foreground
                } else {
                    theme.muted_foreground
                }))
                .child(label.flex_1().min_w_0()),
        )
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
