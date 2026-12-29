use super::{icon, row};
use crate::ui::theme::*;
use gpui::{Div, FontWeight, div, prelude::*, px};
use gpui_kit::{
    assets::IconName,
    component::{
        Theme,
        button::{Button, ButtonVariant, ButtonVariants},
    },
};

/// Keep the whole row painted, including the indent and trailing actions.
pub fn tree_row(
    density: Density,
    depth: usize,
    selected: bool,
    enabled: bool,
    theme: &Theme,
) -> Div {
    row()
        .w_full()
        .h(density.sidebar_row())
        .flex_none()
        .rounded(theme.radius)
        .gap_0()
        .pl(px(3.))
        .pr(ROW_GAP)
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
        .px(space().xxs)
        // Let the indent shrink first on paths deeper than the available panel.
        .min_w(px(40.))
        .flex_1()
        .h_full()
        .child(
            row()
                .w_full()
                .gap(space().sm)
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

/// Shared focus and press states for Base radio buttons and tabs. Keep
/// the distinct hover colors of segmented controls and list navigation.
pub fn choice_surface<S: Styled + StatefulInteractiveElement + FluentBuilder>(
    control: S,
    theme: &Theme,
    selected: bool,
    fill: gpui::Hsla,
) -> S {
    control
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.transparent)
        .cursor_pointer()
        .focus_visible(|s| super::control_focus(s, theme))
        .active(|s| s.bg(theme.button_active))
        .when(selected, |b| {
            b.bg(fill).border_color(theme.border).shadow_sm()
        })
}
