use super::icon;
use crate::ui::theme::*;
use gpui::{FontWeight, div, prelude::*, px};
use gpui_kit::{
    assets::IconName,
    component::menu::{PopupMenu, PopupMenuItem},
};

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
            .py(ROW_GAP)
            .font_weight(FontWeight::NORMAL)
            .text_size(BODY)
            .line_height(gpui::relative(1.5))
            .child(div().min_w_0().truncate().child(text.clone()))
    })
    .accessibility_label(label)
    .icon(file_menu_icon(glyph))
}
