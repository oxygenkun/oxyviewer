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
};
use oxy_core::{
    OxyApp,
    contracts::{PreviewPriority, RenderLevel, TagBrowseFolder},
    resources::{
        service::{PreviewInput, ResourceService},
        thumbnails::{THUMBNAIL_SLOTS, ThumbnailSchedule},
    },
};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    sync::Arc,
    time::Instant,
};

// Virtual rows, folder cards, thumbnails and empty slots must agree on
// the space reserved for the caption, metadata and surrounding padding.
const CELL_EXTRA_HEIGHT: f32 = 60.;

fn grid_cell(w: f32, h: f32) -> Div {
    div()
        .w(px(w))
        .h(px(h + CELL_EXTRA_HEIGHT))
        .px(space().xs)
        .pt(px(10.))
}

#[derive(Clone)]
pub struct Thumbnail {
    pub image: Arc<RenderImage>,
    pub display_size: Option<oxy_media::ImageDimensions>,
}

type ThumbnailReply = async_channel::Receiver<Result<Thumbnail, String>>;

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
    pub images: HashMap<usize, Option<Thumbnail>>,
    pub thumbnails: ThumbnailSchedule,
    pub(crate) thumbnail_replies: HashMap<usize, ThumbnailReply>,
    pub(crate) prediction_task: Option<gpui::Task<()>>,
    pub(crate) tracking_filmstrip: bool,
    // Snapshot slots can include gaps. Scheduler ranges index the dense
    // list of loaded, visible photos, never placeholder cards.
    pub(crate) viewport: Range<usize>,
    pub(crate) pending_step: Option<super::library::PendingStep>,
    pub visible: Range<usize>,
    pub requests: usize,
    pub max_rows: usize,
}

impl Grid {
    pub(crate) fn close_thumbnail_replies(&mut self) {
        // Each detached UI task holds another receiver. Signal the worker
        // even when that task has not run yet, and retire its claim.
        for (_, rx) in self.thumbnail_replies.drain() {
            rx.close();
            // Closing rejects late sends but preserves a queued reply, even
            // if the worker already dropped its sender. Each slot sends once.
            drop(rx.try_recv());
        }
    }

    fn claim_reply(&mut self, index: usize, rx: &ThumbnailReply) -> bool {
        // A retry can reuse the index before the first receiver sees Closed.
        if self
            .thumbnail_replies
            .get(&index)
            .is_some_and(|r| r.same_channel(rx))
        {
            self.thumbnail_replies.remove(&index);
            true
        } else {
            false
        }
    }

    fn take_ready_thumbnail(&mut self, index: usize) -> Option<Result<Thumbnail, String>> {
        let result = self.thumbnail_replies.get(&index)?.try_recv().ok()?;
        self.thumbnail_replies.remove(&index);
        Some(result)
    }

    fn retain_thumbnail(
        &mut self,
        service: &ResourceService,
        session: &crate::workspace::Session,
        index: usize,
        image: Option<Thumbnail>,
    ) {
        if self.thumbnails.finish(service, index, image.is_some()) && !session.retired(index) {
            self.images.insert(index, image);
        }
    }

    fn select_thumbnail(
        &mut self,
        service: &ResourceService,
        session: &crate::workspace::Session,
        index: usize,
    ) -> Option<usize> {
        let order = self.order_for_thumbnails(session);
        let target = (!self.images.contains_key(&index) && (self.shown || order.len() > 1))
            .then(|| (index, session.path(index).to_owned()));
        // A reply can be queued ahead of its UI callback. Hand one completed
        // slot directly to the new selection before displacing a live read.
        if target.is_some()
            && self.thumbnail_replies.len() == THUMBNAIL_SLOTS
            && !self.thumbnail_replies.contains_key(&index)
            && let Some((&ready, _)) = self.thumbnail_replies.iter().find(|(_, rx)| !rx.is_empty())
            && let Some(result) = self.take_ready_thumbnail(ready)
        {
            self.retain_thumbnail(service, session, ready, result.ok());
        }
        let range = self.thumbnail_range();
        let visible = &order[range.start.min(order.len())..range.end.min(order.len())];
        self.thumbnails.select(service, target, visible)
    }

    /// Keep a completed slot so background warming cannot request the deleted file again.
    pub(crate) fn retire_hidden(
        &mut self,
        session: &mut crate::workspace::Session,
        path: &std::path::Path,
    ) -> Option<(usize, Option<Thumbnail>)> {
        let index = session.retire_hidden(path)?;
        Some((index, self.images.insert(index, None).flatten()))
    }

    // A filter retains selection identity for when it is cleared. Do not present
    // that hidden selection as the active grid photo or open it from the grid.
    pub fn active_photo<'a>(
        &self,
        session: &'a crate::workspace::Session,
    ) -> Option<&'a std::path::Path> {
        if self.shown && session.position().is_none() {
            return None;
        }
        session.current()
    }

    pub fn loupe_target(&self, session: &crate::workspace::Session) -> Option<usize> {
        session
            .selected
            .filter(|_| session.position().is_some())
            .or_else(|| session.tiles().first().copied())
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
        self.pending_step = None;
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

    // Every loaded index gets one slot, including failed and retired photos.
    // Filters and snapshot gaps make the visible count and prefix unsuitable.
    pub(crate) fn thumbnails_complete(&self, session: &crate::workspace::Session) -> bool {
        self.images.len() == session.len()
    }

    fn order_for_thumbnails<'a>(&self, session: &'a crate::workspace::Session) -> &'a [usize] {
        if self.shown {
            session.tiles()
        } else {
            &session.visible
        }
    }

    // The last measured range and motion belong to the same axis. A refill
    // before layout must not claim that range for the other view.
    pub(crate) fn thumbnail_range(&self) -> Range<usize> {
        if self.tracking_filmstrip == self.shown {
            return 0..0;
        }
        self.visible.clone()
    }

    fn thumbnail_needs_redraw(&self, session: &crate::workspace::Session, index: usize) -> bool {
        let visible = self.thumbnail_range();
        // The loupe can use the selection outside the strip. In the grid,
        // keep its wake until a real viewport replaces any seed or old axis.
        if session.selected == Some(index)
            && (!self.shown || self.viewport.is_empty() || visible.is_empty())
        {
            return true;
        }
        self.order_for_thumbnails(session)
            .binary_search(&index)
            .is_ok_and(|i| visible.contains(&i))
    }

    fn awaiting_viewport(&self, photos: usize) -> bool {
        // An empty grid or a single photo without a strip won't report cells.
        self.tracking_filmstrip == self.shown && (photos > 1 || (self.shown && photos == 1))
    }

    // Only a real grid or filmstrip measurement switches axes.
    pub(crate) fn thumbnail_motion(&mut self) -> &mut oxy_core::resources::motion::ScrollMotion {
        let filmstrip = !self.shown;
        if self.tracking_filmstrip != filmstrip {
            self.tracking_filmstrip = filmstrip;
            self.thumbnails.grid_motion = Default::default();
        }
        &mut self.thumbnails.grid_motion
    }

    fn thumbnail_margin(&self) -> usize {
        if self.shown { self.columns.max(1) } else { 2 }
    }

    fn thumbnail_window<'a>(
        &self,
        order: &'a [usize],
        len: usize,
        snapshot: bool,
    ) -> (&'a [usize], Range<usize>, usize) {
        let margin = self.thumbnail_margin();
        let visible = self.thumbnail_range();
        let (order, visible) = if snapshot && order.len() > len {
            snapshot_window(order, visible, margin)
        } else {
            (order, visible)
        };
        (order, visible, margin)
    }

    fn next(
        &mut self,
        order: &[usize],
        len: usize,
        matches: Option<&[usize]>,
        snapshot: bool,
    ) -> Option<(usize, PreviewPriority)> {
        let (order, visible, margin) = self.thumbnail_window(order, len, snapshot);
        self.thumbnails
            .next(order, visible, margin, len, matches, |i| {
                self.images.contains_key(&i)
            })
    }
}

// Snapshot positions include holes that the compact list of loaded indices
// omits. Expose only contiguous neighbors on either side of the viewport.
// Look at most one screen or the normal margin in either direction.
fn snapshot_window(
    order: &[usize],
    visible: Range<usize>,
    margin: usize,
) -> (&[usize], Range<usize>) {
    let start = visible.start.min(order.len());
    let end = visible.end.min(order.len());
    if start >= end {
        return (&[], 0..0);
    }
    let reach = margin.max(end - start);
    let mut left = start;
    let mut right = end;
    while left > start.saturating_sub(reach) && order[left - 1] + 1 == order[left] {
        left -= 1;
    }
    while right < order.len().min(end.saturating_add(reach)) && order[right - 1] + 1 == order[right]
    {
        right += 1;
    }
    (&order[left..right], start - left..end - left)
}

pub fn thumbnail(
    app: &OxyApp,
    path: PathBuf,
    request_id: String,
    priority: PreviewPriority,
    cancelled: impl Fn() -> bool,
) -> Result<Thumbnail, String> {
    let input = app.resource_service.prepare_preview(PreviewInput {
        path,
        request_id,
        level: RenderLevel::Thumbnail,
        priority,
        rank: 0,
        cross_folder: false,
    })?;
    if cancelled() {
        return Err(oxy_media::MediaError::Cancelled.to_string());
    }
    let (result, bytes) = app
        .resource_service
        .resolve_native_thumbnail(input, &cancelled)?;
    let display_size = oxy_core::resources::service::HeifBase::preview_display_size(&result);
    let pixels = oxy_media::preview_pixels_cancellable(&bytes, result.geometry, &cancelled)
        .map_err(|e| e.to_string())?;
    if cancelled() {
        return Err(oxy_media::MediaError::Cancelled.to_string());
    }
    Ok(Thumbnail {
        image: crate::app::preview::drawable(pixels),
        display_size,
    })
}

// The standalone player covers the entire window. Keep warming in the
// saved viewport order without giving hidden cards foreground priority.
fn thumbnail_priority(
    priority: PreviewPriority,
    player_open: bool,
    gallery_video: bool,
) -> PreviewPriority {
    if player_open && !gallery_video {
        PreviewPriority::Preload
    } else {
        priority
    }
}

impl Viewer {
    pub fn clear_folder(&mut self, cx: &mut Context<Self>) {
        #[cfg(feature = "quality-check")]
        let started = self.retirement.as_mut().map(|r| r.capture(&self.grid));
        self.grid.close_thumbnail_replies();
        self.services.core.tag_scan.stop_warming();
        self.services.discard_pending_thumbnails();
        self.grid
            .thumbnails
            .clear(&self.services.core.resource_service);
        for image in self.grid.images.drain().filter_map(|(_, image)| image) {
            cx.drop_image(image.image, None);
        }
        self.grid = Grid {
            shown: true,
            epoch: self.grid.epoch + 1,
            size: self.grid.size,
            // The emptied schedule still knows the window's pressure level.
            thumbnails: std::mem::take(&mut self.grid.thumbnails),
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
        #[cfg(feature = "quality-check")]
        if let (Some(start), Some(retirement)) = (started, &mut self.retirement) {
            retirement.cleared(start.elapsed());
        }
    }

    pub fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.grid.pending_step = None;
        self.management.picker = None;
        self.management.tag_hint = None;
        self.grid
            .thumbnails
            .select(&self.services.core.resource_service, None, &[]);
        self.session.selected = None;
        self.recheck_deferred_marks();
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

    pub(crate) fn focus_thumbnail(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(index) =
            self.grid
                .select_thumbnail(&self.services.core.resource_service, &self.session, index)
        {
            self.start_thumbnail(index, PreviewPriority::Visible, cx);
        }
    }

    pub fn pump(&mut self, cx: &mut Context<Self>) {
        if let Some(first) = self.session.matches_changed_from.take() {
            self.grid.thumbnails.matches_changed(first);
        }
        let has_base = !self.grid.shown && self.loupe_base().is_some();
        let waiting_for = if !self.grid.shown
            && self.error.is_none()
            && (!has_base || self.loupe.waiting_for_detail(self.zoom))
        {
            self.session
                .current()
                .and_then(oxy_core::contracts::AssetKind::from_path)
        } else {
            None
        };
        let snapshot = self.snapshot_grid();
        let missing_page = snapshot
            && !self.grid.viewport.is_empty()
            && self.grid.visible.is_empty()
            && self.library.failed.is_none();
        // Leave capacity for the first measured viewport. As for a missing
        // page, one warm reader may progress and selection can always advance.
        let awaiting_viewport = (self.video.is_none() || self.gallery_video)
            && self.grid.awaiting_viewport(self.session.visible.len());
        let prefix = self.session.prefix();
        let gaps = snapshot && self.grid.order_for_thumbnails(&self.session).len() > prefix;
        let warm_prefix = ThumbnailSchedule::warm_prefix(
            prefix,
            waiting_for,
            self.loupe.waiting_for_zoom_tile(self.zoom),
        );
        // Reorder outstanding work even when all four slots are occupied or
        // the loupe is holding back further background requests.
        self.reorder_thumbnails(snapshot);
        while !self
            .grid
            .thumbnails
            .defer_background(waiting_for, missing_page || awaiting_viewport)
            && let Some((index, priority)) = self.grid.next(
                self.grid.order_for_thumbnails(&self.session),
                warm_prefix,
                self.session.filtered().then_some(&self.session.visible),
                gaps,
            )
        {
            let priority = thumbnail_priority(priority, self.video.is_some(), self.gallery_video);
            if !self.start_thumbnail(index, priority, cx) {
                break;
            }
        }
        self.check_thumbnail_prediction(cx);
    }

    fn reorder_thumbnails(&mut self, snapshot: bool) {
        let (order, visible, margin) = self.grid.thumbnail_window(
            self.grid.order_for_thumbnails(&self.session),
            self.session.prefix(),
            snapshot,
        );
        self.grid.thumbnails.reprioritize(
            &self.services.core.resource_service,
            order,
            if self.video.is_some() && !self.gallery_video {
                0..0
            } else {
                visible
            },
            margin,
        );
    }

    fn check_thumbnail_prediction(&mut self, cx: &mut Context<Self>) {
        // A cold queue may outlive the last draw. Keep one wakeup and use
        // the latest viewport when it fires, even after a reversal.
        let Some(deadline) = self.grid.thumbnails.prediction_deadline(
            self.grid.order_for_thumbnails(&self.session),
            self.grid.thumbnail_range(),
            self.grid.thumbnail_margin(),
        ) else {
            self.grid.prediction_task = None;
            return;
        };
        if self.grid.prediction_task.is_none() {
            self.grid.prediction_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(deadline.saturating_duration_since(Instant::now()))
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.grid.prediction_task = None;
                    if view.closing.is_none() && !view.services.core.runtime.is_stopping() {
                        view.reorder_thumbnails(view.snapshot_grid());
                        view.check_thumbnail_prediction(cx);
                    }
                });
            }));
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
        let path = self.session.path(index).to_owned();
        self.grid
            .thumbnails
            .started(index, path.clone(), id.clone(), priority);
        let rx = match self.services.request_thumbnail(path, id, priority) {
            Ok(rx) => rx,
            Err(error) => {
                self.grid
                    .thumbnails
                    .finish(&self.services.core.resource_service, index, false);
                self.library.notice = Some(error);
                return false;
            }
        };
        self.receive_thumbnail(index, rx, cx);
        true
    }

    fn receive_thumbnail(&mut self, index: usize, rx: ThumbnailReply, cx: &mut Context<Self>) {
        let epoch = self.grid.epoch;
        self.grid.thumbnail_replies.insert(index, rx.clone());
        cx.spawn(async move |this, cx| {
            let result = rx.recv().await;
            let _ = this.update(cx, |view, cx| {
                if view.grid.epoch != epoch || !view.grid.claim_reply(index, &rx) {
                    return;
                }
                let start = view
                    .probe
                    .as_ref()
                    .and_then(crate::perf::GridProbe::start_reply);
                view.finish_thumbnail(index, result.ok().and_then(Result::ok), cx);
                if view.grid.thumbnail_needs_redraw(&view.session, index) {
                    // Escape redraws the saved viewport. Only gallery playback
                    // still shows the filmstrip while a player is open.
                    if view.video.is_none() || view.gallery_video {
                        view.notify_delivery(cx);
                    }
                } else if view
                    .management
                    .summaries_due(view.grid.images.len(), view.session.prefix())
                {
                    view.summaries(cx);
                }
                if let (Some(start), Some(probe)) = (start, &mut view.probe) {
                    probe.finish_reply(start);
                }
            });
        })
        .detach();
    }

    fn finish_thumbnail(&mut self, index: usize, image: Option<Thumbnail>, cx: &mut Context<Self>) {
        self.grid.retain_thumbnail(
            &self.services.core.resource_service,
            &self.session,
            index,
            image,
        );
        // A reply can refill a slot between a filter change and the next draw.
        self.clear_hidden_filmstrip();
        self.pump(cx);
    }

    // A draw (especially the first window draw) can precede a queued UI
    // callback. Use the selected reply in this frame without another wakeup.
    pub(crate) fn take_loupe_thumbnail(&mut self, cx: &mut Context<Self>) {
        if !self.grid.shown
            && self.error.is_none()
            && self.loupe_base().is_none()
            && let Some(index) = self.session.selected
            && let Some(result) = self.grid.take_ready_thumbnail(index)
        {
            self.finish_thumbnail(index, result.ok(), cx);
        }
    }

    fn take_selected_grid_thumbnail(&mut self, index: usize) {
        let Some(result) = self.grid.take_ready_thumbnail(index) else {
            return;
        };
        let start = self
            .probe
            .as_ref()
            .and_then(crate::perf::GridProbe::start_reply);
        // Refill in the existing prepaint callback, after it records the
        // new viewport. A displaced failure remains eligible for retry.
        self.grid.retain_thumbnail(
            &self.services.core.resource_service,
            &self.session,
            index,
            result.ok(),
        );
        if self.grid.thumbnail_replies.is_empty() {
            self.grid.prediction_task = None;
        }
        if let (Some(start), Some(probe)) = (start, &mut self.probe) {
            probe.finish_reply(start);
        }
    }

    pub(crate) fn grid_position(&self) -> Option<usize> {
        if self.snapshot_grid() {
            self.session.selected
        } else {
            self.session.tile_position()
        }
    }

    pub(crate) fn grid_photo(&self, slot: usize) -> Option<usize> {
        if self.snapshot_grid() {
            self.session.loaded(slot).then_some(slot)
        } else {
            self.session.tiles().get(slot).copied()
        }
    }

    pub(crate) fn photo_viewport(&mut self, viewport: Range<usize>) {
        self.grid.viewport = viewport.clone();
        self.grid.visible = if self.snapshot_grid() {
            self.session.snapshot_range(viewport)
        } else {
            viewport
        };
    }

    pub(crate) fn clear_hidden_filmstrip(&mut self) -> bool {
        // A saved grid viewport still belongs to the grid on return.
        if self.grid.shown
            || self.session.visible.len() > 1
            || self.grid.thumbnail_range().is_empty()
        {
            return false;
        }
        self.photo_viewport(0..0);
        true
    }

    pub fn grid_view(&mut self, width: f32, cx: &mut Context<Self>) -> Div {
        let (cols, h) = geometry(width, self.grid.size, self.layout.portrait);
        if self.grid.columns != cols {
            self.grid.columns = cols;
            if let Some(pos) = self.grid_position() {
                self.grid.reveal(pos);
            }
        }
        let snapshot = self.snapshot_grid();
        let count = if snapshot {
            self.library.total
        } else {
            self.session.tiles().len()
        };
        let rows = (self.grid.folders.len() + count).div_ceil(cols);
        let w = (width - 16.) / cols as f32;
        let mut area = div()
            .flex_1()
            .min_h_0()
            .px(space().sm)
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
                    empty_state(false).child(error.to_owned()).child(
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
            return area.flex().child(empty_state(loading).child(message));
        }
        area = area.child(
            uniform_list(
                "photo-grid",
                rows,
                cx.processor(move |view, range: Range<usize>, _, cx| {
                    let folders = view.grid.folders.len();
                    let slots = folders + count;
                    // UniformList also builds 0..1 for measurement. If only
                    // that row is visible, leave delivery to the async task.
                    let may_be_measurement = range == (0..1);
                    let visible = range.clone();
                    let mut report = Some(cx.processor(move |view, _, _, cx| {
                        if visible.end + 1 >= rows && view.catalog.request_next_page() {
                            cx.notify();
                        }
                        view.photo_viewport(view.grid.visible_photos(visible.clone(), count));
                        view.grid.max_rows = view.grid.max_rows.max(visible.len());
                        view.grid.thumbnail_motion();
                        if !view.grid.thumbnails_complete(&view.session) {
                            let (offset, extent) = {
                                let scroll = view.grid.scroll.0.borrow();
                                (
                                    -f32::from(scroll.base_handle.offset().y),
                                    scroll.base_handle.bounds().size.height.into(),
                                )
                            };
                            view.grid.thumbnails.grid_motion.observe(
                                offset,
                                extent,
                                Instant::now(),
                            );
                            view.pump(cx);
                        }
                        view.summaries(cx);
                    }));
                    range
                        .map(|r| {
                            let start = r * cols;
                            let row = div()
                                .flex()
                                .when_some(report.take(), Div::on_children_prepainted);
                            row.h(px(h + CELL_EXTRA_HEIGHT)).children(
                                (start..(start + cols).min(slots)).map(|slot| {
                                    if slot < folders {
                                        view.folder_tile(slot, w, h, cx).into_any_element()
                                    } else if let Some(index) = view.grid_photo(slot - folders) {
                                        if !may_be_measurement
                                            && view.session.selected == Some(index)
                                        {
                                            view.take_selected_grid_thumbnail(index);
                                        }
                                        view.tile(index, w, h, cx).into_any_element()
                                    } else {
                                        div()
                                            .w(px(w))
                                            .h(px(h + CELL_EXTRA_HEIGHT))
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
        grid_cell(w, h)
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
        let tile = grid_cell(w, h)
            .id(("tile", index))
            .role(gpui::Role::Button)
            .aria_label(file.clone())
            .aria_selected(selected)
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
            .p(space().xs)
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
                img(Arc::clone(&image.image))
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
                    matches!(
                        oxy_core::contracts::AssetKind::from_path(path),
                        Some(
                            oxy_core::contracts::AssetKind::Raw
                                | oxy_core::contracts::AssetKind::Video
                        )
                    ),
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
                                .child(if oxy_media::video::is_video_candidate(path) {
                                    "▶ VIDEO"
                                } else {
                                    "RAW"
                                }),
                        )
                    },
                ))
                .child(
                    div()
                        .mt(px(gap))
                        .mb(space().xxs)
                        .line_height(px(name_height))
                        .mx(space().xxs)
                        .truncate()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_size(CAPTION)
                        .child(file),
                )
                .when(self.layout.grid_metadata, |d| {
                    d.child(
                        row()
                            .mx(space().xxs)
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
    fn retiring_a_thumbnail_during_the_copy_releases_both_leases() {
        let _registry = crate::app::services::isolate_preview_registry();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, _events) = OxyApp::open(profile.paths()).unwrap();
        let path = profile.paths().data_dir.join("retired.jpg");
        image::RgbImage::new(80, 60).save(&path).unwrap();
        let (reply, old) = async_channel::bounded(1);
        let grid = std::cell::RefCell::new(Grid::default());
        grid.borrow_mut().thumbnail_replies.insert(0, old.clone());

        let result = thumbnail(
            &app,
            path.clone(),
            "grid-0-1".into(),
            PreviewPriority::Visible,
            || {
                // Switch after Core has published, with the read still active.
                if app.media_resources.stats().read_leased != 0 {
                    grid.borrow_mut().close_thumbnail_replies();
                }
                reply.is_closed()
            },
        );
        assert!(matches!(result, Err(e) if e == oxy_media::MediaError::Cancelled.to_string()));
        assert!(matches!(
            old.try_recv(),
            Err(async_channel::TryRecvError::Closed)
        ));
        assert!(!grid.borrow_mut().claim_reply(0, &old));
        let stats = app.media_resources.stats();
        assert_eq!(
            (stats.ui_leased, stats.read_leased, stats.materialized_bytes),
            (0, 0, 0)
        );

        // The next directory can request the same path without inheriting cancellation.
        thumbnail(
            &app,
            path,
            "grid-1-1".into(),
            PreviewPriority::Visible,
            || false,
        )
        .unwrap();
        assert!(app.shutdown(std::time::Duration::from_secs(3)));
    }

    #[test]
    fn retiring_a_thumbnail_drops_a_queued_reply_before_the_old_callback() {
        let mut grid = Grid::default();
        let (tx, old) = async_channel::bounded(1);
        grid.thumbnail_replies.insert(0, old.clone());
        let image = crate::app::preview::drawable(image::RgbaImage::new(4, 4));
        let retired = Arc::downgrade(&image);
        tx.try_send(Ok(Thumbnail {
            image,
            display_size: None,
        }))
        .unwrap();
        drop(tx);
        let (late, pending) = async_channel::bounded(1);
        grid.thumbnail_replies.insert(1, pending.clone());

        // The worker finished, but the detached receiver has not run yet.
        grid.close_thumbnail_replies();
        assert_eq!(retired.strong_count(), 0);
        assert!(matches!(
            old.try_recv(),
            Err(async_channel::TryRecvError::Closed)
        ));
        assert!(pending.is_closed());
        assert!(matches!(
            late.try_send(Err("cancelled".into())),
            Err(async_channel::TrySendError::Closed(_))
        ));

        // The next folder can reuse the index before the old callback runs.
        let (tx, next) = async_channel::bounded(1);
        grid.thumbnail_replies.insert(0, next);
        tx.try_send(Ok(Thumbnail {
            image: crate::app::preview::drawable(image::RgbaImage::new(4, 4)),
            display_size: None,
        }))
        .unwrap();
        assert!(!grid.claim_reply(0, &old));
        assert!(grid.take_ready_thumbnail(0).unwrap().is_ok());
    }

    #[test]
    fn selected_thumbnail_can_win_the_draw_without_finishing_a_retry() {
        let mut grid = Grid::default();
        let (tx, rx) = async_channel::bounded(1);
        grid.thumbnail_replies.insert(3, rx.clone());
        assert!(grid.take_ready_thumbnail(3).is_none());
        let image = crate::app::preview::drawable(image::RgbaImage::new(4, 4));
        tx.try_send(Ok(Thumbnail {
            image: Arc::clone(&image),
            display_size: None,
        }))
        .unwrap();
        drop(tx);
        assert!(grid.take_ready_thumbnail(4).is_none());
        let drawn = grid.take_ready_thumbnail(3).unwrap().unwrap();
        assert!(Arc::ptr_eq(&drawn.image, &image));
        assert!(grid.take_ready_thumbnail(3).is_none());
        assert!(matches!(
            rx.try_recv(),
            Err(async_channel::TryRecvError::Closed)
        ));

        let (next, retry) = async_channel::bounded(1);
        grid.thumbnail_replies.insert(3, retry.clone());
        assert!(!grid.claim_reply(3, &rx));
        drop(next);
        assert!(grid.take_ready_thumbnail(3).is_none());
        assert!(grid.claim_reply(3, &retry));
        assert!(!grid.claim_reply(3, &retry));
    }

    #[test]
    fn selected_thumbnail_async_completion_preempts_the_draw() {
        let mut grid = Grid::default();
        let (tx, rx) = async_channel::bounded(1);
        grid.thumbnail_replies.insert(2, rx.clone());
        tx.try_send(Err("cancelled".into())).unwrap();
        assert!(rx.try_recv().unwrap().is_err());
        assert!(grid.claim_reply(2, &rx));
        assert!(grid.take_ready_thumbnail(2).is_none());
    }

    #[cfg(feature = "quality-check")]
    #[test]
    fn grid_draw_claims_only_the_visible_selected_thumbnail_before_callbacks() {
        use crate::app::{
            preview::drawable,
            profile::Profile,
            services::{Services, isolate_preview_registry},
        };
        use gpui::{AppContext, size};
        use gpui_kit::base::Root;
        use std::time::Duration;

        let _registry = isolate_preview_registry();
        let profile = Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let app = Arc::new(app);
        let services =
            Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
        let mut cx = gpui::TestAppContext::single();
        cx.update(crate::ui::theme::init);
        let mut replies = Vec::new();
        let model = cx.update(|cx| {
            cx.new(|cx| {
                let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
                view.smoke = true;
                view.grid.shown = true;
                view.session.selected = view
                    .session
                    .add((0..96).map(|i| format!("{i}.jpg").into()).collect());
                view.grid.select(&view.session.visible, 0, false, false);
                for i in 0..2 {
                    view.grid.thumbnails.started(
                        i,
                        view.session.path(i).to_owned(),
                        format!("grid-0-{i}"),
                        PreviewPriority::Visible,
                    );
                    let (tx, rx) = async_channel::bounded(1);
                    view.receive_thumbnail(i, rx, cx);
                    replies.push(tx);
                }
                view.grid.images.extend((2..96).map(|i| (i, None)));
                view
            })
        });
        let window = cx.open_window(size(px(1040.), px(720.)), |window, cx| {
            Root::new(model.clone(), window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            let draw = |window: &mut gpui::Window, cx: &mut gpui::App| {
                window.refresh();
                window.draw(cx).clear(cx);
            };
            draw(window, cx);
            model.read(cx).grid.reveal(92);
            for tx in &replies {
                tx.try_send(Ok(Thumbnail {
                    image: drawable(image::RgbaImage::new(8, 8)),
                    display_size: None,
                }))
                .unwrap();
            }
            // Row zero is measured even though the viewport moved away.
            draw(window, cx);
            let grid = &model.read(cx).grid;
            assert!(!grid.thumbnail_range().contains(&0));
            assert_eq!([replies[0].len(), replies[1].len()], [1, 1]);

            grid.reveal(0);
            draw(window, cx);
            let grid = &model.read(cx).grid;
            assert!(grid.thumbnail_range().contains(&0));
            assert_eq!([replies[0].len(), replies[1].len()], [0, 1]);
            assert!(window.has_image_atlas_entry(&grid.images[&0].as_ref().unwrap().image));
            assert_eq!(grid.requests, 0);

            // Scroll away from the second selection before its callback.
            model.update(cx, |view, cx| {
                view.grid.select(view.session.tiles(), 1, false, false);
                view.session.selected = Some(1);
                view.focus_thumbnail(1, cx);
                view.grid.reveal(92);
            });
            draw(window, cx);
            assert!(!model.read(cx).grid.thumbnail_range().contains(&1));
            assert_eq!(replies[1].len(), 1);
        })
        .unwrap();
        let (wake, notifications) = async_channel::unbounded();
        let _observer = cx.update(|cx| cx.observe(&model, move |_, _| wake.try_send(()).unwrap()));
        drop(replies);
        cx.run_until_parked();
        assert!(notifications.is_empty());
        cx.update_window(window.into(), |_, window, cx| {
            model.read(cx).grid.reveal(0);
            window.refresh();
            window.draw(cx).clear(cx);
            let grid = &model.read(cx).grid;
            assert_eq!(grid.images.len(), 96);
            assert!(grid.images[&0].is_some());
            assert!(window.has_image_atlas_entry(&grid.images[&1].as_ref().unwrap().image));
            assert!(grid.thumbnail_replies.is_empty());
            assert_eq!(grid.requests, 0);
        })
        .unwrap();
        cx.quit();
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn reversing_selection_takes_one_completed_slot_before_the_callbacks_run() {
        let _registry = crate::app::services::isolate_preview_registry();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, _events) = OxyApp::open(profile.paths()).unwrap();
        let service = &app.resource_service;
        let mut session = crate::workspace::Session::default();
        session.add(
            (0..=THUMBNAIL_SLOTS)
                .map(|i| format!("{i}.jpg").into())
                .collect(),
        );
        let mut grid = Grid::default();
        let mut replies = Vec::new();
        for i in 1..=THUMBNAIL_SLOTS {
            grid.thumbnails.started(
                i,
                session.path(i).to_owned(),
                format!("grid-0-{i}"),
                PreviewPriority::Visible,
            );
            let (tx, rx) = async_channel::bounded(1);
            grid.thumbnail_replies.insert(i, rx.clone());
            replies.push((tx, rx));
        }
        let image = crate::app::preview::drawable(image::RgbaImage::new(4, 4));
        for (tx, _) in replies.iter().take(2) {
            tx.try_send(Ok(Thumbnail {
                image: Arc::clone(&image),
                display_size: None,
            }))
            .unwrap();
        }
        // A pending selection keeps its slot. A new one needs exactly one.
        assert_eq!(grid.select_thumbnail(service, &session, 1), None);
        assert!(grid.images.is_empty());
        assert_eq!(grid.select_thumbnail(service, &session, 0), Some(0));
        assert_eq!(grid.images.len(), 1);
        let (&ready, retained) = grid.images.iter().next().unwrap();
        assert!(Arc::ptr_eq(&retained.as_ref().unwrap().image, &image));
        assert!(!grid.claim_reply(ready, &replies[ready - 1].1));
        assert_eq!(grid.thumbnail_replies.len(), THUMBNAIL_SLOTS - 1);
        for i in 1..=THUMBNAIL_SLOTS {
            if i != ready {
                // A displaced request would have to retry on failure.
                assert!(grid.thumbnails.finish(service, i, false));
            }
        }
        grid.thumbnails.clear(service);
        assert!(app.shutdown(std::time::Duration::from_secs(3)));
    }

    #[test]
    fn only_standalone_playback_hides_the_thumbnail_viewport() {
        use PreviewPriority::{Nearby, Preload, Visible};
        for priority in [Visible, Nearby, Preload] {
            assert_eq!(thumbnail_priority(priority, true, false), Preload);
            assert_eq!(thumbnail_priority(priority, true, true), priority);
            assert_eq!(thumbnail_priority(priority, false, false), priority);
        }
    }

    #[cfg(feature = "quality-check")]
    #[test]
    fn filmstrip_holds_distant_reads_when_zoom_precedes_the_first_base() {
        use crate::app::{
            profile::Profile,
            services::{Services, isolate_preview_registry},
        };
        use gpui::AppContext;
        use std::time::Duration;

        let _registry = isolate_preview_registry();
        let profile = Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let app = Arc::new(app);
        let services =
            Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
        let cx = gpui::TestAppContext::single();
        let _model = cx.update(|cx| {
            cx.new(|cx| {
                let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
                let dir = profile.paths().data_dir;
                let paths = ["slow.hsp", "visible.jpg", "near.jpg", "seen.jpg", "far.jpg"];
                view.session.selected = view.session.add(paths.map(|p| dir.join(p)).into());
                view.grid.thumbnail_motion();
                view.photo_viewport(0..2);
                view.grid.images.insert(3, None);
                view.focus_thumbnail(0, cx);
                view.loupe.set_actual(false);
                view.zoom = true;

                // Dispatch in one UI turn so the selected TIFF cannot deliver
                // its thumbnail between the zoom input and filmstrip refill.
                assert!(view.loupe_base().is_none());
                view.pump(cx);
                assert!(view.grid.thumbnail_replies.contains_key(&0));
                assert!(view.grid.thumbnail_replies.contains_key(&1));
                assert!(view.grid.thumbnail_replies.contains_key(&2));
                assert!(!view.grid.thumbnail_replies.contains_key(&4));

                // A failed JPEG thumbnail also leaves the stage empty, but
                // with no pending reader to enforce the JPEG one-slot limit.
                view.grid.close_thumbnail_replies();
                for i in 0..3 {
                    view.grid
                        .retain_thumbnail(&app.resource_service, &view.session, i, None);
                }
                view.session.selected = Some(1);
                view.pump(cx);
                assert!(view.grid.thumbnail_replies.is_empty());
                view.loupe.reset();
                view.zoom = false;
                view.pump(cx);
                assert!(view.grid.thumbnail_replies.contains_key(&4));
                view
            })
        });
        cx.quit();
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[cfg(feature = "quality-check")]
    #[test]
    fn filtered_loupe_resumes_distant_reads_without_a_filmstrip() {
        use crate::{
            app::{
                preview::drawable,
                profile::Profile,
                services::{Services, isolate_preview_registry},
            },
            loupe::full::Tile,
        };
        use gpui::AppContext;
        use std::time::Duration;

        struct Stage(gpui::Entity<Viewer>);
        impl Render for Stage {
            fn render(
                &mut self,
                window: &mut gpui::Window,
                cx: &mut Context<Self>,
            ) -> impl IntoElement {
                self.0.update(cx, |view, cx| {
                    view.loupe_view(view.layout.columns(1040.), 640., window, cx)
                })
            }
        }

        let _registry = isolate_preview_registry();
        let profile = Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let app = Arc::new(app);
        let services =
            Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
        let dir = profile.paths().data_dir;
        let mut cx = gpui::TestAppContext::single();
        cx.update(crate::ui::theme::init);
        let model = cx.update(|cx| {
            cx.new(|cx| {
                let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
                view.session.selected = view.session.add(vec![dir.join("selected.jpg")]);
                view.grid.shown = true;
                view.grid.thumbnail_motion();
                view.photo_viewport(0..1);
                view.grid.shown = false;
                view
            })
        });
        let window = cx.add_window(|_, _| Stage(model.clone()));
        cx.update_window(window.into(), |_, window, cx| {
            let draw = |window: &mut gpui::Window, cx: &mut gpui::App| {
                window.refresh();
                window.draw(cx).clear(cx);
            };
            draw(window, cx);
            model.update(cx, |view, cx| {
                // A standalone photo has no use for a grid thumbnail.
                assert_eq!(view.grid.requests, 0);
                assert_eq!(view.grid.viewport, 0..1);
                assert_eq!(view.grid.visible, 0..1);
                view.session
                    .append(vec![dir.join("far.jpg"), dir.join("later.jpg")]);
                view.grid.thumbnail_motion();
                view.photo_viewport(0..1);
                view.filter("selected".into());
                assert_eq!(view.session.visible, [0]);
                view.loupe.started = Some(Instant::now());
                view.loupe.size = Some((8000, 6000));
                view.loupe.set_actual(false);
                view.zoom = true;
                // The last outstanding thumbnail finishes before any visible detail.
                view.grid.thumbnails.started(
                    0,
                    dir.join("selected.jpg"),
                    "grid-0-0".into(),
                    PreviewPriority::Visible,
                );
                view.finish_thumbnail(
                    0,
                    Some(Thumbnail {
                        image: drawable(image::RgbaImage::new(80, 60)),
                        display_size: Some((8000, 6000).into()),
                    }),
                    cx,
                );
                assert!(view.grid.thumbnail_range().is_empty());
            });
            draw(window, cx);
            model.update(cx, |view, _| {
                assert!(view.loupe.waiting_for_zoom_tile(view.zoom));
                assert!(view.grid.thumbnail_replies.is_empty());
                // Hide the strip again, this time without a pending reply.
                // Its old first cell would refer to 1 while the loupe stays on 0.
                view.filter(String::new());
                view.grid.thumbnail_motion();
                view.photo_viewport(0..1);
                view.filter("far".into());
                assert_eq!(view.session.selected, Some(0));
                assert_eq!(view.session.visible, [1]);
            });
            draw(window, cx);
            model.update(cx, |view, _| {
                assert!(view.grid.thumbnail_replies.is_empty(), "hidden filmstrip");
                assert!(view.grid.thumbnail_range().is_empty());
                view.loupe.tiles.push(Tile {
                    x: 3072,
                    y: 2048,
                    w: 1024,
                    h: 1024,
                    image: drawable(image::RgbaImage::new(1024, 1024)),
                });
            });
            draw(window, cx);
            let view = model.read(cx);
            assert!(!view.loupe.waiting_for_zoom_tile(view.zoom));
            assert!(view.grid.thumbnail_replies.contains_key(&1));
            draw(window, cx);
            assert_eq!(model.read(cx).grid.requests, 1);
        })
        .unwrap();
        cx.quit();
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[cfg(feature = "quality-check")]
    #[test]
    fn standalone_video_retains_thumbnails_without_redrawing_the_hidden_grid() {
        use crate::app::{
            preview::drawable,
            profile::Profile,
            services::{Services, isolate_preview_registry},
        };
        use gpui::AppContext;
        use std::time::Duration;

        let _registry = isolate_preview_registry();
        let profile = Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let app = Arc::new(app);
        let services =
            Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
        let mut cx = gpui::TestAppContext::single();
        let window = cx.add_window(|_, _| gpui::Empty);
        let clip = profile.paths().data_dir.join("clip.mp4");
        let mut replies = Vec::new();
        let model = cx.update(|cx| {
            cx.new(|cx| {
                let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
                view.grid.shown = true;
                view.grid.visible = 1..4;
                view.session.selected = view
                    .session
                    .add((0..4).map(|i| format!("{i}.jpg").into()).collect());
                for i in 0..4 {
                    view.grid.thumbnails.started(
                        i,
                        view.session.path(i).to_owned(),
                        format!("grid-0-{i}"),
                        PreviewPriority::Visible,
                    );
                    let (tx, rx) = async_channel::bounded(1);
                    view.receive_thumbnail(i, rx, cx);
                    replies.push(tx);
                }
                view.open_video(clip.clone(), cx);
                assert!(view.video.is_some() && !view.gallery_video);
                view
            })
        });
        let (wake, notifications) = async_channel::unbounded();
        let _observer = cx.update(|cx| cx.observe(&model, move |_, _| wake.try_send(()).unwrap()));
        let deliver = |cx: &gpui::TestAppContext, i: usize| {
            cx.update(|cx| model.update(cx, |v, _| v.delivery_refresh.begin_frame()));
            let image = drawable(image::RgbaImage::new(4, 4));
            replies[i]
                .try_send(Ok(Thumbnail {
                    image: Arc::clone(&image),
                    display_size: None,
                }))
                .unwrap();
            cx.run_until_parked();
            cx.read(|cx| {
                let view = model.read(cx);
                assert!(Arc::ptr_eq(
                    &view.grid.images[&i].as_ref().unwrap().image,
                    &image
                ));
                assert!(!view.grid.thumbnail_replies.contains_key(&i));
            });
        };
        deliver(&cx, 0); // Selection outside the last visible range.
        deliver(&cx, 1);
        let hidden = notifications.len();
        cx.update_window(window.into(), |_, window, cx| {
            model.update(cx, |v, cx| {
                v.run(&Command::Escape, window, cx);
                assert!(v.video.is_none() && v.grid.shown);
                assert!(v.loupe_base().is_some());
            });
        })
        .unwrap();
        assert_eq!(notifications.len(), hidden + 1);
        deliver(&cx, 2);
        assert_eq!(notifications.len(), hidden + 2);
        cx.update(|cx| {
            model.update(cx, |v, cx| {
                v.grid.shown = false;
                v.grid.thumbnail_motion();
                v.start_video(clip, true, cx);
                assert!(v.video.is_some() && v.gallery_video);
            });
        });
        let gallery = notifications.len();
        deliver(&cx, 3);
        assert_eq!(notifications.len(), gallery + 1);
        cx.quit();
        assert!(app.shutdown(Duration::from_secs(3)));
        assert_eq!(hidden, 0);
    }

    #[test]
    fn finishing_delete_retains_the_selected_texture_and_viewport_in_both_modes() {
        for shown in [false, true] {
            let mut session = crate::workspace::Session::default();
            session.add(["a.jpg", "b.jpg", "c.jpg"].map(PathBuf::from).to_vec());
            let mut grid = Grid {
                shown,
                visible: 0..2,
                epoch: 5,
                ..Default::default()
            };
            let image = crate::app::preview::drawable(image::RgbaImage::new(4, 4));
            grid.images.insert(
                1,
                Some(Thumbnail {
                    image: Arc::clone(&image),
                    display_size: None,
                }),
            );
            session.hide_pending(&["a.jpg".into()]);
            grid.select(&session.visible, 1, false, false);
            session.selected = Some(1);
            grid.retire_hidden(&mut session, std::path::Path::new("a.jpg"))
                .unwrap();
            assert_eq!(grid.visible, 0..2);
            assert_eq!(grid.epoch, 5);
            assert_eq!(grid.shown, shown);
            assert_eq!(grid.targets(&session), [PathBuf::from("b.jpg")]);
            assert!(Arc::ptr_eq(
                &image,
                &grid.images[&1].as_ref().unwrap().image
            ));
            assert!(grid.images[&0].is_none());
        }
    }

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
            shown: true,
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
            grid.next(&[0, 1, 3, 4], 5, None, false),
            Some((3, PreviewPriority::Visible))
        );
    }

    #[test]
    fn snapshot_neighbors_stop_at_missing_pages_in_both_directions() {
        let order = [0, 1, 2, 90_000, 90_001, 90_002, 90_003, 95_000];
        for shown in [false, true] {
            let mut grid = Grid {
                shown,
                tracking_filmstrip: !shown,
                columns: 4,
                visible: 4..6,
                ..Default::default()
            };
            // The entire visible range and both adjacent slots still win.
            for i in [90_001, 90_002, 90_003, 90_000] {
                let priority = if (90_001..90_003).contains(&i) {
                    PreviewPriority::Visible
                } else {
                    PreviewPriority::Nearby
                };
                assert_eq!(grid.next(&order, 3, None, true), Some((i, priority)));
                grid.images.insert(i, None);
            }
            assert_eq!(
                grid.next(&order, 3, None, true),
                Some((0, PreviewPriority::Preload))
            );
            // In a filtered or grouped display, gaps are intentional.
            assert_eq!(
                grid.next(&order, 3, None, false),
                Some((95_000, PreviewPriority::Nearby))
            );
            grid.images.insert(1, None);
            grid.images.insert(2, None);
            assert_eq!(grid.next(&order, 3, None, true), None);
        }
    }

    #[test]
    fn completions_before_layout_cannot_reuse_the_other_views_range() {
        let order: Vec<_> = (0..120).collect();
        for shown in [true, false] {
            let mut grid = Grid {
                shown,
                tracking_filmstrip: !shown,
                visible: 90..110,
                ..Default::default()
            };
            grid.shown = !shown;
            // Even a second completion must not promote a card at the old
            // position or advance its motion. Only the warm prefix may run.
            for i in 0..2 {
                assert!(grid.awaiting_viewport(order.len()));
                assert!(grid.thumbnail_range().is_empty());
                assert_eq!(
                    grid.next(&order, order.len(), None, false),
                    Some((i, PreviewPriority::Preload))
                );
                grid.images.insert(i, None);
            }
            grid.thumbnails
                .started(2, PathBuf::new(), String::new(), PreviewPriority::Preload);
            assert!(
                grid.thumbnails
                    .defer_background(None, grid.awaiting_viewport(order.len()))
            );
            grid.shown = shown;
            assert_eq!(grid.thumbnail_range(), 90..110);
            grid.shown = !shown;
            grid.visible = 3..9;
            grid.thumbnail_motion();
            assert!(!grid.awaiting_viewport(order.len()));
            assert_eq!(
                grid.next(&order, order.len(), None, false),
                Some((3, PreviewPriority::Visible))
            );
        }
    }

    #[test]
    fn absent_rows_and_single_photo_without_a_strip_keep_warming() {
        for (shown, order) in [(true, &[][..]), (false, &[][..]), (false, &[7][..])] {
            let mut grid = Grid {
                shown,
                tracking_filmstrip: shown,
                visible: 0..4,
                ..Default::default()
            };
            assert!(!grid.awaiting_viewport(order.len()));
            grid.thumbnails
                .started(3, PathBuf::new(), String::new(), PreviewPriority::Preload);
            assert!(
                !grid
                    .thumbnails
                    .defer_background(None, grid.awaiting_viewport(order.len()))
            );
            assert_eq!(
                grid.next(order, 10, None, false),
                Some((0, PreviewPriority::Preload))
            );
        }
    }

    #[test]
    fn filmstrip_ignores_reverse_grid_motion_and_keeps_its_two_neighbors() {
        let mut grid = Grid {
            shown: false,
            columns: 4,
            visible: 4..7,
            ..Default::default()
        };
        let now = Instant::now();
        grid.thumbnails.grid_motion.observe(800., 400., now);
        grid.thumbnails.grid_motion.observe(400., 400., now);
        assert!(grid.thumbnails.grid_motion.current(now).unwrap().backward);
        grid.thumbnail_motion();
        let order: Vec<_> = (0..12).collect();
        for index in grid.visible.clone() {
            grid.images.insert(index, None);
        }
        for index in [7, 8, 3, 2] {
            assert_eq!(
                grid.next(&order, 12, None, false),
                Some((index, PreviewPriority::Nearby))
            );
            grid.thumbnails.started(
                index,
                PathBuf::new(),
                String::new(),
                PreviewPriority::Nearby,
            );
        }
        assert!(grid.thumbnails.grid_motion.current(now).is_none());
        assert_eq!(grid.next(&order, 12, None, false), None);
    }

    #[test]
    fn filmstrip_uses_its_own_speed_and_releases_direction_on_grid_return() {
        use std::time::Duration;
        let order: Vec<_> = (0..30).collect();
        for (ms, expected) in [(100, [9, 8, 7, 6]), (10, [9, 8, 15, 16])] {
            let mut grid = Grid {
                shown: false,
                columns: 2,
                visible: 10..15,
                ..Default::default()
            };
            let now = Instant::now();
            let motion = grid.thumbnail_motion();
            motion.observe(1483., 600., now - Duration::from_millis(ms));
            motion.observe(1349., 600., now);
            for index in grid.visible.clone() {
                grid.images.insert(index, None);
            }
            for index in expected {
                assert_eq!(
                    grid.next(&order, order.len(), None, false),
                    Some((index, PreviewPriority::Nearby))
                );
                grid.images.insert(index, None);
            }
            grid.shown = true;
            grid.visible = 18..20;
            grid.thumbnail_motion();
            grid.images.insert(18, None);
            grid.images.insert(19, None);
            assert_eq!(
                grid.next(&order, order.len(), None, false),
                Some((20, PreviewPriority::Nearby))
            );
            assert!(grid.thumbnail_motion().current(now).is_none());
        }
    }

    #[test]
    fn warm_grid_skips_scheduling_until_more_photos_arrive() {
        let mut session = crate::workspace::Session::default();
        session.add(vec!["a.jpg".into(), "b.png".into()]);
        session.filter("jpg".into());
        let mut grid = Grid {
            shown: true,
            ..Default::default()
        };
        grid.images.insert(0, None);
        // All matching cards are warm. The filtered-out photo still needs work.
        assert!(!grid.thumbnails_complete(&session));
        grid.images.insert(1, None);
        assert!(grid.thumbnails_complete(&session));
        session.append(vec!["c.png".into()]);
        assert!(!grid.thumbnails_complete(&session));
        assert_eq!(
            grid.next(
                session.tiles(),
                session.prefix(),
                Some(&session.visible),
                false
            ),
            Some((2, PreviewPriority::Preload))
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
            assert_eq!(grid.next(&order, 10, None, false), Some((i, priority)));
            grid.thumbnails
                .started(i, PathBuf::new(), String::new(), priority);
        }
    }

    #[test]
    fn grid_open_and_inspector_follow_filter_without_forgetting_selection() {
        let mut grid = Grid {
            shown: true,
            visible: 0..1,
            ..Default::default()
        };
        let mut session = crate::workspace::Session::default();
        session.add(vec!["a.jpg".into(), "b.png".into()]);
        assert_eq!(grid.loupe_target(&session), Some(0));
        session.selected = Some(1);
        assert_eq!(grid.loupe_target(&session), Some(1));
        assert!(grid.thumbnail_needs_redraw(&session, 1)); // Seed only.
        grid.viewport = 0..1;
        assert!(!grid.thumbnail_needs_redraw(&session, 1));
        session.filter("missing".into());
        assert_eq!(grid.active_photo(&session), None);
        assert_eq!(grid.loupe_target(&session), None);
        session.filter("jpg".into());
        assert_eq!(grid.active_photo(&session), None);
        assert_eq!(grid.loupe_target(&session), Some(0));
        assert!(!grid.thumbnail_needs_redraw(&session, 1));
        session.filter("png".into());
        assert!(grid.thumbnail_needs_redraw(&session, 1));
        session.filter(String::new());
        assert_eq!(grid.active_photo(&session), Some(session.path(1)));
        assert_eq!(grid.loupe_target(&session), Some(1));
        grid.shown = false;
        grid.thumbnail_motion();
        assert!(grid.thumbnail_needs_redraw(&session, 1)); // Outside the strip.
        grid.shown = true;
        assert!(grid.thumbnail_needs_redraw(&session, 1)); // Old axis.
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
            shown: true,
            visible: 2..4,
            ..Grid::default()
        };
        let visible = [0, 2, 4, 8];
        assert_eq!(
            grid.next(&visible, 10, None, false),
            Some((4, PreviewPriority::Visible))
        );
        grid.images.insert(4, None);
        assert_eq!(grid.next(&visible, 10, None, false).unwrap().0, 8);
        grid.select(&visible, 2, false, false);
        grid.select(&visible, 8, true, false);
        assert_eq!(grid.selected, HashSet::from([2, 4, 8]));
        grid.select(&visible, 4, false, true);
        assert_eq!(grid.selected, HashSet::from([2, 8]));
    }
}
