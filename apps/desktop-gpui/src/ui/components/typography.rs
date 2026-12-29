use super::row;
use crate::ui::theme::*;
use gpui::{Div, FontWeight, div, prelude::*, px, rgb};
use gpui_kit::component::Theme;

pub fn nav_count(count: impl ToString, theme: &Theme) -> Div {
    div()
        .flex_none()
        .text_size(CAPTION)
        .font_weight(FontWeight::NORMAL)
        .text_color(theme.muted_foreground)
        .child(count.to_string())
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
