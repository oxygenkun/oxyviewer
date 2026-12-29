use crate::{
    Viewer,
    operations::Action,
    shell::actions::Command,
    ui::{components::*, theme::*},
    workspace::name,
};
use gpui::{Context, Div, ScrollHandle, Window, div, img, point, prelude::*, px, size};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::scroll::{ScrollableElement, ScrollableMask};
use std::{ops::Range, sync::Arc};

use super::Corner;
use crate::settings::{Setting, switch_row};
use gpui_kit::component::{
    Selectable, Sizable,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    menu::ContextMenuExt,
    popover::Popover,
};

// The filmstrip has a one-pixel top border and six pixels of padding per side.
const STRIP_INSET: f32 = 6.;
const STRIP_CHROME: f32 = 1. + STRIP_INSET * 2.;

fn thumb_width(height: f32, portrait: bool) -> f32 {
    let (ratio, min) = if portrait { (0.68, 48.) } else { (1.25, 90.) };
    ((height - STRIP_CHROME) * ratio).round().max(min)
}

struct NavigatorDrag(usize);

fn navigator_unit(dims: (f32, f32)) -> f32 {
    (156. / dims.0).min(98. / dims.1)
}

impl super::Loupe {
    fn drag_navigator(&mut self, position: gpui::Point<gpui::Pixels>) -> bool {
        let Some(old) = self.navigator_drag else {
            return false;
        };
        let Some((w, h, scale)) = self.drawn_image else {
            return false;
        };
        // A keyboard zoom may have changed the scale since the last draw.
        let (_, dims) = self.scaled_size((w, h), true, scale);
        let unit = navigator_unit(dims);
        let delta = old - position;
        self.navigator_drag = Some(position);
        self.pan(f32::from(delta.x) / unit, f32::from(delta.y) / unit, dims);
        true
    }
}

fn navigator_axis(edge: f32, view: f32, offset: f32, unit: f32) -> (f32, f32) {
    // Keep even the minimum-size frame inside the thumbnail at either pan limit.
    let extent = (view * unit).max(8.).min(edge);
    let start = (edge - extent) / 2. - offset * unit;
    (start.clamp(0., edge - extent), extent)
}

// Every thumbnail has the same width. Derive origins directly so a page append
// or deletion never needs a per-photo size table or a prefix-sum pass.
#[derive(Clone, Copy, PartialEq)]
struct StripGeometry {
    viewport: f32,
    edge: f32,
    gap: f32,
    inset: f32,
}

struct StripCells {
    mounted: Range<usize>,
    visible: Range<usize>,
}

impl StripGeometry {
    fn left(self, index: usize) -> f32 {
        self.inset + index as f32 * (self.edge + self.gap)
    }

    fn content_width(self, len: usize) -> f32 {
        self.left(len.saturating_sub(1)) + self.edge + self.inset
    }

    fn cells(self, offset: f32, len: usize) -> StripCells {
        let stride = self.edge + self.gap;
        let start = ((offset - self.inset).max(0.) / stride).floor() as usize;
        let end = ((offset + self.viewport - self.inset) / stride).ceil() as usize;
        // Keep Kit's trailing overscan mounted. Neither that cell nor a cell
        // ending in the gap at the left edge should claim a visible slot.
        let in_gap = offset >= self.left(start) + self.edge;
        StripCells {
            mounted: start.min(len)..(end + 1).min(len),
            visible: (start + usize::from(in_gap)).min(len)..end.min(len),
        }
    }
}

#[derive(Default)]
struct Filmstrip {
    scroll: ScrollHandle,
    anchor: Option<(usize, StripGeometry)>,
}

impl Filmstrip {
    fn layout(&mut self, geometry: StripGeometry, position: usize, len: usize) -> StripCells {
        let anchor = (position, geometry);
        let current = -f32::from(self.scroll.offset().x);
        let offset = if self.anchor == Some(anchor) {
            current
        } else {
            self.anchor = Some(anchor);
            geometry.left(position) + (geometry.edge - geometry.viewport) * 0.5
        };
        // Clamp before choosing cells, including the frame that removes the last item.
        let max = (geometry.content_width(len) - geometry.viewport).max(0.);
        let offset = offset.clamp(0., max);
        if offset != current {
            self.scroll.set_offset(point(px(-offset), px(0.)));
        }
        geometry.cells(offset, len)
    }
}

const TOOLBAR_BOTTOM: f32 = 11.;
const SETTINGS_WIDTH: f32 = 206.;

struct Toolbar {
    focus: gpui::FocusHandle,
    open: bool,
}

fn tool(button: Button, active: bool, cx: &gpui::App) -> Button {
    let theme = cx.theme();
    button
        .custom(
            ButtonCustomVariant::new(cx)
                .foreground(if active {
                    theme.primary
                } else {
                    theme.muted_foreground
                })
                .hover(theme.selection_fill())
                .hover_foreground(theme.primary)
                .active(theme.selection_fill()),
        )
        .min_w(px(25.))
        .h(px(24.))
        .px(ROW_GAP)
        .rounded(theme.radius_tokens().sm)
}

impl Viewer {
    fn corner_button(&self, corner: Corner, label: &'static str, cx: &Context<Self>) -> Button {
        let selected = self.layout.navigator_corner == corner;
        let theme = cx.theme();
        let marker = div()
            .absolute()
            .w(px(9.))
            .h(px(6.))
            .border_1()
            .border_color(theme.muted_foreground)
            .bg(theme.popover);
        let marker = match corner {
            Corner::TopLeft => marker.top(px(5.)).left(px(5.)),
            Corner::TopRight => marker.top(px(5.)).right(px(5.)),
            Corner::BottomLeft => marker.bottom(px(5.)).left(px(5.)),
            Corner::BottomRight => marker.bottom(px(5.)).right(px(5.)),
        };
        button(
            label,
            self.layout.text(label),
            Command::Settings(Setting::Corner(corner)),
            true,
        )
        .relative()
        .flex_1()
        .h(px(34.))
        .rounded(theme.radius_tokens().sm)
        .border_1()
        .border_color(theme.input)
        .bg(theme.group_box)
        .selected(selected)
        .when(selected, |b| {
            b.border_color(theme.selection).bg(theme.selection_fill())
        })
        .child(marker)
        .when(selected, |b| {
            b.child(
                icon(IconName::Check, 10.)
                    .absolute()
                    .right(px(2.))
                    .map(|icon| {
                        if corner == Corner::BottomRight {
                            icon.top(px(2.))
                        } else {
                            icon.bottom(px(2.))
                        }
                    })
                    .text_color(theme.primary),
            )
        })
    }

    fn loupe_menu(
        &self,
        toolbar: gpui::Entity<Toolbar>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Popover {
        let layout = self.layout;
        let label = layout.text("Loupe settings");
        let open = toolbar.read(cx).open;
        let theme = cx.theme();
        let trigger = Button::new("loupe-settings")
            .xsmall()
            .compact()
            .tab_stop(true)
            .tooltip(label)
            .accessibility_label(label)
            .aria_expanded(open)
            .child(icon(IconName::Settings2, 14.));
        let cols = layout.columns(window.viewport_size().width.into());
        let (width, height) = self.loupe.viewport;
        // Align the panel with the bottom of the toolbar when there is room
        // beside it. In a narrow pane, keep the trigger clear below the panel.
        let beside = width / 2. >= 112. + SETTINGS_WIDTH + 13.;
        let mut popover = Popover::new("loupe-options")
            .anchor(if beside {
                gpui::Anchor::LeftCenter
            } else {
                gpui::Anchor::BottomCenter
            })
            .offset(px(if beside { 32. } else { 10. }))
            .when(beside, |p| {
                p.boundary(gpui::Bounds::new(
                    gpui::point(px(cols.left), px(0.)),
                    size(px(width), px(HEADER + height - TOOLBAR_BOTTOM)),
                ))
            })
            .open(open)
            .on_open_change(move |&open, _, cx| {
                toolbar.update(cx, |bar, cx| {
                    bar.open = open;
                    cx.notify();
                });
            })
            .trigger(tool(trigger, open, cx))
            .w(px(SETTINGS_WIDTH))
            .p(px(9.))
            .bg(theme.popover)
            .text_size(CAPTION)
            .text_color(theme.muted_foreground);
        if open {
            let hint = if layout.wheel_zoom {
                "Scroll or pinch to zoom · drag to pan"
            } else {
                "Pinch to zoom · two-finger scroll to pan"
            };
            popover = popover
                .child(
                    div()
                        .px(space().xxs)
                        .pb(px(9.))
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::BOLD)
                                .text_color(theme.foreground)
                                .child(label),
                        )
                        .child(div().mt(px(3.)).font_family(MONO).child(layout.text(hint))),
                )
                .child(
                    switch_row(
                        "loupe-auto-hide",
                        layout.text("Auto-hide toolbar"),
                        layout.auto_hide,
                        Setting::AutoHide,
                    )
                    .compact(),
                )
                .child(
                    switch_row(
                        "loupe-navigator",
                        layout.text("Show navigator"),
                        !layout.navigator_hidden,
                        Setting::Navigator,
                    )
                    .compact(),
                )
                .child(
                    div()
                        .px(space().xxs)
                        .mt(px(3.))
                        .mb(ROW_GAP)
                        .child(layout.text("Position")),
                )
                .child(
                    row().gap(space().xs).children(
                        [
                            (Corner::TopLeft, "Top left"),
                            (Corner::TopRight, "Top right"),
                            (Corner::BottomLeft, "Bottom left"),
                            (Corner::BottomRight, "Bottom right"),
                        ]
                        .map(|(corner, label)| self.corner_button(corner, label, cx)),
                    ),
                );
        }
        popover
    }

    pub(super) fn zoom_controls(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let l = &self.layout;
        // Scope both the popup and its focus group to the mounted toolbar.
        let toolbar = window.use_keyed_state("loupe-toolbar", cx, |_, cx| Toolbar {
            focus: cx.focus_handle(),
            open: false,
        });
        let state = toolbar.read(cx);
        let keyboard = window.last_input_was_keyboard() && state.focus.contains_focused(window, cx);
        let hide = l.auto_hide && !state.open && !keyboard;
        let focus = l.focus_boxes != window.modifiers().alt;
        let command = |id, label, action| button(id, l.text(label), action, true);
        let tools = row()
            .gap(space().xxs)
            .h(px(32.))
            .px(px(3.))
            .rounded(cx.theme().radius_tokens().sm)
            .bg(cx.theme().over_photo())
            .border_1()
            .border_color(cx.theme().input)
            .shadow_md()
            .child(
                tool(
                    command("zoom-out", "Zoom out", Command::Step(-1)),
                    false,
                    cx,
                )
                .child(icon(IconName::Minus, 14.)),
            )
            .child(
                tool(
                    command(
                        "zoom-input",
                        "Zoom percentage",
                        Command::File(Action::EditZoom),
                    ),
                    false,
                    cx,
                )
                .min_w(px(43.))
                .child(
                    div()
                        .font_family(MONO)
                        .text_size(CAPTION)
                        .text_color(cx.theme().foreground)
                        .child(self.zoom_label()),
                ),
            )
            .child(
                tool(command("zoom-in", "Zoom in", Command::Step(1)), false, cx)
                    .child(icon(IconName::Plus, 14.)),
            )
            .child(
                div()
                    .mx(space().xxs)
                    .w(px(1.))
                    .h(px(15.))
                    .bg(cx.theme().border),
            )
            .child(
                tool(
                    command(
                        "loupe-focus",
                        "Camera focus areas",
                        Command::Settings(Setting::Focus),
                    ),
                    focus,
                    cx,
                )
                .selected(focus)
                .child(icon(IconName::Focus, 14.)),
            )
            .child(self.loupe_menu(toolbar.clone(), window, cx));
        row().absolute().bottom_0().w_full().justify_center().child(
            div()
                .id("loupe-tools")
                .occlude()
                .track_focus(&state.focus)
                .tab_stop(false)
                .pb(px(TOOLBAR_BOTTOM))
                .when(l.auto_hide, |d| d.pt(space().xl).px(space().xxl))
                .when(hide, |d| d.opacity(0.).hover(|s| s.opacity(1.)))
                .child(tools),
        )
    }

    pub(super) fn navigator(
        &self,
        dims: (f32, f32),
        frame: super::Frame,
        cx: &Context<Self>,
    ) -> Option<Div> {
        if !self.zoom || self.layout.navigator_hidden {
            return None;
        }
        let image = frame.image?;
        let (vw, vh) = self.loupe.viewport;
        if (dims.0 <= vw && dims.1 <= vh) || vh < 200. {
            return None;
        }
        // Use the actual layer dimensions in logical pixels for both the
        // viewport and pointer deltas, including during progressive loading.
        let unit = navigator_unit(dims);
        let (nw, nh) = (dims.0 * unit, dims.1 * unit);
        let (x, cw) = navigator_axis(nw, vw, self.loupe.offset.0, unit);
        let (y, ch) = navigator_axis(nh, vh, self.loupe.offset.1, unit);
        let theme = cx.theme();
        let fit = super::geometry::base_fit(&image, frame.size);
        use gpui::StyledImage;
        let thumbnail = div()
            .relative()
            .w(px(nw))
            .h(px(nh))
            .overflow_hidden()
            .child(img(image).size_full().object_fit(fit).rounded(px(2.)))
            .child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(cw))
                    .h(px(ch))
                    .border_1()
                    .border_color(theme.primary)
                    .bg(theme.navigator_fill()),
            )
            .child(
                div()
                    .id("navigator-pan")
                    .absolute()
                    .inset_0()
                    .cursor_crosshair()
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
                            if e.drag(cx).0 == view.count
                                && view.zoom
                                && view.loupe.drag_navigator(e.event.position)
                            {
                                cx.notify();
                            }
                        },
                    )),
            );
        Some(
            div()
                .absolute()
                .occlude()
                .map(|d| match self.layout.navigator_corner {
                    Corner::TopLeft => d.top(px(56.)).left(px(13.)),
                    Corner::TopRight => d.top(px(12.)).right(px(13.)),
                    Corner::BottomLeft => d.bottom(px(12.)).left(px(13.)),
                    Corner::BottomRight => d.bottom(px(12.)).right(px(13.)),
                })
                .flex()
                .flex_col()
                .items_center()
                .w(px(168.))
                .p(px(5.))
                .gap(px(5.))
                .rounded(theme.radius_tokens().sm)
                .border_1()
                .border_color(theme.input)
                .bg(theme.over_photo())
                .shadow_lg()
                .child(thumbnail)
                .child(
                    row()
                        .w_full()
                        .gap(space().xs)
                        .font_family(MONO)
                        .text_size(CAPTION)
                        .text_color(theme.muted_foreground)
                        .child(icon(IconName::LocateFixed, 11.).text_color(theme.primary))
                        .child(self.zoom_label()),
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
        let marks = &self.session.marks[i];
        let tags: Vec<_> = marks
            .tags
            .iter()
            .filter(|&&id| !self.removing_tag(id, Some(path)))
            .filter_map(|&id| self.management.tag(id))
            .collect();
        let mut label = name(path);
        for tag in &tags {
            label.push('\n');
            label.push_str(&tag.path.replace('|', " › "));
        }
        let visual = row()
            .bg(cx.theme().popover)
            .rounded(cx.theme().radius)
            .w_full()
            .flex_1()
            .min_h_0()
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
                button(("strip", i), label, Command::Select(i), true)
                    .w(px(width))
                    .h(px(height - STRIP_CHROME))
                    .p(space().xxs)
                    .text_color(if selected {
                        cx.theme().foreground
                    } else {
                        cx.theme().muted_foreground
                    })
                    .aria_selected(self.grid.selected.contains(&i) || selected)
                    .border_1()
                    .border_color(cx.theme().transparent)
                    .when(!selected && self.grid.selected.contains(&i), |d| {
                        d.border_dashed().border_color(cx.theme().selection)
                    })
                    .when(selected, |d| d.border_color(cx.theme().primary))
                    .child(
                        div()
                            .size_full()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(visual)
                            .when(self.layout.grid_metadata || !tags.is_empty(), |d| {
                                d.child(
                                    row()
                                        .w_full()
                                        .overflow_hidden()
                                        .gap(px(3.))
                                        .h(gpui::rems(0.875))
                                        .flex_none()
                                        .justify_center()
                                        .when(self.layout.grid_metadata, |r| {
                                            r.child(badges(marks).flex_none())
                                        })
                                        .children(tags.iter().take(3).map(|tag| {
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .rounded(px(3.))
                                                .px(px(3.))
                                                .bg(cx.theme().selection)
                                                .text_size(CAPTION)
                                                .line_height(gpui::rems(0.875))
                                                .child(tag.name.clone())
                                        }))
                                        .when(tags.len() > 3, |r| {
                                            r.child(
                                                div()
                                                    .flex_none()
                                                    .text_size(BADGE)
                                                    .child(format!("+{}", tags.len() - 3)),
                                            )
                                        }),
                                )
                            })
                            .child(
                                div()
                                    .truncate()
                                    .flex_none()
                                    .line_height(BODY)
                                    .text_center()
                                    .text_size(CAPTION)
                                    .child(if oxy_media::video::is_video_candidate(path) {
                                        format!("▶ {}", name(path))
                                    } else {
                                        name(path)
                                    }),
                            ),
                    ),
            )
            .context_menu(self.photo_menu(i, cx))
    }

    pub(super) fn filmstrip(
        &mut self,
        width: f32,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let snapshot = self.snapshot_grid();
        let len = if snapshot {
            self.library.total
        } else {
            self.session.visible.len()
        };
        let snap = |value| f32::from(window.pixel_snap(px(value)));
        let geometry = StripGeometry {
            viewport: snap(width),
            edge: snap(thumb_width(height, self.layout.portrait)),
            gap: snap(5.),
            inset: snap(9.),
        };
        let position = if snapshot {
            self.session.selected
        } else {
            self.session.position()
        }
        .unwrap_or_default();
        let state = window.use_keyed_state(("filmstrip", self.grid.epoch), cx, |_, _| {
            Filmstrip::default()
        });
        let (scroll, cells) = state.update(cx, |strip, _| {
            let anchored = strip.anchor == Some((position, geometry));
            let before = strip.scroll.offset().x;
            let cells = strip.layout(geometry, position, len);
            let offset = strip.scroll.offset().x;
            let motion = self.grid.thumbnail_motion();
            // Recentring and clamping after deletion are not user motion.
            if !anchored || offset != before {
                *motion = Default::default();
            }
            motion.observe(
                -f32::from(offset),
                geometry.viewport,
                std::time::Instant::now(),
            );
            (strip.scroll.clone(), cells)
        });
        self.photo_viewport(cells.visible);
        self.pump(cx);
        self.summaries(cx);
        let track = div()
            .relative()
            .w(px(geometry.content_width(len)))
            .h_full()
            .children(cells.mounted.filter_map(|index| {
                let i = if snapshot {
                    self.session.loaded(index).then_some(index)?
                } else {
                    self.session.visible[index]
                };
                Some(
                    div()
                        .absolute()
                        .left(px(geometry.left(index)))
                        .top(px(STRIP_INSET))
                        .w(px(geometry.edge))
                        .child(self.film_thumbnail(i, geometry.edge, height, cx)),
                )
            }));
        let mut list = div()
            .id("film-photos")
            .size_full()
            .overflow_x_scroll()
            .overflow_y_hidden()
            .track_scroll(&scroll)
            .child(track);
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
    use super::{Filmstrip, StripGeometry, navigator_axis, thumb_width};
    use gpui::{point, px};

    const STRIP: StripGeometry = StripGeometry {
        viewport: 600.,
        edge: 129.,
        gap: 5.,
        inset: 9.,
    };

    #[test]
    fn filmstrip_prioritizes_only_intersecting_cells() {
        let cells = STRIP.cells(1349., 30);
        assert_eq!(cells.mounted, 10..16);
        assert_eq!(cells.visible, 10..15);

        let left = STRIP.left(10) + STRIP.edge;
        assert_eq!(STRIP.cells(left - 0.5, 30).visible.start, 10);
        assert_eq!(STRIP.cells(left, 30).visible.start, 11);
        assert_eq!(STRIP.cells(left + 1., 30).mounted.start, 10);
        let right = STRIP.left(15) - STRIP.viewport;
        assert_eq!(STRIP.cells(right, 30).visible.end, 15);
        assert_eq!(STRIP.cells(right + 0.5, 30).visible.end, 16);
        assert_eq!(STRIP.cells(0., 2).visible, 0..2);
        assert_eq!(STRIP.cells(0., 0).visible, 0..0);
    }

    #[test]
    fn filmstrip_keeps_manual_scroll_through_append_and_delete() {
        let mut strip = Filmstrip::default();
        assert_eq!(strip.layout(STRIP, 0, 20).mounted, 0..6);
        strip.scroll.set_offset(point(px(-1349.), px(0.)));
        for len in [20, 100_000, 99_999, 20] {
            assert_eq!(strip.layout(STRIP, 0, len).mounted, 10..16);
            assert_eq!(strip.scroll.offset().x, px(-1349.));
        }
        assert_eq!(strip.layout(STRIP, 0, 10).mounted, 5..10);
        assert_eq!(strip.scroll.offset().x, px(-753.));
        assert_eq!(strip.layout(STRIP, 0, 2).mounted, 0..2);
        assert_eq!(strip.scroll.offset().x, px(0.));
    }

    #[test]
    fn filmstrip_centers_selection_and_clamps_both_ends_of_large_folders() {
        let mut strip = Filmstrip::default();
        let len = 100_000;
        assert_eq!(strip.layout(STRIP, len - 1, len).mounted, len - 5..len);
        let range = strip.layout(STRIP, 100, len).mounted;
        assert!(range.contains(&100) && range.len() <= 7);
        let center = STRIP.left(100) + STRIP.edge / 2.;
        assert_eq!(center + f32::from(strip.scroll.offset().x), 300.);
        let resized = StripGeometry {
            viewport: 420.,
            ..STRIP
        };
        strip.layout(resized, 100, len);
        assert_eq!(center + f32::from(strip.scroll.offset().x), 210.);
        assert_eq!(strip.layout(resized, 0, len).mounted.start, 0);
        assert_eq!(strip.scroll.offset().x, px(0.));
    }

    #[test]
    fn navigator_drag_uses_the_latest_zoom_even_before_the_next_draw() {
        let size = (8000, 6000);
        let viewport = (888., 656.);
        let drag = |draw: bool| {
            let mut loupe = crate::loupe::Loupe {
                scale_size: Some(size),
                factor: 0.2,
                ..Default::default()
            };
            loupe.layer(None, size, true, viewport, 1., 0.1);
            loupe.navigator_drag = Some(point(px(80.), px(55.)));
            assert!(loupe.step(1.25, true, (0., 0.)));
            if draw {
                loupe.layer(None, size, true, viewport, 1., 0.1);
            }
            assert!(loupe.drag_navigator(point(px(68.), px(55.))));
            let offset = loupe.offset;
            loupe.reset();
            assert!(!loupe.drag_navigator(point(px(60.), px(55.))));
            assert!(loupe.navigator_drag.is_none());
            offset
        };
        let after_draw = drag(true);
        assert_eq!(after_draw, (12. / (98. / 1500.), 0.));
        assert_eq!(drag(false), after_draw);
    }

    #[test]
    fn navigator_frame_tracks_pan_and_stays_inside_the_thumbnail() {
        assert_eq!(navigator_axis(100., 400., 0., 0.05), (40., 20.));
        assert_eq!(navigator_axis(100., 400., -800., 0.05), (80., 20.));
        assert_eq!(navigator_axis(100., 400., 800., 0.05), (0., 20.));
        assert_eq!(navigator_axis(100., 400., -4800., 0.01), (92., 8.));
        assert_eq!(navigator_axis(50., 800., 0., 0.1), (0., 50.));
    }

    #[test]
    fn filmstrip_width_matches_the_desktop_orientation_and_height() {
        assert_eq!(thumb_width(116., false), 129.);
        assert_eq!(thumb_width(116., true), 70.);
        assert_eq!(thumb_width(84., false), 90.);
        assert_eq!(thumb_width(300., true), 195.);
    }
}
