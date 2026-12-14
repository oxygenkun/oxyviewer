use crate::{actions::Command, theme::*};
use gpui::{Div, ElementId, FontWeight, Role, Stateful, Svg, div, prelude::*, px, rgb, rgba, svg};

// Single-colour path data keeps glyphs crisp at the window's device scale.
pub const LEFT: &str = "M15 5l-7 7 7 7";
pub const RIGHT: &str = "M9 5l7 7-7 7";
pub const SIDEBAR: &str = "M5 4h14q2 0 2 2v12q0 2-2 2H5q-2 0-2-2V6q0-2 2-2ZM9 4v16";
pub const INSPECTOR: &str = "M5 4h14q2 0 2 2v12q0 2-2 2H5q-2 0-2-2V6q0-2 2-2ZM15 4v16";
pub const PHOTO: &str =
    "M5 4h14q2 0 2 2v12q0 2-2 2H5q-2 0-2-2V6q0-2 2-2ZM3 16l5-5 4 4 4-5 5 6M9 8h.1";
pub const FOLDER: &str = "M2 18V6q0-2 2-2h5l3 3h7q2 0 2 2v2M2 18l3-7h17l-3 8H3Z";
pub const FIND: &str = "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0ZM15 15l6 6";
pub const CLEAR: &str = "M6 6l12 12M6 18 18 6";
pub const KEYS: &str = "M4 5h16q2 0 2 2v10q0 2-2 2H4q-2 0-2-2V7q0-2 2-2ZM6 9h.1M10 9h.1M14 9h.1M18 9h.1M6 12h.1M10 12h.1M14 12h.1M18 12h.1M8 15h8";
pub const COPY: &str = "M9 9h11v12H9ZM5 15H3V3h11v2";
pub const EXPAND: &str = "M4 9V4h5M15 4h5v5M20 15v5h-5M9 20H4v-5";

pub fn icon(path: &str, edge: f32) -> Svg {
    let data = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="{path}" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>"#
    );
    svg()
        .data(data.as_bytes())
        .text_color(rgb(TEXT))
        .size(px(edge))
        .flex_none()
}

pub fn row() -> Div {
    div().flex().items_center().gap(px(6.)).min_w_0()
}

struct Tooltip(gpui::SharedString);

impl Render for Tooltip {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .max_w(px(350.))
            .truncate()
            .rounded(px(6.))
            .bg(rgb(RAISED))
            .border_1()
            .border_color(rgba(LINE))
            .text_size(px(12.))
            .text_color(rgb(TEXT))
            .child(self.0.clone())
    }
}

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<gpui::SharedString>,
    command: Command,
    enabled: bool,
) -> Stateful<Div> {
    let label = label.into();
    row()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .tooltip(move |_, cx| cx.new(|_| Tooltip(label.clone())).into())
        .justify_center()
        .h(px(26.))
        .min_w(px(26.))
        .flex_none()
        .rounded(px(6.))
        .border_1()
        .border_color(rgba(0))
        .when(enabled, |b| {
            b.cursor_pointer()
                .tab_index(0)
                .hover(|s| s.bg(rgba(HOVER)))
                .focus_visible(|s| s.border_color(rgb(ACCENT)))
                .on_click(move |_, window, cx| window.dispatch_action(Box::new(command), cx))
        })
        .when(!enabled, |b| b.opacity(0.42))
}

pub fn keycap(label: impl Into<gpui::SharedString>) -> Div {
    row()
        .justify_center()
        .flex_none()
        .px(px(5.))
        .h(px(19.))
        .rounded(px(4.))
        .bg(rgba(HOVER))
        .text_color(rgb(MUTED))
        .text_size(px(11.))
        .child(label.into())
}

pub fn heading(label: &'static str) -> Div {
    div()
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(label)
}

pub fn detail(label: &'static str, value: String) -> Div {
    row()
        .justify_between()
        .h(px(26.))
        .child(div().text_color(rgb(MUTED)).flex_none().child(label))
        .child(div().font_family(MONO).truncate().child(value))
}
