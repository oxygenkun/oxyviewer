use crate::{
    Viewer,
    actions::Command,
    components::*,
    full::{Tile, Update},
    theme::*,
    workspace::name,
};
use gpui::{Context, Div, MouseButton, Pixels, Point, div, img, prelude::*, px, rgb, rgba};
use oxy_core::contracts::AssetKind;
use std::{sync::Arc, time::Instant};

#[derive(Default)]
pub struct Loupe {
    pub size: Option<(u32, u32)>,
    pub tiles: Vec<Tile>,
    pub started: Option<Instant>,
    pub done: bool,
    pub presented: bool,
    pub error: Option<String>,
    pub factor: f32,
    pub offset: (f32, f32),
    pub drag: Option<Point<Pixels>>,
    pub viewport: (f32, f32),
    pub fit: f32,
}

impl Loupe {
    fn pan(&mut self, x: f32, y: f32, dimensions: (f32, f32)) {
        let axis = |offset: f32, delta: f32, edge: f32, view: f32| {
            let max = ((edge - view) / 2.).max(0.);
            (offset + delta).clamp(-max, max)
        };
        self.offset = (
            axis(self.offset.0, x, dimensions.0, self.viewport.0),
            axis(self.offset.1, y, dimensions.1, self.viewport.1),
        );
    }

    pub fn reset(&mut self) {
        self.factor = 1.;
        self.offset = (0., 0.);
        self.drag = None;
    }
}

impl Viewer {
    pub fn reset_loupe(&mut self, cx: &mut Context<Self>) {
        for tile in self.loupe.tiles.drain(..) {
            cx.drop_image(tile.image, None);
        }
        self.loupe = Loupe {
            factor: 1.,
            ..Loupe::default()
        };
        self.zoom = false;
    }

    fn begin_full(&mut self, cx: &mut Context<Self>) {
        if self.loupe.started.is_some() || self.photo.is_none() || (self.smoke && !self.full_smoke)
        {
            return;
        }
        let id = self.count;
        if !self.smoke {
            let paths = [1, -1]
                .into_iter()
                .filter_map(|delta| self.session.neighbor(delta))
                .map(|index| self.session.path(index).to_owned())
                .collect();
            let _ = self.services.neighbors.force_send((id, paths));
        }
        let photo = self.photo.as_ref().unwrap();
        let started = Instant::now();
        self.loupe.started = Some(started);
        if matches!(
            self.session.current().and_then(AssetKind::from_path),
            Some(AssetKind::Jpeg | AssetKind::Png | AssetKind::Webp)
        ) && photo.size.0.max(photo.size.1) < 4096
        {
            self.loupe.done = true;
            self.loupe.size = Some(photo.size);
            return;
        }
        let updates = self.services.full();
        cx.spawn(async move |this, cx| {
            while let Ok(update) = updates.recv().await {
                let live = this.update(cx, |view, cx| {
                    if id != view.count {
                        return false;
                    }
                    match update {
                        Update::Begin(w, h) => view.loupe.size = Some((w, h)),
                        Update::Pixels(tile) => view.loupe.tiles.push(tile),
                        Update::Finished(result) => {
                            view.loupe.done = true;
                            if let Err(e) = result {
                                eprintln!("Full image unavailable: {e}");
                                for tile in view.loupe.tiles.drain(..) {
                                    cx.drop_image(tile.image, None);
                                }
                                view.loupe.size = None;
                                view.loupe.error = Some(e);
                            }
                        }
                    }
                    cx.notify();
                    !view.loupe.done
                });
                if !matches!(live, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn zoom_by(&mut self, ratio: f32) {
        if self.photo.is_none() {
            return;
        }
        let old = if self.zoom {
            self.loupe.factor
        } else {
            self.loupe.fit
        };
        self.loupe.factor = (old * ratio).clamp(0.02, 16.);
        self.zoom = true;
    }

    pub fn zoom_label(&self) -> String {
        if self.zoom {
            format!("{:.0}%", 100. * self.loupe.factor)
        } else {
            "Fit".into()
        }
    }

    pub fn loupe_view(
        &mut self,
        width: f32,
        height: f32,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        self.begin_full(cx);
        let show_strip = self.session.visible.len() > 1 && (!self.smoke || self.full_smoke);
        let area_h = (height - if show_strip { 78. } else { 0. }).max(1.);
        let canvas = if let Some(photo) = &self.photo {
            let (w, h) = self.loupe.size.unwrap_or(photo.size);
            let (w, h) = (w as f32, h as f32);
            self.loupe.fit = (width / w).min(area_h / h) * scale;
            let ratio = if self.zoom {
                self.loupe.factor
            } else {
                self.loupe.fit
            } / scale;
            let dims = (w * ratio, h * ratio);
            self.loupe.viewport = (width, area_h);
            self.loupe.pan(0., 0., dims);
            let x = (width - dims.0) * 0.5 + self.loupe.offset.0;
            let y = (area_h - dims.1) * 0.5 + self.loupe.offset.1;
            let base = img(Arc::clone(&photo.image))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(dims.0))
                .h(px(dims.1));
            let tiles = self.loupe.tiles.iter().filter_map(|tile| {
                let (tx, ty) = (x + tile.x as f32 * ratio, y + tile.y as f32 * ratio);
                let (r, b) = (
                    x + (tile.x + tile.w) as f32 * ratio,
                    y + (tile.y + tile.h) as f32 * ratio,
                );
                if r <= 0. || b <= 0. || tx >= width || ty >= area_h {
                    return None;
                }
                Some(
                    img(Arc::clone(&tile.image))
                        .absolute()
                        .left(px(tx))
                        .top(px(ty))
                        .w(px(r - tx))
                        .h(px(b - ty)),
                )
            });
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .child(base)
                .children(tiles)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, event: &gpui::MouseDownEvent, window, cx| {
                        view.finding = false;
                        window.focus(&view.focus, cx);
                        if event.click_count == 2 {
                            view.run(&Command::Zoom, window, cx);
                        } else {
                            view.loupe.drag = Some(event.position);
                        }
                    }),
                )
                .on_mouse_move(
                    cx.listener(move |view, event: &gpui::MouseMoveEvent, _, cx| {
                        if !event.dragging() {
                            view.loupe.drag = None;
                            return;
                        }
                        if let Some(last) = view.loupe.drag {
                            let delta = event.position - last;
                            view.loupe.pan(delta.x.into(), delta.y.into(), dims);
                            view.loupe.drag = Some(event.position);
                            cx.notify();
                        }
                    }),
                )
                .on_scroll(cx.listener(move |view, e: &gpui::ScrollEvent, _, cx| {
                    let delta = e.delta.pixel_delta(px(20.));
                    if e.modifiers.control
                        || e.modifiers.platform
                        || matches!(e.delta, gpui::ScrollDelta::Lines(_))
                    {
                        view.zoom_by((f32::from(delta.y) * 0.005).exp());
                    } else {
                        view.loupe.pan(delta.x.into(), delta.y.into(), dims);
                    }
                    cx.notify();
                }))
                .on_pinch(cx.listener(|view, e: &gpui::PinchEvent, _, cx| {
                    view.zoom_by(1. + e.delta);
                    cx.notify();
                }))
        } else if let Some(Some(thumbnail)) = self
            .session
            .selected
            .and_then(|index| self.grid.images.get(&index))
            && self.error.is_none()
        {
            use gpui::StyledImage;
            div().flex_1().min_h_0().child(
                img(Arc::clone(thumbnail))
                    .size_full()
                    .object_fit(gpui::ObjectFit::Contain),
            )
        } else {
            self.empty_canvas()
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(canvas)
            .when(show_strip, |d| d.child(self.filmstrip(width, cx)))
    }

    fn filmstrip(&mut self, width: f32, cx: &mut Context<Self>) -> Div {
        let count = ((width - 76.) / 84.).floor().max(1.) as usize;
        let len = self.session.visible.len();
        let start = self
            .session
            .position()
            .unwrap_or_default()
            .saturating_sub(count / 2)
            .min(len.saturating_sub(count));
        let end = (start + count).min(len);
        self.grid.visible = start..end;
        self.pump(cx);
        row()
            .w_full()
            .justify_center()
            .h(px(78.))
            .flex_none()
            .bg(rgb(PANEL))
            .child(
                button(
                    "film-prev",
                    "Previous",
                    Command::Previous,
                    self.session.neighbor(-1).is_some(),
                )
                .child(icon(LEFT, 15.)),
            )
            .children(self.session.visible[start..end].iter().map(|&i| {
                let path = self.session.path(i);
                let selected = self.session.selected == Some(i);
                button(("strip", i), name(path), Command::Select(i), true)
                    .w(px(78.))
                    .h(px(62.))
                    .p_1()
                    .bg(rgb(CANVAS))
                    .when(selected, |d| d.border_color(rgb(ACCENT)))
                    .when_some(
                        self.grid.images.get(&i).and_then(Option::as_ref),
                        |d, image| {
                            use gpui::StyledImage;
                            d.child(
                                img(Arc::clone(image))
                                    .size_full()
                                    .object_fit(gpui::ObjectFit::Contain),
                            )
                        },
                    )
                    .when(!self.grid.images.contains_key(&i), |d| {
                        d.child(icon(PHOTO, 16.).text_color(rgba(0xffffff77)))
                    })
            }))
            .child(
                button(
                    "film-next",
                    "Next",
                    Command::Next,
                    self.session.neighbor(1).is_some(),
                )
                .child(icon(RIGHT, 15.)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drag_is_clamped_to_displayed_pixels() {
        let mut state = Loupe {
            viewport: (600., 400.),
            ..Default::default()
        };
        state.pan(500., -700., (1200., 600.));
        assert_eq!(state.offset, (300., -100.));
        state.pan(0., 0., (500., 300.));
        assert_eq!(state.offset, (0., 0.));
    }
}
