//! Base owns modal semantics, focus containment, layering and backdrop input.
//! The workspace remains the source of truth for which sheet is open.
use crate::{Viewer, shell::actions::Command};
use gpui::{Context, div, prelude::*, px};
use gpui_kit::{
    base::{Dialog, DialogBackdrop, DialogPopup, Sheet},
    component::{ActiveTheme, scroll::ScrollableElement},
};

impl Viewer {
    pub(super) fn dialog(
        &self,
        width: f32,
        height: f32,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        if !self.settings.open {
            let sheet = Sheet::new(cx);
            let theme = cx.theme();
            return sheet
                .focus_handle(self.modal_focus.clone())
                .overlay_closable(false)
                .request_close(|window, cx| window.dispatch_action(Box::new(Command::Escape), cx))
                .overlay(div().absolute().inset_0().occlude().bg(theme.overlay))
                .surface(
                    div()
                        .id("photo-sheet")
                        .role(gpui::Role::Dialog)
                        .aria_label(self.layout.text("Photo actions"))
                        .a11y_synthetic_children(|builder| builder.parent_node().set_modal())
                        .absolute()
                        .right_0()
                        .top_0()
                        .h_full()
                        .w(px(350_f32.min(width)))
                        .occlude()
                        .bg(theme.popover)
                        .border_l_1()
                        .border_color(theme.border)
                        .child(
                            self.file_panel(theme)
                                .overflow_y_scrollbar()
                                .id("photo-actions")
                                .size_full()
                                .p_4(),
                        ),
                )
                .into_any_element();
        }
        let compact = width <= 700.;
        let margin = if compact { 20. } else { 44. };
        let dialog = Dialog::new(cx);
        let theme = cx.theme();
        let sheet = div()
            .id("sheet")
            .overflow_hidden()
            .w(px((width - margin).min(960.)))
            .h(px((height - margin).min(700.)))
            .rounded(theme.radius_tokens().xl)
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .child(self.settings_panel(compact, theme, cx.weak_entity()));
        let title = "Settings";
        let backdrop = DialogBackdrop::new()
            .size_full()
            .child(div().size_full().occlude().bg(theme.overlay));
        dialog
            .accessibility_label(self.layout.text(title))
            .focus_handle(self.modal_focus.clone())
            .close_on_escape(compact)
            .close_on_backdrop_press(false)
            // The focused control owns Enter. There is no implicit default
            // file action, and Escape first cancels shortcut capture.
            .on_ok(|_, _, cx| {
                cx.propagate();
                false
            })
            .on_cancel(|_, window, cx| {
                window.dispatch_action(Box::new(Command::Escape), cx);
                false
            })
            .backdrop(backdrop)
            .popup(DialogPopup::new().child(sheet))
            .into_any_element()
    }
}
