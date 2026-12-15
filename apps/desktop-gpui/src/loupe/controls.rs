use crate::{
    Viewer,
    operations::Action,
    shell::actions::Command,
    ui::{components::*, theme::*},
    workspace::name,
};
use gpui::{Context, Div, Pixels, ScrollStrategy, Size, Window, div, img, prelude::*, px, size};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::{
    VirtualListScrollHandle, h_virtual_list,
    scroll::{ScrollableElement, ScrollableMask},
};
use std::{rc::Rc, sync::Arc};

use super::Corner;
use crate::settings::Setting;
use gpui_kit::component::{
    Sizable,
    button::{Button, ButtonVariants},
    menu::{ContextMenuExt, DropdownMenu},
};

fn thumb_width(height: f32, portrait: bool) -> f32 {
    let (ratio, min) = if portrait { (0.68, 48.) } else { (1.25, 90.) };
    ((height - 13.) * ratio).round().max(min)
}

struct NavigatorDrag(usize);

struct Filmstrip {
    scroll: VirtualListScrollHandle,
    sizes: Rc<Vec<Size<Pixels>>>,
    anchor: Option<(usize, usize, Pixels)>,
}

impl Viewer {
    fn loupe_menu(&self) -> impl IntoElement + use<> {
        let layout = self.layout;
        let focus = self.focus.clone();
        let label = layout.text("Loupe settings");
        Button::new("loupe-settings")
            .ghost()
            .xsmall()
            .compact()
            .icon(SETTINGS)
            .tooltip(label)
            .accessibility_label(label)
            .dropdown_menu_with_anchor(gpui::Anchor::BottomRight, move |menu, window, _| {
                let cmd = |setting| Box::new(Command::Settings(setting));
                let mut menu = option_menu(menu, window)
                    .action_context(focus.clone())
                    .menu_with_check(
                        layout.text("Camera focus areas"),
                        layout.focus_boxes,
                        cmd(Setting::Focus),
                    )
                    .menu_with_check(
                        layout.text("Auto-hide toolbar"),
                        layout.auto_hide,
                        cmd(Setting::AutoHide),
                    )
                    .menu_with_check(
                        layout.text("Show navigator"),
                        !layout.navigator_hidden,
                        cmd(Setting::Navigator),
                    )
                    .separator();
                for (corner, label) in [
                    (Corner::TopLeft, "Top left"),
                    (Corner::TopRight, "Top right"),
                    (Corner::BottomLeft, "Bottom left"),
                    (Corner::BottomRight, "Bottom right"),
                ] {
                    menu = menu.menu_with_check(
                        layout.text(label),
                        layout.navigator_corner == corner,
                        cmd(Setting::Corner(corner)),
                    );
                }
                menu
            })
    }

    pub(super) fn zoom_controls(&self, cx: &Context<Self>) -> Div {
        let l = &self.layout;
        row()
            .absolute()
            .bottom(px(11.))
            .w_full()
            .justify_center()
            .child(
                row()
                    .id("loupe-tools")
                    .when(l.auto_hide, |d| {
                        d.opacity(0.)
                            .hover(|s| s.opacity(1.))
                            .in_focus(|s| s.opacity(1.))
                    })
                    .occlude()
                    .gap(px(2.))
                    .h(px(32.))
                    .px_1()
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().over_photo())
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        button("zoom-out", l.text("Zoom out"), Command::Step(-1), true)
                            .child(icon(IconName::Minus, 13.)),
                    )
                    .child(
                        button(
                            "zoom-input",
                            l.text("Zoom percentage"),
                            Command::File(Action::EditZoom),
                            true,
                        )
                        .min_w(gpui::rems(2.875))
                        .px_1()
                        .child(self.zoom_label()),
                    )
                    .child(
                        button("zoom-in", l.text("Zoom in"), Command::Step(1), true)
                            .child(icon(IconName::Plus, 13.)),
                    )
                    .child(
                        button("fit", l.text("Fit to window"), Command::Fit, true)
                            .child(icon(gpui_kit::assets::IconName::Focus, 15.)),
                    )
                    .child(
                        button("actual", l.text("Actual pixels"), Command::Actual, true)
                            .px_1()
                            .child("100%"),
                    )
                    .child(self.loupe_menu()),
            )
    }
    pub(super) fn navigator(&self, scale: f32, cx: &Context<Self>) -> Option<Div> {
        let image = self.loupe_image()?;
        let (vw, vh) = self.loupe.viewport;
        let (w, h) = self.loupe_dimensions(&image);
        if !self.zoom || self.layout.navigator_hidden || vw < 400. || vh < 240. {
            return None;
        }
        let factor = (150. / w as f32).min(110. / h as f32);
        let (nw, nh) = (w as f32 * factor, h as f32 * factor);
        let unit = scale * factor / self.loupe.factor.max(f32::EPSILON);
        let (cw, ch) = ((vw * unit).min(nw), (vh * unit).min(nh));
        if cw >= nw && ch >= nh {
            return None;
        }
        Some(
            div()
                .absolute()
                .occlude()
                .map(|d| match self.layout.navigator_corner {
                    Corner::TopLeft => d.top_3().left_3(),
                    Corner::TopRight => d.top_3().right_3(),
                    Corner::BottomLeft => d.bottom_12().left_3(),
                    Corner::BottomRight => d.bottom_12().right_3(),
                })
                .w(px(nw))
                .h(px(nh))
                .child(img(image).size_full())
                .child(
                    div()
                        .absolute()
                        .bottom_0()
                        .right_0()
                        .px_1()
                        .bg(cx.theme().over_photo())
                        .text_size(CAPTION)
                        .child(self.zoom_label()),
                )
                .child(
                    div()
                        .absolute()
                        .left(px((nw - cw) / 2. - self.loupe.offset.0 * unit))
                        .top(px((nh - ch) / 2. - self.loupe.offset.1 * unit))
                        .w(px(cw))
                        .h(px(ch))
                        .border_1()
                        .border_color(cx.theme().primary)
                        .bg(cx.theme().navigator_fill()),
                )
                .child(
                    div()
                        .id("navigator-pan")
                        .absolute()
                        .inset_0()
                        .cursor_move()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|view, e: &gpui::MouseDownEvent, _, _| {
                                view.loupe.navigator_drag = Some(e.position);
                                view.loupe.drag = None;
                            }),
                        )
                        .on_drag(NavigatorDrag(self.count), |_, _, _, cx| {
                            cx.new(|_| gpui::Empty)
                        })
                        .on_drag_move(cx.listener(
                            move |view, e: &gpui::DragMoveEvent<NavigatorDrag>, _, cx| {
                                if e.drag(cx).0 != view.count {
                                    return;
                                }
                                if let Some(old) =
                                    view.loupe.navigator_drag.replace(e.event.position)
                                {
                                    let delta = old - e.event.position;
                                    view.loupe.pan(
                                        f32::from(delta.x) / unit,
                                        f32::from(delta.y) / unit,
                                        (nw / unit, nh / unit),
                                    );
                                    cx.notify();
                                }
                            },
                        )),
                ),
        )
    }
    fn film_thumbnail(
        &self,
        i: usize,
        width: f32,
        height: f32,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let path = self.session.path(i);
        let selected = self.session.selected == Some(i);
        let visual = row()
            .bg(cx.theme().popover)
            .rounded(cx.theme().radius)
            .w_full()
            .h(px((height - 58.).max(20.)))
            .justify_center()
            .child(match self.grid.images.get(&i) {
                Some(Some(image)) => {
                    use gpui::StyledImage;
                    img(Arc::clone(&image.image))
                        .size_full()
                        .object_fit(gpui::ObjectFit::Contain)
                        .into_any_element()
                }
                _ => icon(PHOTO, 16.)
                    .text_color(cx.theme().muted_foreground)
                    .into_any_element(),
            });
        let viewer = cx.entity().downgrade();
        let caption = name(path);
        div()
            .id(("strip-drag", i))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |view, _, _, cx| view.prepare_drag(i, cx)),
            )
            .on_drag(i, move |_, _, _, cx| {
                cx.new(|_| crate::shell::drag::Badge(caption.clone()))
            })
            .external_drag_payload(move |i: &usize, _, cx| {
                viewer.upgrade()?.read(cx).drag_payload(*i)
            })
            .child(
                button(("strip", i), name(path), Command::Select(i), true)
                    .w(px(width))
                    .h(px(height - 18.))
                    .p_1()
                    .aria_selected(self.grid.selected.contains(&i) || selected)
                    .border_1()
                    .border_color(cx.theme().transparent)
                    .when(!selected && self.grid.selected.contains(&i), |d| {
                        d.border_dashed().border_color(cx.theme().selection)
                    })
                    .when(selected, |d| d.border_color(cx.theme().primary))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .child(visual)
                            .when(self.layout.grid_metadata, |d| {
                                d.child(
                                    row()
                                        .h(gpui::rems(0.875))
                                        .justify_center()
                                        .child(badges(&self.session.marks[i])),
                                )
                            })
                            .child(
                                div()
                                    .truncate()
                                    .text_center()
                                    .text_size(CAPTION)
                                    .child(name(path)),
                            ),
                    ),
            )
            .context_menu(self.photo_menu(i, cx))
    }

    pub(super) fn filmstrip(
        &self,
        width: f32,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let len = self.session.visible.len();
        let edge = thumb_width(height, self.layout.portrait);
        let item = size(px(edge), px(height - 18.));
        let position = self.session.position().unwrap_or_default();
        let state = window.use_keyed_state(("filmstrip", self.grid.epoch), cx, |_, _| Filmstrip {
            scroll: VirtualListScrollHandle::new(),
            sizes: Rc::default(),
            anchor: None,
        });
        let (scroll, sizes) = state.update(cx, |strip, _| {
            if strip.sizes.len() != len || strip.sizes.first() != Some(&item) {
                strip.anchor = None;
                strip.sizes = Rc::new(vec![item; len]);
            }
            // Keep manual scrolling through image delivery and background page appends.
            let anchor = (self.session.visible[position], position, px(width));
            if strip.anchor != Some(anchor) {
                strip
                    .scroll
                    .scroll_to_item(position, ScrollStrategy::Center);
                strip.anchor = Some(anchor);
            }
            (strip.scroll.clone(), Rc::clone(&strip.sizes))
        });
        let mut list = h_virtual_list(
            cx.entity(),
            "film-photos",
            sizes,
            move |view, range, _, cx| {
                // Kit measures a single item before rendering the visible range.
                // The strip always fits at least two thumbnails.
                if range.len() > 1 {
                    view.grid.visible = range.clone();
                    view.pump(cx);
                    view.summaries(cx);
                }
                view.session.visible[range]
                    .iter()
                    .map(|&i| view.film_thumbnail(i, edge, height, cx))
                    .collect()
            },
        )
        .track_scroll(&scroll)
        .gap(px(5.))
        .px(px(9.))
        .py(px(8.))
        .overflow_y_hidden();
        // GPUI maps precise vertical deltas to X on a single-axis viewport.
        list.style().restrict_scroll_to_axis = Some(false);
        div()
            .relative()
            .w_full()
            .h(px(height))
            .flex_none()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .child(list)
            .child(ScrollableMask::vertical_wheel(&scroll))
            .horizontal_scrollbar(&scroll)
    }
}

#[cfg(test)]
mod tests {
    use super::thumb_width;
    #[test]
    fn filmstrip_width_matches_the_desktop_orientation_and_height() {
        assert_eq!(thumb_width(116., false), 129.);
        assert_eq!(thumb_width(116., true), 70.);
        assert_eq!(thumb_width(84., false), 90.);
        assert_eq!(thumb_width(300., true), 195.);
    }
}
