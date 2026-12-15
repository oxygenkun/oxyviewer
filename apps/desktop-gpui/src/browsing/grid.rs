//! Only visible rows own elements. Completed thumbnails live with the directory.
use crate::{Viewer, shell::actions::Command, ui::components::*, ui::theme::*, workspace::name};
use gpui::{
    Context, Div, ObjectFit, RenderImage, ScrollStrategy, StyledImage, UniformListScrollHandle,
    div, img, prelude::*, px, uniform_list,
};
use gpui_kit::component::menu::ContextMenuExt;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{
    ActiveTheme, Selectable, Theme,
    button::{ButtonCustomVariant, ButtonGroup, ButtonVariants},
    empty::Empty,
    spinner::Spinner,
};
use oxy_core::{
    OxyApp,
    contracts::{PreviewPriority, RenderLevel, SchedulePlacement, TagBrowseFolder},
    resources::service::PreviewInput,
};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    sync::Arc,
};

const THUMBNAIL_LIMIT: usize = 4;
const SELECTION_SCOPE: &str = "gpui-selected-thumbnail";

#[derive(Default)]
pub struct Grid {
    pub drag: crate::shell::drag::Prepared,
    pub shown: bool,
    pub deferred_preview: Option<crate::app::services::Request>,
    pub columns: usize,
    // Folder cards occupy grid slots only. Photo indices stay valid in the filmstrip,
    // inspector, thumbnail queue and selection even when the first row is mixed.
    pub folders: Vec<TagBrowseFolder>,
    pub focused_folder: Option<usize>,
    pub size: usize,
    pub scroll: UniformListScrollHandle,
    pub selected: HashSet<usize>,
    pub order: Vec<usize>,
    pub summary: std::cell::RefCell<crate::browsing::selection::Summary>,
    pub migrated: crate::browsing::library::Selection,
    pub anchor: Option<usize>,
    pub epoch: usize,
    pub images: HashMap<usize, Option<Arc<RenderImage>>>,
    pub pending: HashMap<usize, String>,
    pub foreground: Option<usize>,
    pub retiring: Option<usize>,
    pub visible: Range<usize>,
    pub warm: usize,
    pub requests: usize,
    pub max_rows: usize,
}

impl Grid {
    pub fn target_count(&self, session: &crate::workspace::Session) -> usize {
        if !self.shown {
            return usize::from(session.current().is_some());
        }
        if !session.filtered() {
            return self.selected.len();
        }
        self.selected
            .iter()
            .filter(|i| session.visible.binary_search(i).is_ok())
            .count()
    }

    // Stable display order. A filter can hide an old selection while summaries arrive.
    pub fn targets(&self, session: &crate::workspace::Session) -> Vec<PathBuf> {
        if !self.shown {
            return session
                .current()
                .map(ToOwned::to_owned)
                .into_iter()
                .collect();
        }
        let mut ids: Vec<_> = self
            .selected
            .iter()
            .copied()
            .filter(|i| session.visible.binary_search(i).is_ok())
            .collect();
        ids.sort_unstable();
        ids.into_iter()
            .map(|i| session.path(i).to_owned())
            .collect()
    }

    fn visible_photos(&self, rows: Range<usize>, photos: usize) -> Range<usize> {
        let start = |row: usize| {
            (row * self.columns)
                .saturating_sub(self.folders.len())
                .min(photos)
        };
        start(rows.start)..start(rows.end)
    }

    pub fn reveal_slot(&self, slot: usize) {
        self.scroll
            .scroll_to_item(slot / self.columns.max(1), ScrollStrategy::Center);
    }

    pub fn reveal(&self, pos: usize) {
        self.reveal_slot(self.folders.len() + pos);
    }
    pub fn select(&mut self, visible: &[usize], index: usize, extend: bool, toggle: bool) {
        self.focused_folder = None;
        self.summary.take();
        self.migrated = Default::default();
        if !toggle {
            self.selected.clear();
            self.order.clear();
        }
        if extend
            && let Some(anchor) = self.anchor
            && let (Ok(a), Ok(b)) = (
                visible.binary_search(&anchor),
                visible.binary_search(&index),
            )
        {
            for &i in &visible[a.min(b)..=a.max(b)] {
                if self.selected.insert(i) {
                    self.order.push(i);
                }
            }
        } else if extend {
            self.selected.clear();
            self.selected.insert(index);
            self.order = vec![index];
        } else if self.selected.insert(index) {
            self.order.push(index);
        } else if toggle {
            self.selected.remove(&index);
            self.order.retain(|i| *i != index);
        }
        self.anchor = if self.selected.contains(&index) {
            Some(index)
        } else {
            self.order
                .iter()
                .rev()
                .copied()
                .find(|i| visible.binary_search(i).is_ok())
        };
    }

    fn order_for_thumbnails<'a>(&self, session: &'a crate::workspace::Session) -> &'a [usize] {
        if self.shown {
            session.tiles()
        } else {
            &session.visible
        }
    }

    // Keep the retiring request in the budget until its worker returns, even
    // when cancellation races a blocking source read or pixel conversion.
    fn make_room(&mut self, index: usize, order: &[usize]) -> Option<usize> {
        if self.pending.len() < THUMBNAIL_LIMIT
            || self.pending.contains_key(&index)
            || self.retiring.is_some()
        {
            return None;
        }
        let displaced = self.pending.keys().copied().max_by_key(|i| {
            let on_screen = order
                .binary_search(i)
                .is_ok_and(|pos| self.visible.contains(&pos));
            (!on_screen, i.abs_diff(index))
        })?;
        self.retiring = Some(displaced);
        Some(displaced)
    }

    fn finish(&mut self, index: usize, image: Option<Arc<RenderImage>>) {
        self.pending.remove(&index);
        if self.retiring == Some(index) {
            self.retiring = None;
            if image.is_none() {
                // Warming may already have skipped this index while it was pending.
                self.warm = self.warm.min(index);
                return;
            }
        }
        self.images.insert(index, image);
    }

    fn next(&mut self, visible: &[usize], len: usize) -> Option<(usize, PreviewPriority)> {
        let missing = |i: &usize| !self.images.contains_key(i) && !self.pending.contains_key(i);
        if let Some(index) = self.foreground.filter(missing) {
            // The selection scope raises this to Loupe in Core. Use Visible as
            // the fallback so switching away also demotes a queued request.
            return Some((index, PreviewPriority::Visible));
        }
        if let Some(index) = visible
            [self.visible.start.min(visible.len())..self.visible.end.min(visible.len())]
            .iter()
            .copied()
            .find(missing)
        {
            return Some((index, PreviewPriority::Visible));
        }
        // Warm one row on either side before continuing through the folder.
        let start = self.visible.start.min(visible.len());
        let end = self.visible.end.min(visible.len());
        let margin = if self.shown { self.columns.max(1) } else { 2 };
        if start < end
            && let Some(index) = visible[end..(end + margin).min(visible.len())]
                .iter()
                .chain(visible[start.saturating_sub(margin)..start].iter().rev())
                .copied()
                .find(missing)
        {
            return Some((index, PreviewPriority::Nearby));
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
    Ok(crate::app::preview::drawable(pixels))
}

impl Viewer {
    pub fn clear_folder(&mut self, cx: &mut Context<Self>) {
        self.services.core.tag_scan.stop_warming();
        self.release_thumbnail_focus();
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
        let hidden = std::mem::take(&mut self.session.hidden);
        let enabled = self.session.bursts.enabled;
        self.session = Default::default();
        self.session.hidden = hidden;
        self.session.bursts.enabled = enabled;
        self.management.reset();
        self.clear_selection(cx);
        self.scroll = UniformListScrollHandle::new();
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.management.picker = None;
        self.management.tag_hint = None;
        self.release_thumbnail_focus();
        self.session.selected = None;
        self.backward = false;
        self.grid.deferred_preview = None;
        self.management.details_task = None;
        self.grid.focused_folder = None;
        self.grid.selected.clear();
        self.grid.order.clear();
        self.grid.anchor = None;
        self.grid.summary.take();
        self.grid.shown = true;
        self.count += 1;
        self.reset_loupe(cx);
        self.services.cancel();
        if let Some(old) = self.photo.take() {
            cx.drop_image(old.image, None);
        }

        self.error = None;
        self.details = None;
        self.metadata = None;
        self.measure = None;
        cx.notify();
    }

    fn release_thumbnail_focus(&mut self) {
        if let Some(index) = self.grid.foreground.take() {
            self.services.core.resource_service.release_schedule(
                SELECTION_SCOPE,
                self.grid.epoch as u64,
                self.session.path(index).to_owned(),
                RenderLevel::Thumbnail,
            );
        }
    }

    pub(crate) fn focus_thumbnail(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.grid.foreground == Some(index) {
            return;
        }
        self.release_thumbnail_focus();
        if self.grid.images.contains_key(&index)
            || (!self.grid.shown && self.session.visible.len() <= 1)
        {
            return;
        }
        self.grid.foreground = Some(index);
        let service = &self.services.core.resource_service;
        // Also promote a request already waiting in Core without resubmitting it.
        service.upsert_schedule(
            SELECTION_SCOPE.into(),
            self.grid.epoch as u64,
            self.session.path(index).to_owned(),
            RenderLevel::Thumbnail,
            PreviewPriority::Loupe,
            SchedulePlacement::Front,
        );
        let order = self.grid.order_for_thumbnails(&self.session);
        if let Some(old) = self.grid.make_room(index, order) {
            service.cancel_preview(
                self.session.path(old).to_owned(),
                RenderLevel::Thumbnail,
                &self.grid.pending[&old],
            );
        }
        // The list still describes the previous viewport until the next layout.
        if self.grid.pending.len() < THUMBNAIL_LIMIT && !self.grid.pending.contains_key(&index) {
            self.start_thumbnail(index, PreviewPriority::Visible, cx);
        }
    }

    pub fn pump(&mut self, cx: &mut Context<Self>) {
        while self.grid.pending.len() < THUMBNAIL_LIMIT {
            let Some((index, priority)) = self.grid.next(
                self.grid.order_for_thumbnails(&self.session),
                self.session.len(),
            ) else {
                break;
            };
            if !self.start_thumbnail(index, priority, cx) {
                break;
            }
        }
    }

    fn start_thumbnail(
        &mut self,
        index: usize,
        priority: PreviewPriority,
        cx: &mut Context<Self>,
    ) -> bool {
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
            if self.grid.foreground == Some(index) {
                self.release_thumbnail_focus();
            }
            self.library.notice = Some(error.to_string());
            return false;
        }
        cx.spawn(async move |this, cx| {
            let result = rx.recv().await;
            let _ = this.update(cx, |view, cx| {
                if view.grid.epoch != epoch {
                    return;
                }
                view.grid.finish(index, result.ok().and_then(Result::ok));
                let focused = view.grid.foreground == Some(index);
                if focused && view.grid.images.contains_key(&index) {
                    view.release_thumbnail_focus();
                }
                view.pump(cx);
                if focused
                    || view
                        .grid
                        .order_for_thumbnails(&view.session)
                        .binary_search(&index)
                        .is_ok_and(|i| view.grid.visible.contains(&i))
                {
                    cx.notify();
                }
            });
        })
        .detach();
        true
    }

    pub fn grid_view(&mut self, width: f32, cx: &mut Context<Self>) -> Div {
        let (cols, h) = geometry(width, self.grid.size, self.layout.portrait);
        if self.grid.columns != cols {
            self.grid.columns = cols;
            if let Some(pos) = self.session.tile_position() {
                self.grid.reveal(pos);
            }
        }
        let rows = (self.grid.folders.len() + self.session.tiles().len()).div_ceil(cols);
        let w = (width - 16.) / cols as f32;
        let mut area = div()
            .flex_1()
            .min_h_0()
            .px(px(8.))
            .bg(cx.theme().background);
        if rows == 0
            && self.session.len() == 0
            && self.library.directory.is_none()
            && !self.catalog.active
        {
            return self.empty_canvas(cx.theme());
        }
        if rows == 0 {
            if let Some(error) = self.catalog.error() {
                return area.flex().child(
                    Empty::new().child(error.to_owned()).child(
                        button(
                            "retry-tag-query",
                            self.layout.text("Retry"),
                            Command::Catalog(super::catalog::Browse::Reload),
                            true,
                        )
                        .child(self.layout.text("Retry")),
                    ),
                );
            }
            let loading = self.library.busy || self.catalog.loading();
            let message = self.layout.text(if self.catalog.loading() {
                "Reading index…"
            } else if self.library.busy {
                "Reading folder…"
            } else if self.session.len() == 0 && !self.catalog.active {
                "No photos in this folder"
            } else if self.catalog.active {
                "No matching photos here"
            } else {
                "No matching photos"
            });
            return area.flex().child(
                Empty::new()
                    .when(loading, |d| d.child(Spinner::new()))
                    .child(message),
            );
        }
        area = area.child(
            uniform_list(
                "photo-grid",
                rows,
                cx.processor(move |view, range: Range<usize>, _, cx| {
                    if range.end + 1 >= rows && view.catalog.request_next_page() {
                        cx.notify();
                    }
                    let folders = view.grid.folders.len();
                    let photos = view.session.tiles();
                    let slots = folders + photos.len();
                    view.grid.visible = view.grid.visible_photos(range.clone(), photos.len());
                    view.grid.max_rows = view.grid.max_rows.max(range.len());
                    view.pump(cx);
                    view.summaries(cx);
                    range
                        .map(|r| {
                            let start = r * cols;
                            div().flex().h(px(h + 60.)).children(
                                (start..(start + cols).min(slots)).map(|slot| {
                                    if slot < folders {
                                        view.folder_tile(slot, w, h, cx).into_any_element()
                                    } else {
                                        view.tile(view.session.tiles()[slot - folders], w, h, cx)
                                            .into_any_element()
                                    }
                                }),
                            )
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .track_scroll(&self.grid.scroll)
            .size_full(),
        );
        area.vertical_scrollbar(&self.grid.scroll)
    }

    fn folder_tile(
        &self,
        index: usize,
        w: f32,
        h: f32,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        use super::catalog::Browse;
        let folder = &self.grid.folders[index];
        let selected = self.grid.focused_folder == Some(index);
        let path = folder.path.clone();
        let viewer = cx.weak_entity();
        let locate = self.layout.text("Locate in folder");
        let count = match (self.layout.chinese, folder.count) {
            (true, n) => format!("{n} 张匹配照片"),
            (false, 1) => "1 matching photo".into(),
            (_, n) => format!("{n} matching photos"),
        };
        let label = format!("{} · {count}", folder.path.display());
        let theme = cx.theme();
        div()
            .w(px(w))
            .h(px(h + 60.))
            .px(px(4.))
            .pt(px(10.))
            .child(
                button(
                    gpui::SharedString::from(format!("tag-folder:{}", folder.path.display())),
                    label,
                    Command::Catalog(Browse::Folder(index)),
                    !self.catalog.loading(),
                )
                .w_full()
                .h_full()
                .overflow_hidden()
                .aria_selected(selected)
                .toggled(selected)
                .custom(
                    ButtonCustomVariant::new(cx)
                        .hover(if selected {
                            theme.selection_fill()
                        } else {
                            theme.group_box
                        })
                        .active(if selected {
                            theme.selection_fill()
                        } else {
                            theme.group_box
                        }),
                )
                .border_1()
                .border_color(if selected {
                    theme.primary
                } else {
                    theme.transparent
                })
                .when(selected, |b| b.bg(theme.selection_fill()))
                .on_click(move |event, window, cx| {
                    let action = if event.is_keyboard() || event.click_count() >= 2 {
                        Browse::Folder(index)
                    } else {
                        Browse::FocusFolder(index)
                    };
                    window.dispatch_action(Box::new(Command::Catalog(action)), cx);
                })
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .p_1()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .h(px(h - 30.))
                                .rounded(theme.radius)
                                .bg(theme.secondary)
                                .child(
                                    icon(gpui_kit::assets::IconName::Folder, 36.)
                                        .text_color(theme.muted_foreground),
                                ),
                        )
                        .child(
                            div()
                                .truncate()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_size(BODY)
                                .child(folder.name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(CAPTION)
                                .text_color(theme.muted_foreground)
                                .child(folder.relative_path.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(CAPTION)
                                .text_color(theme.muted_foreground)
                                .child(count),
                        ),
                ),
            )
            .context_menu(move |menu, window, _| {
                let path = path.clone();
                let viewer = viewer.clone();
                file_menu(menu, window).item(
                    file_menu_item(gpui_kit::assets::IconName::LocateFixed, locate).on_click(
                        move |_, window, cx| {
                            let _ = viewer.update(cx, |v, cx| {
                                if let Some(i) = v.grid.folders.iter().position(|f| f.path == path)
                                {
                                    v.run(&Command::Catalog(Browse::LocateFolder(i)), window, cx);
                                }
                            });
                        },
                    ),
                )
            })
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
        let viewer = cx.entity().downgrade();
        let caption = file.clone();
        let tile = div()
            .id(("tile", index))
            .role(gpui::Role::Button)
            .aria_label(file.clone())
            .aria_selected(selected)
            .w(px(w))
            .h(px(h + 60.))
            .px(px(4.))
            .pt(px(10.))
            .cursor_pointer()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |view, _, _, cx| view.prepare_drag(index, cx)),
            )
            .on_drag(index, move |_, _, _, cx| {
                cx.new(|_| crate::shell::drag::Badge(caption.clone()))
            })
            .external_drag_payload(move |i: &usize, _, cx| {
                viewer.upgrade()?.read(cx).drag_payload(*i)
            })
            .on_click(
                cx.listener(move |view, event: &gpui::ClickEvent, window, cx| {
                    if !view.can_load() || view.management.draft.is_some() {
                        return;
                    }
                    let modifiers = event.modifiers();
                    let opened = view.session.bursts.opened_on_click.take();
                    if let Some((first, _, false)) = view.session.bursts.group(index) {
                        view.session.bursts.toggle(first, &view.session.visible);
                        view.session.bursts.opened_on_click = Some(index);
                    }
                    view.grid.select(
                        view.session.tiles(),
                        index,
                        modifiers.shift,
                        modifiers.secondary(cx),
                    );
                    view.grid.shown = event.click_count() < 2 || opened == Some(index);
                    view.finding = false;
                    window.focus(&view.focus, cx);
                    if let Some(next) = view.grid.anchor {
                        if !view.grid.shown
                            && view.session.selected == Some(next)
                            && let Some(request) = view.grid.deferred_preview.take()
                        {
                            view.request_preview(request, cx);
                            cx.notify();
                        } else {
                            view.load(next, cx);
                        }
                    } else {
                        view.clear_selection(cx);
                    }
                }),
            );
        let (gap, name_height, meta_height) =
            caption_layout(self.layout.font_percent, self.layout.grid_metadata);
        let content = div()
            .rounded(cx.theme().radius_lg)
            .h_full()
            .p(px(4.))
            .border_1()
            .border_color(if !selected {
                cx.theme().transparent
            } else if self.session.selected == Some(index) {
                cx.theme().primary
            } else {
                cx.theme().selection
            })
            .when(selected && self.session.selected != Some(index), |d| {
                d.border_dashed()
            })
            .bg(if selected {
                cx.theme().selection_fill()
            } else {
                cx.theme().background
            })
            .when(!selected, |d| d.hover(|s| s.bg(cx.theme().group_box)));
        let picture = row()
            .relative()
            .justify_center()
            .w_full()
            .h(px(h))
            .overflow_hidden()
            .bg(photo_matte())
            .rounded(cx.theme().radius);
        let picture = match self.grid.images.get(&index) {
            Some(Some(image)) => picture.child(
                img(Arc::clone(image))
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            ),
            Some(None) => picture.child(self.layout.text("Thumbnail unavailable")),
            None => picture.child(icon(PHOTO, 18.).text_color(cx.theme().muted_foreground)),
        };
        let picture = picture.when_some(
            self.session.bursts.group(index),
            |picture, (first, count, expanded)| {
                let label = self.layout.text(if expanded {
                    "Collapse burst"
                } else {
                    "Expand burst"
                });
                let text = if expanded {
                    self.layout.text("Collapse").to_owned()
                } else {
                    format!("×{count}")
                };
                picture.child(
                    button(
                        gpui::SharedString::from(format!("burst:{}", path.display())),
                        label,
                        Command::Burst(first),
                        true,
                    )
                    .absolute()
                    .right_1()
                    .top_1()
                    .px_1()
                    .bg(cx.theme().over_photo())
                    .child(text)
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        window.dispatch_action(Box::new(Command::Burst(first)), cx);
                    }),
                )
            },
        );
        let marks = &self.session.marks[index];

        tile.child(
            content
                .child(picture.when(
                    oxy_core::contracts::AssetKind::from_path(path)
                        == Some(oxy_core::contracts::AssetKind::Raw),
                    |picture| {
                        picture.child(
                            div()
                                .absolute()
                                .top_1()
                                .left_1()
                                .bg(cx.theme().over_photo())
                                .px_1()
                                .text_size(BADGE)
                                .rounded(cx.theme().radius_tokens().sm)
                                .child("RAW"),
                        )
                    },
                ))
                .child(
                    div()
                        .mt(px(gap))
                        .mb(px(2.))
                        .line_height(px(name_height))
                        .mx(px(2.))
                        .truncate()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_size(CAPTION)
                        .child(file),
                )
                .when(self.layout.grid_metadata, |d| {
                    d.child(
                        row()
                            .mx(px(2.))
                            .gap(px(5.))
                            .line_height(px(meta_height))
                            .text_size(CAPTION)
                            .text_color(cx.theme().muted_foreground)
                            .font_family(MONO)
                            .child(kind)
                            .child(badges(marks)),
                    )
                }),
        )
        .context_menu(self.photo_menu(index, cx))
    }

    pub fn grid_controls(&self, theme: &Theme) -> Div {
        use gpui_kit::assets::IconName;
        row()
            .flex_none()
            .gap(px(1.))
            .when(self.grid.shown && self.session.len() > 0, |d| {
                d.child(
                    button(
                        "smaller",
                        self.layout.text("Smaller thumbnails"),
                        Command::Size(-1),
                        self.grid.size > 0,
                    )
                    .min_w(px(18.))
                    .size(px(18.))
                    .child(icon(IconName::Minus, 13.)),
                )
            })
            .when(!self.catalog.active, |d| {
                d.child(choice(
                    button(
                        "burst-grouping",
                        self.layout.text("Group bursts"),
                        Command::GroupBursts,
                        true,
                    )
                    .child(icon(IconName::Layers, 14.)),
                    self.session.bursts.enabled,
                ))
            })
            .child(
                ButtonGroup::new("orientation").compact().children(
                    [
                        (false, "Landscape thumbnails", IconName::RectangleHorizontal),
                        (true, "Portrait thumbnails", IconName::RectangleVertical),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (portrait, label, glyph))| {
                        let active = self.layout.portrait == portrait;
                        button(
                            ("orientation", i),
                            self.layout.text(label),
                            Command::Portrait(portrait),
                            true,
                        )
                        .selected(active)
                        .toggled(active)
                        .min_w(px(22.))
                        .w(px(22.))
                        .h(px(18.))
                        .when(active, |b| b.bg(theme.popover))
                        .child(icon(glyph, 14.).text_color(if active {
                            theme.primary
                        } else {
                            theme.muted_foreground
                        }))
                    }),
                ),
            )
            .when(self.grid.shown && self.session.len() > 0, |d| {
                d.child(
                    button(
                        "larger",
                        self.layout.text("Larger thumbnails"),
                        Command::Size(1),
                        self.grid.size < 3,
                    )
                    .min_w(px(18.))
                    .size(px(18.))
                    .child(icon(IconName::Plus, 13.)),
                )
            })
    }
}

// Tauri leaves 7px above the filename and 2px before the metadata. At large
// font sizes the fixed row has 42px left for the first gap and both lines
// after the top inset, card border, top padding and the interline gap.
fn caption_layout(font_percent: u16, metadata: bool) -> (f32, f32, f32) {
    let scale = f32::from(font_percent) / 100.;
    let name = 16.5 * scale;
    if !metadata {
        return (7., name, 0.);
    }
    let name = name.min(20.);
    let meta = (13. * scale).min(20.);
    ((42. - name - meta).min(7.), name, meta)
}

// AssetBrowser uses 190/150 px column targets and 194/274 px rows.
// Keep the extra GPUI size steps relative to those defaults.
fn geometry(width: f32, size: usize, portrait: bool) -> (usize, f32) {
    let factor = [0.75, 1., 1.25, 1.5][size];
    let (edge, height) = if portrait { (150., 214.) } else { (190., 134.) };
    (
        (width / (edge * factor)).floor().max(2.) as usize,
        height * factor,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_grid_matches_desktop_in_both_orientations() {
        assert_eq!(geometry(694., 1, false), (3, 134.));
        assert_eq!(geometry(694., 1, true), (4, 214.));
        assert_eq!(geometry(360., 1, false), (2, 134.));
    }
    #[test]
    fn grid_captions_keep_desktop_spacing_and_fit_large_text() {
        assert_eq!(caption_layout(100, true), (7., 16.5, 13.));
        for percent in 80..=175 {
            let (gap, name, meta) = caption_layout(percent, true);
            let font = 11. * f32::from(percent) / 100.;
            assert!(gap >= 2. && name >= font && meta >= font);
            assert!(gap + name + meta <= 42.01);
            assert_eq!(caption_layout(percent, false).0, 7.);
        }
    }

    #[test]
    fn tag_folder_slots_do_not_shift_photo_requests() {
        let mut grid = Grid {
            columns: 3,
            folders: (0..4)
                .map(|n| TagBrowseFolder {
                    name: n.to_string(),
                    path: format!("/photos/{n}").into(),
                    root: "/photos".into(),
                    relative_path: n.to_string(),
                    count: 1,
                })
                .collect(),
            ..Default::default()
        };
        assert_eq!(grid.visible_photos(0..1, 4), 0..0);
        assert_eq!(grid.visible_photos(1..2, 4), 0..2);
        grid.visible = grid.visible_photos(2..3, 4);
        assert_eq!(grid.visible, 2..4);
        assert_eq!(
            grid.next(&[0, 1, 3, 4], 5),
            Some((3, PreviewPriority::Visible))
        );
    }

    #[test]
    fn viewport_and_neighbors_precede_folder_warming_in_filtered_order() {
        let mut grid = Grid {
            shown: true,
            columns: 1,
            visible: 2..3,
            ..Default::default()
        };
        let order = [0, 4, 7, 9];
        for (i, priority) in [
            (7, PreviewPriority::Visible),
            (9, PreviewPriority::Nearby),
            (4, PreviewPriority::Nearby),
            (0, PreviewPriority::Preload),
        ] {
            assert_eq!(grid.next(&order, 10), Some((i, priority)));
            grid.pending.insert(i, String::new());
        }
    }

    #[test]
    fn rapid_selection_uses_the_next_slot_before_the_viewport_catches_up() {
        let order = [0, 2, 3, 5, 7, 8, 10, 11];
        let mut grid = Grid {
            shown: true,
            visible: 1..4,
            pending: [2, 3, 5, 8].map(|i| (i, i.to_string())).into(),
            foreground: Some(11),
            ..Default::default()
        };
        // Only the offscreen request should yield, even though 2 is further away.
        assert_eq!(grid.make_room(11, &order), Some(8));
        grid.foreground = Some(10);
        assert_eq!(grid.make_room(10, &order), None);
        assert_eq!(grid.pending.len(), THUMBNAIL_LIMIT);
        grid.finish(8, None);
        assert!(!grid.images.contains_key(&8));
        assert_eq!(grid.next(&order, 12), Some((10, PreviewPriority::Visible)));
        grid.pending.insert(10, "latest".into());
        assert_eq!(grid.make_room(10, &order), None);
        grid.finish(2, None);
        assert_eq!(grid.next(&order, 12), Some((7, PreviewPriority::Nearby)));
    }

    #[test]
    fn cancelled_warm_request_is_retried_even_after_the_cursor_passes_it() {
        let mut grid = Grid {
            pending: [(1, "warm".into())].into(),
            retiring: Some(1),
            warm: 3,
            ..Default::default()
        };
        grid.finish(1, None);
        assert_eq!(grid.next(&[], 3), Some((1, PreviewPriority::Preload)));
        grid.finish(1, None);
        assert!(grid.images.contains_key(&1));
    }

    #[test]
    fn returning_to_a_cancelling_thumbnail_waits_for_its_result_then_retries() {
        let mut grid = Grid {
            pending: [(6, "previous".into())].into(),
            foreground: Some(6),
            retiring: Some(6),
            visible: 0..1,
            ..Default::default()
        };
        assert_eq!(grid.next(&[4, 6], 7), Some((4, PreviewPriority::Visible)));
        grid.finish(6, None);
        assert_eq!(grid.next(&[4, 6], 7), Some((6, PreviewPriority::Visible)));
    }

    #[test]
    fn batch_targets_exclude_hidden_rows_and_loupe_edits_one() {
        let mut session = crate::workspace::Session::default();
        session.selected = session.add(vec!["a.jpg".into(), "b.png".into(), "c.jpg".into()]);
        let mut grid = Grid {
            shown: true,
            selected: HashSet::from([2, 1, 0]),
            ..Default::default()
        };
        session.filter(".jpg".into());
        let frozen = grid.targets(&session);
        session.filter("b".into());
        assert_eq!(frozen, [PathBuf::from("a.jpg"), PathBuf::from("c.jpg")]);
        assert_eq!(grid.targets(&session), [PathBuf::from("b.png")]);
        grid.shown = false;
        assert_eq!(grid.targets(&session), [PathBuf::from("a.jpg")]);
    }

    #[test]
    fn toggle_falls_back_in_selection_order_and_shift_reanchors() {
        let mut grid = Grid::default();
        let visible = [0, 1, 2, 3, 4];
        for i in [1, 4, 2, 2] {
            grid.select(&visible, i, false, true);
        }
        assert_eq!(grid.anchor, Some(4));
        grid.select(&visible, 2, true, false);
        assert_eq!(grid.order, [2, 3, 4]);
        assert_eq!(grid.anchor, Some(2));
        grid.select(&visible, 1, true, false);
        assert_eq!(grid.order, [1, 2]);
        grid.select(&visible, 1, false, true);
        grid.select(&visible, 2, false, true);
        assert_eq!(grid.anchor, None);
    }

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
