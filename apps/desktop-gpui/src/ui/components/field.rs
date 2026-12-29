use super::{control_focus, row};
use crate::ui::theme::*;
use gpui::{Div, prelude::*, px};
use gpui_kit::component::{Sizable, Theme, input::Input};

pub fn search_field(theme: &Theme, editing: bool, focused: bool) -> Div {
    row()
        .gap(SEARCH_INSET)
        .pl(FIELD_INSET)
        .pr(SEARCH_INSET)
        .h(px(FIELD))
        .flex_none()
        .rounded(theme.radius)
        .bg(theme.background)
        .border_1()
        .border_color(theme.border)
        .when(focused, |d| control_focus(d, theme))
        .when(!editing, |d| d.hover(|s| s.border_color(theme.input)))
}

pub fn form_input(input: Input) -> Input {
    Styled::h(input.small(), px(FORM_CONTROL))
        .text_size(BODY)
        .py_0()
        .px(space().sm)
}

/// Kit's inherent Input::h only sizes multiline editors. Set the style on
/// single-line searches so focus and text scaling preserve the field height.
pub fn search_input(input: Input, height: f32) -> Input {
    Styled::h(input, px(height)).text_size(CAPTION).py_0()
}
