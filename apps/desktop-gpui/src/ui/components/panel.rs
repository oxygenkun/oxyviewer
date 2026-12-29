use super::{heading, row};
use crate::ui::theme::*;
use gpui::{Div, div, prelude::*};
use gpui_kit::component::{Theme, empty::Empty, spinner::Spinner};

pub fn empty_state(loading: bool) -> Empty {
    Empty::new().when(loading, |d| d.child(Spinner::new()))
}

pub fn panel_header(title: &'static str) -> Div {
    row().justify_between().child(heading(title))
}

pub fn segments(theme: &Theme) -> Div {
    row()
        .gap_0()
        .p(space().xxs)
        .rounded(theme.radius + space().xxs)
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
