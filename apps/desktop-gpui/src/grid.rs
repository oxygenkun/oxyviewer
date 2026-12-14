//! Only visible rows own elements. Completed thumbnails live with the directory.
use crate::{Viewer, actions::Command, components::*, theme::*, workspace::name};
use gpui::{
    Context, Div, ObjectFit, RenderImage, ScrollStrategy, StyledImage, UniformListScrollHandle,
    div, img, prelude::*, px, rgb, rgba, uniform_list,
};
use oxy_core::{
    OxyApp,
    contracts::{PreviewPriority, RenderLevel},
    resources::service::PreviewInput,
};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    sync::Arc,
};

#[derive(Default)]
pub struct Grid {
    pub shown: bool,
    pub columns: usize,
    pub size: usize,
    pub scroll: UniformListScrollHandle,
    pub selected: HashSet<usize>,
    pub anchor: Option<usize>,
    pub epoch: usize,
    pub images: HashMap<usize, Option<Arc<RenderImage>>>,
    pub pending: HashMap<usize, String>,
    pub visible: Range<usize>,
    pub warm: usize,
    pub requests: usize,
    pub max_rows: usize,
}

impl Grid {
    pub fn row(&self, position: usize) -> usize {
        position / self.columns.max(1)
    }
    pub fn reveal(&self, pos: usize) {
        self.scroll
            .scroll_to_item(self.row(pos), ScrollStrategy::Center);
    }
    pub fn select(&mut self, visible: &[usize], index: usize, extend: bool, toggle: bool) {
        if !toggle {
            self.selected.clear();
        }
        if extend
            && let Some(anchor) = self.anchor
            && let (Ok(a), Ok(b)) = (
                visible.binary_search(&anchor),
                visible.binary_search(&index),
            )
        {
            self.selected.extend(&visible[a.min(b)..=a.max(b)]);
        } else {
            self.anchor = Some(index);
            if !self.selected.insert(index) && toggle {
                self.selected.remove(&index);
            }
        }
    }
    fn next(&mut self, visible: &[usize], len: usize) -> Option<(usize, PreviewPriority)> {
        let missing = |i: &usize| !self.images.contains_key(i) && !self.pending.contains_key(i);
        if let Some(index) = visible
            [self.visible.start.min(visible.len())..self.visible.end.min(visible.len())]
            .iter()
            .copied()
            .find(missing)
        {
            return Some((index, PreviewPriority::Visible));
        }
        while self.warm < len {
            let i = self.warm;
            self.warm += 1;
            if missing(&i) {
                return Some((i, PreviewPriority::Preload));
            }
        }
        None
    }
}

pub fn thumbnail(
    app: &OxyApp,
    path: PathBuf,
    request_id: String,
    priority: PreviewPriority,
) -> Result<Arc<RenderImage>, String> {
    let input = app.resource_service.prepare_preview(PreviewInput {
        path,
        request_id,
        level: RenderLevel::Thumbnail,
        priority,
        rank: 0,
        cross_folder: false,
    })?;
    let result = app
        .resource_service
        .resolve_preview(input)?
        .result
        .ok_or("No thumbnail")?;
    let key = result
        .resource
        .ok_or("Missing thumbnail resource")?
        .resource_id;
    let registry = &app.media_resources;
    let lease = registry.resolve(&key);
    registry.release(&key);
    let bytes = registry
        .materialize(&lease.ok_or("Expired thumbnail")?)
        .map_err(|e| e.to_string())?;
    let pixels = oxy_media::preview_pixels(&bytes, result.geometry).map_err(|e| e.to_string())?;
    Ok(crate::preview::drawable(pixels))
}

impl Viewer {
    pub fn clear_folder(&mut self, cx: &mut Context<Self>) {
        for (index, id) in self.grid.pending.drain() {
            self.services.core.resource_service.cancel_preview(
                self.session.path(index).to_owned(),
                RenderLevel::Thumbnail,
                &id,
            );
        }
        for image in self.grid.images.drain().filter_map(|(_, image)| image) {
            cx.drop_image(image, None);
        }
        self.grid = Grid {
            shown: true,
            epoch: self.grid.epoch + 1,
            size: self.grid.size,
            ..Default::default()
        };
        self.count += 1;
        self.reset_loupe(cx);
        self.services.cancel();
        if let Some(old) = self.photo.take() {
            cx.drop_image(old.image, None);
        }
        self.session = Default::default();
        self.management.reset();
        self.error = None;
        self.details = None;
        self.metadata = None;
        self.measure = None;
        self.scroll = UniformListScrollHandle::new();
    }

    pub fn pump(&mut self, cx: &mut Context<Self>) {
        while self.grid.pending.len() < 4 {
            let Some((index, priority)) = self.grid.next(&self.session.visible, self.session.len())
            else {
                break;
            };
            let epoch = self.grid.epoch;
            self.grid.requests += 1;
            let id = format!("grid-{epoch}-{}", self.grid.requests);
            self.grid.pending.insert(index, id.clone());
            let path = self.session.path(index).to_owned();
            let app = Arc::clone(&self.services.core);
            let (tx, rx) = async_channel::bounded(1);
            if let Err(error) =
                self.services
                    .core
                    .runtime
                    .spawn_named("gpui-thumbnail".into(), move || {
                        let _ = tx.try_send(thumbnail(&app, path, id, priority));
                    })
            {
                self.grid.pending.remove(&index);
                self.library.notice = Some(error.to_string());
                break;
            }
            cx.spawn(async move |this, cx| {
                let result = rx.recv().await;
                let _ = this.update(cx, |view, cx| {
                    if view.grid.epoch != epoch {
                        return;
                    }
                    view.grid.pending.remove(&index);
                    view.grid
                        .images
                        .insert(index, result.ok().and_then(Result::ok));
                    view.pump(cx);
                    if view
                        .session
                        .visible
                        .binary_search(&index)
                        .is_ok_and(|i| view.grid.visible.contains(&i))
                    {
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    pub fn grid_view(&mut self, width: f32, cx: &mut Context<Self>) -> Div {
        let edge = [112., 152., 200., 260.][self.grid.size];
        let cols = ((width - 16.) / edge).floor().max(1.) as usize;
        if self.grid.columns != cols {
            self.grid.columns = cols;
            if let Some(pos) = self.session.position() {
                self.grid.reveal(pos);
            }
        }
        let rows = self.session.visible.len().div_ceil(cols);
        let w = (width - 16.) / cols as f32;
        let h = (w * 0.76).min(235.);
        let mut area = div().flex_1().min_h_0().px_2().py_1().bg(rgb(CANVAS));
        if rows == 0 {
            return area
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(MUTED))
                .child("No matching photos");
        }
        area = area.child(
            uniform_list(
                "photo-grid",
                rows,
                cx.processor(move |view, range: Range<usize>, _, cx| {
                    view.grid.visible =
                        range.start * cols..(range.end * cols).min(view.session.visible.len());
                    view.grid.max_rows = view.grid.max_rows.max(range.len());
                    view.pump(cx);
                    range
                        .map(|r| {
                            let start = r * cols;
                            div().flex().h(px(h + 36.)).children(
                                view.session.visible
                                    [start..(start + cols).min(view.session.visible.len())]
                                    .iter()
                                    .map(|&index| view.tile(index, w, h, cx)),
                            )
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.grid.scroll)
            .size_full(),
        );
        area
    }

    fn tile(
        &self,
        index: usize,
        w: f32,
        h: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let path = self.session.path(index);
        let file = name(path);
        let kind = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_uppercase();
        let selected = self.grid.selected.contains(&index);
        let tile = div()
            .id(("tile", index))
            .role(gpui::Role::Button)
            .aria_label(file.clone())
            .aria_selected(selected)
            .w(px(w))
            .h(px(h + 36.))
            .p_1()
            .cursor_pointer()
            .on_click(
                cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
                    let modifiers = event.modifiers();
                    view.grid.select(
                        &view.session.visible,
                        index,
                        modifiers.shift,
                        modifiers.secondary(cx),
                    );
                    view.grid.shown = event.click_count() < 2;
                    view.finding = false;
                    window.focus(&view.focus, cx);
                    view.load(index, cx);
                }),
            );
        let content = div()
            .rounded(px(6.))
            .p_1()
            .border_1()
            .border_color(if selected { rgb(ACCENT) } else { rgba(0) })
            .bg(if selected {
                rgba(0xd6ff581b)
            } else {
                rgb(CANVAS)
            })
            .hover(|s| s.bg(rgba(HOVER)));
        let picture = row()
            .relative()
            .justify_center()
            .w_full()
            .h(px(h))
            .overflow_hidden()
            .bg(rgb(PANEL))
            .rounded(px(4.));
        let picture = match self.grid.images.get(&index) {
            Some(Some(image)) => picture.child(
                img(Arc::clone(image))
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            ),
            Some(None) => picture.child("Unavailable"),
            None => picture.child(icon(PHOTO, 18.).text_color(rgb(MUTED))),
        };
        let marks = &self.session.marks[index];
        let rating = marks.rating;
        tile.child(
            content
                .child(
                    picture.child(
                        div()
                            .absolute()
                            .top_1()
                            .left_1()
                            .bg(rgba(0x131315cc))
                            .px_1()
                            .text_size(px(10.))
                            .rounded(px(3.))
                            .child(kind),
                    ),
                )
                .child(
                    row()
                        .h(px(20.))
                        .child(div().truncate().flex_1().text_size(px(11.)).child(file))
                        .when_some(marks.pick, |d, p| {
                            d.child(match p {
                                oxy_core::contracts::PickLabel::Accepted => "✓",
                                oxy_core::contracts::PickLabel::Pending => "?",
                                oxy_core::contracts::PickLabel::Rejected => "×",
                            })
                        })
                        .when(rating > 0, |d| {
                            d.child(div().text_color(rgb(ACCENT)).child(format!("★{rating}")))
                        }),
                ),
        )
    }

    pub fn grid_controls(&self) -> Div {
        row()
            .child(
                button(
                    "smaller",
                    "Smaller thumbnails",
                    Command::Size(-1),
                    self.grid.size > 0,
                )
                .child("−"),
            )
            .child(
                button(
                    "larger",
                    "Larger thumbnails",
                    Command::Size(1),
                    self.grid.size < 3,
                )
                .child("+"),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn viewport_precedes_background_and_range_uses_filtered_order() {
        let mut grid = Grid {
            visible: 2..4,
            ..Grid::default()
        };
        let visible = [0, 2, 4, 8];
        assert_eq!(grid.next(&visible, 10), Some((4, PreviewPriority::Visible)));
        grid.images.insert(4, None);
        assert_eq!(grid.next(&visible, 10).unwrap().0, 8);
        grid.select(&visible, 2, false, false);
        grid.select(&visible, 8, true, false);
        assert_eq!(grid.selected, HashSet::from([2, 4, 8]));
        grid.select(&visible, 4, false, true);
        assert_eq!(grid.selected, HashSet::from([2, 8]));
    }
}
