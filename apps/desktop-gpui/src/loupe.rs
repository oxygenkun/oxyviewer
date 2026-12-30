//! Shared Loupe stage, filmstrip, photo delivery and overlays.
mod controls;
pub(crate) mod video;
use gpui_kit::component::ActiveTheme;
use gpui_kit::{base::InteractiveElementExt as _, component::menu::ContextMenuExt};
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    #[default]
    BottomRight,
}

struct FilmstripResize;

fn focus_frame(estimated: bool) -> Div {
    div()
        .absolute()
        .border_1()
        .border_color(rgb(FOCUS_FRAME))
        .when(estimated, gpui::Styled::border_dashed)
}

// At the preview limit the original may still be larger.
fn below_preview_limit((width, height): (u32, u32)) -> bool {
    width.max(height) < 4096
}

// The desktop stage reserves space around the fitted image. Panning and
// the navigator still use the entire stage once the photo is magnified.
fn fitted_scale(viewport: (f32, f32), image: (u32, u32), scale: f32) -> f32 {
    let width = (viewport.0 - 88.).max(1.);
    let height = (viewport.1 - 56.).max(1.);
    (width / image.0 as f32).min(height / image.1 as f32) * scale
}

fn next_zoom(fit: f32, current: f32) -> Option<f32> {
    [0.2, 1.0]
        .into_iter()
        .find(|&target| target > current.max(fit) + fit * 0.001)
}

fn resolve_relative_scale(requested: f32, limit: f32, offset: (f32, f32)) -> (f32, (f32, f32)) {
    if requested <= limit {
        return (requested, offset);
    }
    let correction = (limit - 1.) / (requested - 1.);
    (limit, (offset.0 * correction, offset.1 * correction))
}

fn zoom_offset(offset: (f32, f32), (x, y): (f32, f32), scale: f32) -> (f32, f32) {
    (x + (offset.0 - x) * scale, y + (offset.1 - y) * scale)
}

// A step that exceeds 400% can change every later anchor and drag. Keep
// only the latest inputs, with their accumulated starting position at Fit.
const MAX_RELATIVE_INPUTS: usize = 128;

pub(super) struct RelativeInput {
    scale: f32,
    offset: (f32, f32),
    motion: RelativeMotion,
}

enum RelativeMotion {
    Step(f32, (f32, f32)),
    Pan(f32, f32),
}

pub(crate) mod focus;
pub(crate) mod full;
mod geometry;
pub(crate) mod probe;
pub(crate) mod region;
pub(crate) mod scroll;
pub(crate) mod warm;

use crate::{
    Viewer,
    loupe::full::{Tile, Update},
    shell::actions::Command,
    ui::components::*,
    ui::theme::*,
    workspace::Columns,
};
use geometry::Frame;
use gpui::{Context, Div, MouseButton, Pixels, Point, div, img, prelude::*, px, rgb};
use oxy_core::{contracts::AssetKind, resources::diagnostics::LoupeStage};
use std::{collections::VecDeque, sync::Arc, time::Instant};

pub(super) enum PendingFactor {
    Actual,
    Percent,
    Step,
}

// Only a draw can establish whether detail is visible in a new viewport.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum ZoomTile {
    #[default]
    AwaitingDraw,
    Hidden,
    Visible,
}

#[derive(Default)]
pub struct Loupe {
    pub size: Option<(u32, u32)>,
    pub tiles: Vec<Tile>,
    pub(super) full_updates: Option<async_channel::Receiver<Update>>,
    // A camera preview is never a stable Photo or a reusable thumbnail.
    pub(crate) interim: Option<Arc<gpui::RenderImage>>,
    pub(crate) paged: Option<region::Paged>,
    #[cfg(any(target_os = "macos", test))]
    pub(crate) retired_fit_texture: Option<gpui::ImageId>,
    pub(crate) prefetched: bool,
    pub(crate) raw_zoom: Option<Box<crate::app::preview::RawZoom>>,
    pub(crate) deferred_neighbors: bool,
    pub(crate) deferred_details: bool,
    pub(crate) original: bool,
    pub started: Option<Instant>,
    pub done: bool,
    pub presented: bool,
    pub(super) zoom_tile: ZoomTile,
    pub error: Option<String>,
    pub base_error: Option<String>,
    pub factor: f32,
    // Steps from Fit can precede both the first frame and the source dimensions.
    pub(super) pending_scale: Option<f32>,
    pub(super) relative_inputs: VecDeque<RelativeInput>,
    // An absolute zoom can follow those steps before the true Fit is known.
    // Keep their multiplier and offset separate from subsequent drag deltas.
    pub(super) pending_fit_center: Option<(f32, (f32, f32))>,
    pub(crate) pending_cycles: usize,
    pub(super) pending_focus: bool,
    pub(super) scale_size: Option<(u32, u32)>,
    // The last displayed image can be a thumbnail without a known source size.
    pub(super) drawn_image: Option<(u32, u32, f32)>,
    pub(super) zoom_anchor: (f32, f32),
    pub(super) pending_factor: Option<PendingFactor>,
    pub offset: (f32, f32),
    pub drag: Option<Point<Pixels>>,
    pub(crate) navigator_drag: Option<Point<Pixels>>,
    pub viewport: (f32, f32),
    pub fit: f32,
    pub ratio: f32,
    pub origin: (f32, f32),
}

impl Loupe {
    pub(crate) fn close_full_updates(&mut self) {
        // The detached UI task still owns a receiver. Close first to stop
        // the worker, then release the bounded queue of never-drawn images
        // even if the sender already closed it.
        if let Some(updates) = self.full_updates.take() {
            updates.close();
            while updates.try_recv().is_ok() {}
        }
    }

    // The filmstrip can refill after the thumbnail arrives but before
    // the next draw resolves Space into a zoom level.
    fn zoom_requested(&self, zoom: bool) -> bool {
        zoom || self.pending_cycles != 0
    }

    fn zoom_tile(&self) -> ZoomTile {
        // Space resolves during layout. A filmstrip completion can run first.
        if self.pending_cycles != 0 {
            ZoomTile::AwaitingDraw
        } else {
            self.zoom_tile
        }
    }

    pub(crate) fn waiting_for_detail(&self, zoom: bool) -> bool {
        // A completed page covers the previous target. Wait for layout to
        // recheck coverage before admitting work for the new viewport.
        let retarget = self.paged.is_some() && self.zoom_tile() == ZoomTile::AwaitingDraw;
        self.zoom_requested(zoom) && (!self.done || retarget)
    }

    pub(crate) fn waiting_for_zoom_tile(&self, zoom: bool) -> bool {
        self.waiting_for_detail(zoom) && self.zoom_tile() != ZoomTile::Visible
    }

    fn initial_jpeg_view(
        &self,
        zoom: bool,
        scale: f32,
        kind: Option<AssetKind>,
    ) -> Option<region::CenteredActual> {
        if kind != Some(AssetKind::Jpeg) {
            return None;
        }
        self.centered_actual(zoom, scale)
    }

    fn centered_actual(&self, zoom: bool, scale: f32) -> Option<region::CenteredActual> {
        // The request can precede resolution of the Fit floor and camera
        // focus. Only a known centered 100% target has predictable bounds.
        if !zoom
            || self.factor != 1.
            || self.offset != (0., 0.)
            || self.zoom_anchor != (0., 0.)
            || self.pending_scale.is_some()
            || self.pending_fit_center.is_some()
            || self.pending_cycles != 0
            || self.pending_focus
            || !matches!(self.pending_factor, None | Some(PendingFactor::Actual))
        {
            return None;
        }
        region::CenteredActual::new(self.viewport, scale)
    }

    // Space resolves later in this draw. Reserve the frame callback now,
    // then check the resolved zoom before requesting the original.
    fn check_original_after_draw(&self, zoom: bool) -> bool {
        self.original && self.zoom_requested(zoom)
    }

    // A RAW Preview and Full have separate projections. A cache entry can
    // advance the normal Full request, never supply pixels without validation.
    fn check_raw_after_draw(
        &self,
        zoom: bool,
        has_thumbnail: bool,
        current: Option<&std::path::Path>,
        warm: &warm::Warm,
    ) -> bool {
        has_thumbnail
            && self.zoom_requested(zoom)
            && current.is_some_and(|path| {
                AssetKind::from_path(path) == Some(AssetKind::Raw)
                    && (self.raw_zoom.is_some() || warm.contains(path))
            })
    }

    // Wait for a drawable thumbnail even when the hint arrived first.
    fn take_prefetch_hint(&mut self, has_thumbnail: bool) -> bool {
        has_thumbnail && std::mem::take(&mut self.prefetched)
    }

    fn draws_base(&self, preview: &Arc<gpui::RenderImage>, size: (u32, u32), zoom: bool) -> bool {
        if self.paged.is_none() {
            return !self.done || self.tiles.is_empty();
        }
        // The layer precedes retargeting. A completed (or failed) request
        // says nothing about coverage after a pan or resize.
        !zoom
            || geometry::can_present_tiles(Some((preview, None)), Some(size))
            || !region::Region::visible(self, size, f32::INFINITY).covered_by(&self.tiles)
    }

    #[cfg(any(target_os = "macos", test))]
    pub(super) fn hidden_fit_for_release(
        &mut self,
        image: &Arc<gpui::RenderImage>,
        zoom: bool,
        warm: &warm::Warm,
    ) -> Option<Arc<gpui::RenderImage>> {
        // Check before resolving input. The navigator can still use Fit on
        // the very draw that consumes an early zoom command.
        if self.retired_fit_texture == Some(image.id)
            || self.zoom_requested(zoom)
            || self.pending_scale.is_some()
            || self.pending_factor.is_some()
            || self.pending_focus
            || self.drag.is_some()
            || self.navigator_drag.is_some()
            || self.paged.is_some()
            || self.error.is_some()
            || self.draws_base(image, self.size?, zoom)
        {
            return None;
        }
        // GPUI 0.3 Metal uses a dedicated texture above 512 on either axis.
        let size = image.size(0);
        if size.width.0.max(size.height.0) <= 512 || !warm.critical_pressure() {
            return None;
        }
        // Keep the CPU image. If the navigator uploads it again, further
        // zoom cycles on this selection should keep that mapping.
        self.retired_fit_texture = Some(image.id);
        Some(Arc::clone(image))
    }

    pub(crate) fn set_page(&mut self, source: Arc<oxy_media::LargeJpeg>) {
        self.size = Some(source.dimensions());
        self.paged = Some(region::Paged::new(source));
    }

    fn intersects(&self, tile: &Tile, zoom: bool) -> bool {
        !zoom
            || self.ratio <= 0.
            || self
                .drawn_image
                .is_none_or(|(_, _, scale)| self.visible_tile_bounds(tile, scale).is_some())
    }

    // Use identical shared edges for delivery notifications and drawing.
    // Snapping the width separately could open gaps between adjacent tiles.
    fn visible_tile_bounds(&self, tile: &Tile, scale: f32) -> Option<(f32, f32, f32, f32)> {
        let (x, y) = self.origin;
        let edge = |v: u32| (v as f32 * self.ratio * scale).round() / scale;
        let (left, top) = (x + edge(tile.x), y + edge(tile.y));
        let (right, bottom) = (x + edge(tile.x + tile.w), y + edge(tile.y + tile.h));
        (right > left
            && bottom > top
            && right > 0.
            && bottom > 0.
            && left < self.viewport.0
            && top < self.viewport.1)
            .then_some((left, top, right, bottom))
    }

    fn scaled_size(&self, (w, h): (u32, u32), zoom: bool, scale: f32) -> (f32, (f32, f32)) {
        let ratio = if zoom { self.factor } else { self.fit } / scale;
        (ratio, (w as f32 * ratio, h as f32 * ratio))
    }

    fn pan_input(&mut self, (x, y): (f32, f32), zoom: bool) {
        if let Some((w, h, scale)) = self.drawn_image {
            let (_, dims) = self.scaled_size((w, h), zoom, scale);
            self.pan(x, y, dims);
        } else if zoom
            && self.pending_cycles == 0
            && (self.pending_scale.is_some() || self.pending_factor.is_some())
        {
            // The empty stage can receive scrolls after zoom. The first
            // layer with known bounds will clamp the accumulated offset.
            self.translate(x, y);
        }
    }

    fn remember_relative(&mut self, motion: RelativeMotion) {
        let Some(scale) = self.pending_scale else {
            return;
        };
        // A continuous drag towards one edge clamps to the same endpoint
        // in one motion. Retain reversals, even on just one axis.
        if let RelativeMotion::Pan(x, y) = motion
            && let Some(RelativeInput {
                motion: RelativeMotion::Pan(dx, dy),
                ..
            }) = self.relative_inputs.back_mut()
            && *dx * x >= 0.
            && *dy * y >= 0.
            && (*dx + x).is_finite()
            && (*dy + y).is_finite()
        {
            *dx += x;
            *dy += y;
            return;
        }
        if self.relative_inputs.len() == MAX_RELATIVE_INPUTS {
            self.relative_inputs.pop_front();
        }
        self.relative_inputs.push_back(RelativeInput {
            scale,
            offset: self.offset,
            motion,
        });
    }

    fn translate(&mut self, x: f32, y: f32) {
        if x == 0. && y == 0. {
            return;
        }
        let offset = (self.offset.0 + x, self.offset.1 + y);
        if !offset.0.is_finite() || !offset.1.is_finite() {
            return;
        }
        self.remember_relative(RelativeMotion::Pan(x, y));
        self.pending_focus = false;
        self.zoom_anchor = (0., 0.);
        self.offset = offset;
    }

    fn clamped_offset(&self, offset: (f32, f32), dimensions: (f32, f32)) -> (f32, f32) {
        let axis = |offset: f32, edge: f32, view: f32| {
            let max = ((edge - view) / 2.).max(0.);
            offset.clamp(-max, max)
        };
        (
            axis(offset.0, dimensions.0, self.viewport.0),
            axis(offset.1, dimensions.1, self.viewport.1),
        )
    }

    fn pan(&mut self, x: f32, y: f32, dimensions: (f32, f32)) {
        let previous = self.offset;
        self.translate(x, y);
        if self.pending_factor.is_some() {
            // Drag and scroll are in logical pixels. Only the first source
            // layer can bound their displacement for a pending pixel zoom.
            return;
        }
        self.offset = self.clamped_offset(self.offset, dimensions);
        if self.offset != previous {
            self.zoom_tile = ZoomTile::AwaitingDraw;
        }
    }

    fn center_region(&mut self, r: &focus::Region, size: (u32, u32), ratio: f32) {
        let dims = (size.0 as f32 * ratio, size.1 as f32 * ratio);
        self.pan(
            (0.5 - r.x - r.w / 2.) * dims.0,
            (0.5 - r.y - r.h / 2.) * dims.1,
            dims,
        );
    }

    #[cfg(any(test, feature = "quality-check"))]
    pub fn layer(
        &mut self,
        preview: Option<&Arc<gpui::RenderImage>>,
        size: (u32, u32),
        zoom: bool,
        viewport: (f32, f32),
        scale: f32,
        fit: f32,
    ) -> (Div, (f32, f32)) {
        self.viewport = viewport;
        self.layer_in_viewport(preview, size, zoom, scale, fit, drop)
    }

    fn layer_in_viewport(
        &mut self,
        preview: Option<&Arc<gpui::RenderImage>>,
        (w, h): (u32, u32),
        zoom: bool,
        scale: f32,
        fit: f32,
        release: impl FnMut(Tile),
    ) -> (Div, (f32, f32)) {
        self.fit = fit;
        if let Some(multiplier) = self.pending_scale {
            self.factor = self.fit * multiplier.max(1.);
        }
        let (ratio, dims) = self.scaled_size((w, h), zoom, scale);
        self.drawn_image = Some((w, h, scale));
        let (width, area_h) = self.viewport;
        let offset = if !zoom && self.pending_factor.is_some() {
            // Center the fitted thumbnail without clamping a pending source-pixel zoom.
            (0., 0.)
        } else {
            self.pan(0., 0., dims);
            self.offset
        };
        let x = (((width - dims.0) * 0.5 + offset.0) * scale).round() / scale;
        let y = (((area_h - dims.1) * 0.5 + offset.1) * scale).round() / scale;
        self.ratio = ratio;
        self.origin = (x, y);
        self.apply_ready_region(zoom, release);
        // Reuse the crop and viewport checks from this draw. A merged tile
        // can be hidden, and the filmstrip can refill between draws.
        let (layer, visible_tile) = image_layer(self, preview, (w, h), dims, scale, zoom);
        self.zoom_tile = if zoom && visible_tile {
            ZoomTile::Visible
        } else {
            ZoomTile::Hidden
        };
        (layer, dims)
    }

    pub fn reset(&mut self) {
        self.factor = 1.;
        self.zoom_tile = ZoomTile::AwaitingDraw;
        self.pending_scale = None;
        self.relative_inputs.clear();
        self.pending_fit_center = None;
        self.pending_cycles = 0;
        self.pending_focus = false;
        self.pending_factor = None;
        self.offset = (0., 0.);
        self.zoom_anchor = (0., 0.);
        self.drag = None;
        self.navigator_drag = None;
    }

    // Preserve the source point under the viewport center for the percentage
    // field, Actual and keyboard steps. An unresolved source waits for layout.
    fn set_factor(&mut self, factor: f32, zoom: bool) {
        let previous = self.factor;
        let offset = self.offset;
        let relative = self.pending_scale;
        let inputs = std::mem::take(&mut self.relative_inputs);
        let center = self.pending_fit_center;
        self.reset();
        self.factor = factor;
        if !zoom {
            return;
        }
        self.relative_inputs = inputs;
        if let Some(scale) = relative {
            self.pending_fit_center = Some((scale, offset));
        } else if previous > 0. {
            self.pending_fit_center = center;
            self.offset = (offset.0 * factor / previous, offset.1 * factor / previous);
            if self.scale_size.is_some() {
                self.pan_input((0., 0.), true);
            }
        }
    }

    pub fn set_actual(&mut self, zoom: bool) {
        self.set_factor(1., zoom);
        self.pending_factor = self.scale_size.is_none().then_some(PendingFactor::Actual);
    }

    pub fn set_percent(&mut self, value: f32, zoom: &mut bool) {
        let enlarge = self.scale_size.is_none() || value > self.fit;
        self.set_factor(if enlarge { value } else { self.fit }, *zoom && enlarge);
        self.pending_factor = self.scale_size.is_none().then_some(PendingFactor::Percent);
        *zoom = enlarge;
    }

    fn step(&mut self, ratio: f32, zoom: bool, anchor: (f32, f32)) -> bool {
        self.pending_cycles = 0;
        self.pending_focus = false;
        // Until a frame exists, use units of Fit for both sides of the
        // transform. Even the first gesture has a meaningful stage anchor.
        let relative = self.scale_size.is_none() && (!zoom || self.pending_scale.is_some());
        let (old, floor) = if relative {
            (self.pending_scale.unwrap_or(1.), 1.)
        } else {
            (
                if zoom { self.factor } else { self.fit },
                if self.scale_size.is_some() {
                    self.fit
                } else {
                    0.
                },
            )
        };
        // Even the largest representable source fitted to a single pixel
        // needs no greater multiplier at 400%.
        let ceiling = if relative {
            4. * u32::MAX as f32
        } else {
            floor.max(4.)
        };
        let next = (old * ratio).clamp(floor, ceiling);
        // A +/− pair can land one float above Fit. Exit zoom here so
        // paged JPEGs cancel the region instead of decoding the center.
        // A zero floor means an explicit target still awaits source pixels.
        if floor > 0. && next <= floor.next_up() {
            self.reset();
            self.factor = self.fit;
            return false;
        }
        let offset = zoom_offset(self.offset, anchor, next / old);
        if !offset.0.is_finite() || !offset.1.is_finite() {
            return zoom;
        }
        if next != old || self.offset != offset {
            self.zoom_tile = ZoomTile::AwaitingDraw;
        }
        if relative {
            self.remember_relative(RelativeMotion::Step(ratio, anchor));
            self.pending_scale = Some(next);
            self.factor = self.fit * next;
        } else {
            // A step from Actual or a percentage needs the real Fit floor.
            self.pending_factor = self.scale_size.is_none().then_some(PendingFactor::Step);
            self.factor = next;
        }
        self.offset = offset;
        self.zoom_anchor = anchor;
        // Further zooms or pans can arrive before layout. They must start
        // from the same clamped center as after an intervening draw.
        self.pan_input((0., 0.), true);
        true
    }

    fn clamp_relative(&self, offset: (f32, f32), size: (u32, u32), scale: f32) -> (f32, f32) {
        if self.viewport.0 <= 0. || self.viewport.1 <= 0. {
            return offset;
        }
        let ratio = fitted_scale(self.viewport, size, 1.) * scale;
        self.clamped_offset(offset, (size.0 as f32 * ratio, size.1 as f32 * ratio))
    }

    fn resolve_relative(
        &mut self,
        size: (u32, u32),
        requested: f32,
        offset: (f32, f32),
    ) -> (f32, (f32, f32)) {
        let limit = (4. / self.fit).max(1.);
        let inputs = std::mem::take(&mut self.relative_inputs);
        let Some(first) = inputs.front() else {
            return resolve_relative_scale(requested, limit, offset);
        };
        if requested <= limit && inputs.iter().all(|input| input.scale <= limit) {
            return (requested, offset);
        }
        // Start from the first zoom, or the accumulated prefix if the
        // source took unusually long. Clamp before each subsequent input.
        let (mut scale, mut offset) = resolve_relative_scale(first.scale, limit, first.offset);
        for input in inputs {
            offset = self.clamp_relative(offset, size, scale);
            match input.motion {
                RelativeMotion::Step(ratio, anchor) => {
                    let next = (scale * ratio).clamp(1., limit);
                    if next <= 1_f32.next_up() {
                        scale = 1.;
                        offset = (0., 0.);
                    } else {
                        offset = zoom_offset(offset, anchor, next / scale);
                        scale = next;
                    }
                }
                RelativeMotion::Pan(x, y) => {
                    offset.0 += x;
                    offset.1 += y;
                }
            }
        }
        (scale, offset)
    }

    // Resolve before drawing so a thumbnail alone cannot choose pixel steps.
    fn resolve_input(&mut self, fit: f32, size: Option<(u32, u32)>, zoom: &mut bool) {
        self.fit = fit;
        let previous = std::mem::replace(&mut self.scale_size, size);
        let Some(size) = size else { return };
        // A camera preview and Full can cover the same upright crop at
        // different pixel dimensions. Keep the normalized point under the
        // last gesture (or the center after panning) until layer clamps it.
        if *zoom
            && let Some(old) = previous
            && old != size
            && oxy_media::preview_aspect_matches(old, size)
        {
            let (x, y) = self.zoom_anchor;
            self.offset.0 = x + (self.offset.0 - x) * size.0 as f32 / old.0 as f32;
            self.offset.1 = y + (self.offset.1 - y) * size.1 as f32 / old.1 as f32;
        }
        if let Some(requested) = self.pending_scale.take() {
            let (applied, offset) = self.resolve_relative(size, requested, self.offset);
            self.offset = offset;
            self.factor = fit * applied;
            *zoom = applied > 1.;
        } else if let Some((requested, offset)) = self.pending_fit_center.take() {
            let (applied, offset) = self.resolve_relative(size, requested, offset);
            // A switch before the first draw skipped the relative layer's
            // pan limits. Clamp in logical pixels before changing zoom modes.
            let offset = self.clamp_relative(offset, size, applied);
            let previous = fit * applied;
            self.offset.0 += offset.0 * self.factor / previous;
            self.offset.1 += offset.1 * self.factor / previous;
        }
        let at_fit = match self.pending_factor.take() {
            Some(PendingFactor::Step) => self.factor <= fit.next_up(),
            Some(PendingFactor::Percent) => self.factor <= fit,
            // Actual stays at 100% even when the source is smaller than Fit.
            Some(PendingFactor::Actual) | None => false,
        };
        if at_fit {
            self.factor = fit;
            self.offset = (0., 0.);
            self.zoom_anchor = (0., 0.);
            *zoom = false;
        }
        if self.pending_cycles == 0 {
            return;
        }
        let current = if *zoom { self.factor } else { fit };
        let mut target = next_zoom(fit, current);
        for _ in 1..self.pending_cycles {
            target = next_zoom(fit, target.unwrap_or(fit));
        }
        self.reset();
        *zoom = target.is_some();
        if let Some(target) = target {
            self.factor = target;
            self.pending_focus = true;
        }
    }

    // A Full session can establish the scale before an aligned frame or
    // camera metadata arrives. Apply the cycle's focus once both are ready.
    fn take_focus_target(&mut self, ready: bool) -> Option<f32> {
        if !ready || self.scale_size.is_none() || !self.pending_focus {
            return None;
        }
        self.pending_focus = false;
        Some(self.factor)
    }
}

// The preview fills unfinished regions only. Painting it below transparent full
// pixels would composite their alpha twice.
fn image_layer(
    loupe: &Loupe,
    preview: Option<&Arc<gpui::RenderImage>>,
    size: (u32, u32),
    dims: (f32, f32),
    scale: f32,
    zoom: bool,
) -> (Div, bool) {
    use gpui::{ObjectFit, StyledImage};
    let mut layer = div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .bg(photo_matte());
    let (x, y) = loupe.origin;
    let snap = |v: f32| (v * scale).round() / scale;
    let paged = loupe.paged.is_some();
    if let Some(preview) = preview
        && loupe.draws_base(preview, size, zoom)
    {
        let fit = geometry::base_fit(preview, size);
        let aligned = matches!(fit, ObjectFit::Fill);
        layer = layer.child(
            img(Arc::clone(preview))
                .object_fit(fit)
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(snap(dims.0)))
                .h(px(snap(dims.1))),
        );
        // Partial tiles cannot be registered to an unverified crop.
        if !aligned || (paged && !zoom) {
            return (layer, false);
        }
    }
    let mut visible_tile = false;
    let layer = layer.children(loupe.tiles.iter().filter_map(|tile| {
        let (tx, ty, r, b) = loupe.visible_tile_bounds(tile, scale)?;
        visible_tile = true;
        Some(
            img(Arc::clone(&tile.image))
                .object_fit(ObjectFit::Fill)
                .when(!loupe.done, |d| d.bg(photo_matte()))
                .absolute()
                .left(px(tx))
                .top(px(ty))
                .w(px(r - tx))
                .h(px(b - ty)),
        )
    }));
    (layer, visible_tile)
}

impl Viewer {
    pub(crate) fn release_interim(&mut self, cx: &mut Context<Self>) {
        if let Some(image) = self.loupe.interim.take() {
            cx.drop_image(image, None);
        }
    }

    pub fn reset_loupe(&mut self, cx: &mut Context<Self>) {
        self.loupe.close_full_updates();
        self.release_interim(cx);
        self.video = None;
        self.gallery_video = false;
        for tile in self.loupe.tiles.drain(..) {
            cx.drop_image(tile.image, None);
        }
        self.loupe = Loupe {
            factor: 1.,
            ..Loupe::default()
        };
        self.zoom = false;
    }

    fn predecode(&self) {
        let ready = !self.smoke
            && !self.grid.shown
            && self.session.position().is_some()
            && self.loupe.done
            && self.loupe.error.is_none();
        let mut offsets =
            oxy_core::resources::neighbors::offsets(ready, self.backward, self.layout.prefetch)
                .peekable();
        if offsets.peek().is_none() {
            return;
        }
        let candidates: Vec<_> = offsets
            .map_while(|delta| self.session.neighbor(delta))
            .map(|i| {
                let hint = self
                    .grid
                    .images
                    .get(&i)
                    .and_then(Option::as_ref)
                    .and_then(|t| t.display_size);
                (self.session.path(i).to_owned(), hint)
            })
            .collect();
        let paths: Vec<_> = candidates.iter().map(|(path, _)| path.clone()).collect();
        let generation = self.services.warm.begin(&paths);
        let _ = self
            .services
            .neighbors
            .force_send(Some(crate::app::services::NeighborBatch {
                id: self.count,
                candidates,
                sharpen: self.layout.sharpen,
                generation,
            }));
    }

    fn selected_thumbnail(&self) -> Option<&crate::browsing::grid::Thumbnail> {
        self.grid.images.get(&self.session.selected?)?.as_ref()
    }

    pub(crate) fn loupe_options(&self) -> oxy_core::resources::service::LoupeOptions {
        oxy_core::resources::service::LoupeOptions {
            has_thumbnail: self.selected_thumbnail().is_some(),
            standalone: self.session.len() == 1 && !self.grid.shown,
            display_sharpening: std::env::var_os("OXY_GPUI_HIF_SHARPEN")
                .map_or(self.layout.sharpen, |v| v == "1"),
        }
    }

    fn can_start_full(&self) -> bool {
        self.loupe.started.is_none() && (!self.smoke || self.full_smoke)
    }

    // A previous draw already had a base and requested centered detail.
    // Recheck visibility and input before using that draw's scale. Leave
    // small originals and prepared overlap to their usual draw paths.
    pub(crate) fn resume_jpeg_zoom(&mut self, size: (u32, u32), cx: &mut Context<Self>) {
        if self.zoom
            && !self.grid.shown
            && self.video.is_none()
            && self.can_start_full()
            && !below_preview_limit(size)
            && let Some((_, _, scale)) = self.loupe.drawn_image
            && self.session.current().and_then(AssetKind::from_path) == Some(AssetKind::Jpeg)
            && self.loupe.centered_actual(self.zoom, scale).is_some()
            && self.services.waiting_for_fit(self.count)
        {
            self.request_full(scale, cx);
        }
    }

    fn begin_full(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        // Full can finish behind the grid or a standalone player. Only
        // the first draw on return starts the deferred neighbor batch.
        if std::mem::take(&mut self.loupe.deferred_neighbors) {
            self.predecode();
        }
        if !self.can_start_full() {
            return;
        }
        let Some(photo) = &self.photo else {
            // Give the thumbnail or embedded preview its first frame before
            // starting a second decode. Fit can still win.
            let has_thumbnail = self.selected_thumbnail().is_some();
            let zoom_original = self.loupe.check_original_after_draw(self.zoom)
                && (has_thumbnail || self.loupe.interim.is_some());
            let zoom_raw = self.loupe.check_raw_after_draw(
                self.zoom,
                has_thumbnail,
                self.session.current(),
                &self.services.warm,
            );
            let needs_zoom = zoom_original || zoom_raw;
            let prefetched = !needs_zoom && self.loupe.take_prefetch_hint(has_thumbnail);
            if needs_zoom || prefetched {
                let id = self.count;
                cx.on_next_frame(window, move |view, window, cx| {
                    let can_draw = view.selected_thumbnail().is_some()
                        || (zoom_original && view.loupe.interim.is_some());
                    if view.count != id
                        || (needs_zoom && !view.zoom)
                        || view.error.is_some()
                        || view.loupe.started.is_some()
                        || !can_draw
                    {
                        return;
                    }
                    // A grid or standalone player can cover this same photo
                    // between frames. Return its one-shot hint for the next draw.
                    if view.grid.shown || view.video.is_some() {
                        view.loupe.prefetched |= prefetched;
                        return;
                    }
                    // A neighbor can finish between this draw and its callback.
                    // A previously issued RAW hint still owns its source check.
                    let ready = if let Some(hint) = view.loupe.raw_zoom.take() {
                        zoom_raw
                            && view.photo.is_none()
                            && view.services.prepare_raw_zoom(id, *hint)
                    } else {
                        zoom_original
                            || view
                                .session
                                .current()
                                .is_some_and(|path| view.services.warm.contains(path))
                    };
                    if ready {
                        view.request_full(window.scale_factor(), cx);
                    }
                });
            }
            return;
        };
        if matches!(
            self.session.current().and_then(AssetKind::from_path),
            Some(AssetKind::Jpeg | AssetKind::Png | AssetKind::Webp)
        ) && below_preview_limit(photo.size)
        {
            self.loupe.started = Some(Instant::now());
            self.loupe.done = true;
            self.loupe.size = Some(photo.size);
            LoupeStage::OriginalAsFull.record(self.count);
            self.predecode();
            return;
        }
        self.request_full(window.scale_factor(), cx);
    }

    fn request_full(&mut self, scale: f32, cx: &mut Context<Self>) {
        let started = Instant::now();
        let kind = self.session.current().and_then(AssetKind::from_path);
        let initial = self.loupe.initial_jpeg_view(self.zoom, scale, kind);
        if kind == Some(AssetKind::Tiff) {
            // A direct strip may be ready before the first post-request draw.
            // Later draws can still clear this hint until tile delivery begins.
            self.services
                .update_upgrade_view(self.count, self.loupe.centered_actual(self.zoom, scale));
        }
        let updates = self.services.full_with(self.loupe_options(), initial);
        self.receive_full(started, updates, cx);
    }

    pub(crate) fn receive_full(
        &mut self,
        started: Instant,
        updates: async_channel::Receiver<Update>,
        cx: &mut Context<Self>,
    ) {
        self.loupe.started = Some(started);
        self.loupe.full_updates = Some(updates.clone());
        let id = self.count;
        cx.spawn(async move |this, cx| {
            while let Ok(update) = updates.recv().await {
                let live = this.update(cx, |view, cx| {
                    if id != view.count
                        || view
                            .loupe
                            .full_updates
                            .as_ref()
                            .is_none_or(|rx| !rx.same_channel(&updates))
                    {
                        return false;
                    }
                    if view.merge_full_batch(update, &updates, cx) {
                        view.notify_delivery(cx);
                    }
                    view.loupe.full_updates.is_some()
                });
                if !matches!(live, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    // A frame triggered by input or metadata can beat the Full task. Both
    // consumers run on the UI thread. Take one ready batch in channel order,
    // without waiting, queuing another frame or losing the async wakeup.
    fn take_zoom_batch(&mut self, cx: &mut Context<Self>) {
        if self.loupe.zoom_requested(self.zoom)
            && let Some(updates) = &self.loupe.full_updates
            && let Ok(update) = updates.try_recv()
        {
            self.merge_full_batch(update, &updates.clone(), cx);
        }
    }

    fn merge_full_batch(
        &mut self,
        update: Update,
        updates: &async_channel::Receiver<Update>,
        cx: &mut Context<Self>,
    ) -> bool {
        let id = self.count;
        // Standalone playback covers the photo. Still merge all updates
        // and wake on completion for errors and hidden texture retirement.
        let showing_photo = !self.grid.shown && self.video.is_none();
        let mut repaint = false;
        let mut visible_tile = false;
        // Coalesce a bounded burst without draining a producer indefinitely.
        for update in std::iter::once(update)
            .chain(std::iter::from_fn(|| updates.try_recv().ok()))
            .take(6)
        {
            match update {
                Update::Paged(source) => {
                    self.loupe.set_page(source);
                    repaint = showing_photo;
                }
                Update::Begin(w, h) => {
                    self.loupe.size = Some((w, h));
                    repaint = showing_photo;
                }
                Update::Pixels(tile) => {
                    if showing_photo && !repaint && !visible_tile {
                        visible_tile = self.loupe.intersects(&tile, self.zoom);
                    }
                    self.loupe.tiles.push(tile);
                    if self.loupe.tiles.len() == 1 {
                        LoupeStage::FirstTileMerged.record(id);
                    }
                    if let Some(probe) = &mut self.zoom_probe {
                        probe.observe_full_tile(id, &self.loupe);
                    }
                }
                Update::Finished(result) => {
                    self.loupe.full_updates = None;
                    // A draw may consume completion while the task is waiting.
                    updates.close();
                    if self.loupe.paged.is_none() || result.is_err() {
                        self.loupe.done = true;
                    }
                    repaint = !self.grid.shown;
                    if result.is_ok() && self.loupe.paged.is_none() {
                        LoupeStage::FullMerged.record(id);
                        if self.grid.shown || self.video.is_some() {
                            self.loupe.deferred_neighbors = true;
                        } else {
                            self.predecode();
                        }
                    }
                    if let Err(e) = result {
                        eprintln!("Full image unavailable: {e}");
                        for tile in self.loupe.tiles.drain(..) {
                            cx.drop_image(tile.image, None);
                        }
                        self.loupe.paged = None;
                        self.loupe.size = None;
                        self.loupe.error = Some(e);
                        self.error = self.loupe.base_error.take();
                    }
                    break;
                }
            }
        }
        // An unaligned preview hides partial tiles until Finished.
        repaint || (visible_tile && geometry::can_present_tiles(self.loupe_base(), self.loupe.size))
    }

    pub fn can_zoom(&self) -> bool {
        self.photo.is_some() || (self.session.selected.is_some() && self.error.is_none())
    }

    pub fn zoom_by(&mut self, ratio: f32) {
        self.zoom_around(ratio, (0., 0.));
    }

    fn zoom_around(&mut self, ratio: f32, anchor: (f32, f32)) {
        if !self.can_zoom() || !ratio.is_finite() || ratio <= 0. {
            return;
        }
        self.zoom = self.loupe.step(ratio, self.zoom, anchor);
    }

    fn center_focus(&mut self, frame: &Frame, scale: f32) {
        if let Some(target) = self
            .loupe
            .take_focus_target(frame.can_focus && self.details.is_some())
            && let Some(Ok(details)) = &self.details
            && let Some(info) = &details.focus_info
        {
            let size = frame.size;
            if let Some(r) = focus::regions(info, size, details.width.zip(details.height)).first() {
                self.loupe.center_region(r, size, target / scale);
            }
        }
    }

    pub fn zoom_label(&self) -> String {
        // A temporary thumbnail is smaller than the source. Its display scale
        // is not the photo's fit percentage.
        if self.loupe.pending_scale.is_some()
            || (!self.zoom
                && self.photo.is_none()
                && self.loupe.size.is_none()
                && self.metadata_size().is_none())
        {
            return self.layout.text("Fit").into();
        }
        let factor = if self.zoom {
            self.loupe.factor
        } else {
            self.loupe.fit
        };
        if factor > 0. {
            format!("{:.0}%", factor * 100.)
        } else {
            self.layout.text("Fit").into()
        }
    }

    pub(crate) fn loupe_base(&self) -> Option<geometry::Base<'_>> {
        if let Some(photo) = &self.photo {
            return Some((&photo.image, photo.display_size));
        }
        if self.error.is_some() {
            return None;
        }
        if let Some(thumb) = self.selected_thumbnail() {
            return Some((&thumb.image, thumb.display_size));
        }
        Some((self.loupe.interim.as_ref()?, None))
    }

    fn metadata_size(&self) -> Option<(u32, u32)> {
        self.details
            .as_ref()?
            .as_ref()
            .ok()
            .and_then(|details| details.width.zip(details.height))
            .filter(|&(w, h)| w > 0 && h > 0)
    }

    fn loupe_frame(&self) -> Option<Frame> {
        Frame::resolve(
            self.loupe_base(),
            &self.loupe,
            self.metadata_size(),
            self.session.current().and_then(AssetKind::from_path),
        )
    }

    pub fn loupe_view(
        &mut self,
        cols: Columns,
        height: f32,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let width = cols.center;
        let show_strip = self.session.visible.len() > 1 && (!self.smoke || self.full_smoke);
        // Keep the floating controls inside the native stage even with a
        // maximized filmstrip and large accessibility text.
        let min_stage = if self.video.is_some() {
            96. * (f32::from(self.layout.font_percent) / 100.).max(1.)
        } else {
            96.
        };
        let strip_height = self
            .layout
            .filmstrip_height
            .min((height - min_stage).max(84.));
        let area_h = (height - if show_strip { strip_height } else { 0. }).max(1.);
        let stage = if let Some(video) = &self.video {
            let (previous, next) = if self.snapshot_grid()
                && let Some(index) = self.session.selected
            {
                (index > 0, index + 1 < self.library.total)
            } else {
                (
                    self.session.neighbor(-1).is_some(),
                    self.session.neighbor(1).is_some(),
                )
            };
            video.update(cx, |player, _| player.gallery(width, previous, next));
            div().flex_1().min_h_0().child(video.clone())
        } else {
            self.photo_stage(cols, area_h, window, cx)
        };
        if !show_strip {
            let removed_strip = self.clear_hidden_filmstrip();
            // A filter can leave the loupe without a filmstrip. If the last
            // thumbnail finished during zoom, this draw resumes the cursor.
            // Reorder pending work once when the old viewport disappears.
            if !self.smoke
                && self.session.len() > 1
                && (removed_strip || self.grid.thumbnail_replies.is_empty())
                && !self.grid.thumbnails_complete(&self.session)
            {
                self.pump(cx);
            }
            self.summaries(cx);
        }
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(stage)
            .when(show_strip, |d| {
                let strip = self.filmstrip(width, strip_height, window, cx);
                d.child(
                    strip.child(
                        gpui_kit::base::resize_handle("resize-filmstrip", gpui::Axis::Vertical)
                            .on_drag(FilmstripResize, |_, _, _, cx| cx.new(|_| gpui::Empty))
                            .tab_stop(true)
                            .tab_index(0)
                            .aria_label(self.layout.text("Resize filmstrip"))
                            .on_double_click(cx.listener(|v, _, _, cx| {
                                v.layout.adjust_size(None, "reset");
                                cx.notify();
                            }))
                            .on_key_down(cx.listener(|v, e: &gpui::KeyDownEvent, _, cx| {
                                if v.layout.adjust_size(None, &e.keystroke.key) {
                                    cx.stop_propagation();
                                    cx.notify();
                                }
                            })),
                    ),
                )
                .on_drag_move(cx.listener(
                    |view, event: &gpui::DragMoveEvent<FilmstripResize>, _, cx| {
                        let next = f32::from(event.bounds.bottom() - event.event.position.y);
                        view.layout.filmstrip_height = next.round().clamp(84., 300.);
                        cx.notify();
                    },
                ))
            })
    }

    fn photo_stage(
        &mut self,
        cols: Columns,
        area_h: f32,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let width = cols.center;
        self.loupe.viewport = (width, area_h);
        self.take_zoom_batch(cx);
        self.begin_full(window, cx);
        if self.loupe.interim.is_some() && self.selected_thumbnail().is_some() {
            self.release_interim(cx);
        }
        let scale = window.scale_factor();
        let invert_focus = window.modifiers().alt;
        let mut dimensions = None;
        let frame = self.loupe_frame();
        let canvas = if let Some(frame) = &frame {
            let (w, h) = frame.size;
            let fit = fitted_scale(self.loupe.viewport, frame.size, scale);
            let ready = self.photo.is_some() || frame.has_source_size;
            self.loupe
                .resolve_input(fit, ready.then_some(frame.size), &mut self.zoom);
            self.center_focus(frame, scale);
            let zoom = self.zoom && (ready || self.loupe.pending_scale.is_some());
            let (layer, dims) = self.loupe.layer_in_viewport(
                frame.image.as_ref(),
                (w, h),
                zoom,
                scale,
                fit,
                |tile| cx.drop_image(tile.image, None),
            );
            if let Some(probe) = &mut self.zoom_probe {
                probe.observe_layer(self.count, &self.loupe, frame, zoom, self.photo.is_some());
            }
            self.refresh_region(cx);
            dimensions = Some(dims);
            let mut layer = layer;
            let kind = self.session.current().and_then(AssetKind::from_path);
            // A TIFF strip can still prioritize unread tiles after Begin.
            // Artifact upgrades take just one snapshot before delivery.
            // A JPEG waiting for Fit may borrow the color helper only
            // while an explicit centered zoom has a drawable base.
            let waiting_for_fit = kind == Some(AssetKind::Jpeg)
                && self.photo.is_none()
                && self.loupe.started.is_none();
            let upgrading = self.loupe.started.is_some()
                && (kind == Some(AssetKind::Tiff)
                    || (kind == Some(AssetKind::Raw) && self.loupe.size.is_none()));
            if (waiting_for_fit || upgrading) && !self.loupe.done {
                self.services
                    .update_upgrade_view(self.count, self.loupe.centered_actual(zoom, scale));
            }
            if kind == Some(AssetKind::Raw) {
                let (x, y) = self.loupe.origin;
                layer = layer.child(
                    div()
                        .absolute()
                        .left(px(x + 6.))
                        .top(px(y + 6.))
                        .bg(cx.theme().over_photo())
                        .rounded(cx.theme().radius_tokens().sm)
                        .text_size(BADGE)
                        .px_1()
                        .child("RAW"),
                );
            }
            if self.layout.focus_boxes != invert_focus
                && frame.can_focus
                && let Some(Ok(details)) = &self.details
                && let Some(focus) = &details.focus_info
            {
                let regions =
                    crate::loupe::focus::regions(focus, (w, h), details.width.zip(details.height));
                let (x, y) = self.loupe.origin;
                layer = layer.children(regions.into_iter().map(|r| {
                    focus_frame(r.synthetic)
                        .left(px(x + r.x * dims.0))
                        .top(px(y + r.y * dims.1))
                        .w(px(r.w * dims.0))
                        .h(px(r.h * dims.1))
                }));
            }
            layer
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
                            view.loupe
                                .pan_input((delta.x.into(), delta.y.into()), view.zoom);
                            view.loupe.drag = Some(event.position);
                            cx.notify();
                        }
                    }),
                )
        } else {
            self.loupe.drawn_image = None;
            self.empty_canvas(cx.theme())
        };
        let center = (cols.left + width * 0.5, HEADER + area_h * 0.5);
        let canvas = self.loupe_scroll_events(canvas, center, cx);
        let canvas = if let Some(i) = self.session.selected {
            canvas
                .context_menu(self.photo_menu(i, cx))
                .into_any_element()
        } else {
            canvas.into_any_element()
        };
        div()
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .flex_1()
            .overflow_hidden()
            .child(canvas)
            .when(self.can_zoom(), |d| {
                d.when_some(
                    dimensions
                        .zip(frame)
                        .and_then(|(dims, frame)| self.navigator(dims, frame, cx)),
                    ParentElement::child,
                )
                .child(self.zoom_controls(window, cx))
            })
            .when_some(
                self.session.selected.filter(|_| self.layout.loupe_metadata),
                |d, i| {
                    let marks = &self.session.marks[i];
                    d.when(
                        marks.rating > 0 || marks.pick.is_some() || marks.color.is_some(),
                        |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .top(px(12.))
                                    .left(px(14.))
                                    .rounded(cx.theme().radius)
                                    .px_2()
                                    .py_1()
                                    .bg(cx.theme().over_photo())
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .child(badges(marks)),
                            )
                        },
                    )
                },
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_full_updates_releases_queued_tiles_before_the_receiver_runs() {
        let (tx, detached) = async_channel::bounded(full::SMALL_TILE_SLOTS);
        let mut loupe = Loupe {
            full_updates: Some(detached.clone()),
            ..Default::default()
        };
        let mut images = Vec::new();
        for i in 0..full::SMALL_TILE_SLOTS {
            let frame = image::Frame::new(image::RgbaImage::new(512, 512));
            let image = Arc::new(gpui::RenderImage::new([frame]));
            images.push(Arc::downgrade(&image));
            tx.try_send(Update::Pixels(Tile {
                x: (i % 6) as u32 * 512,
                y: (i / 6) as u32 * 512,
                w: 512,
                h: 512,
                image,
            }))
            .unwrap();
        }
        drop(tx);
        assert!(images.iter().all(|image| image.strong_count() == 1));
        loupe.close_full_updates();
        assert!(images.iter().all(|image| image.strong_count() == 0));
        assert!(loupe.full_updates.is_none());
        assert!(matches!(
            detached.try_recv(),
            Err(async_channel::TryRecvError::Closed)
        ));
    }

    #[cfg(feature = "quality-check")]
    #[test]
    fn zoom_draw_merges_a_ready_focus_batch_before_the_receiver_runs() {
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
        let (app, events) = oxy_core::OxyApp::open(profile.paths()).unwrap();
        let app = Arc::new(app);
        let services =
            Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
        let mut cx = gpui::TestAppContext::single();
        cx.update(crate::ui::theme::init);
        let model = cx.update(|cx| {
            cx.new(|cx| {
                let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
                view.smoke = true;
                view.grid.shown = false;
                view.count = 1;
                view.session.selected = view.session.add(vec!["selected.jpg".into()]);
                view.loupe.interim = Some(drawable(image::RgbaImage::new(112, 16)));
                view
            })
        });
        let window = cx.open_window(size(px(1000.), px(600.)), |window, cx| {
            Root::new(model.clone(), window, cx)
        });
        let (tx, rx) = async_channel::bounded(8);
        cx.update_window(window.into(), |_, window, cx| {
            model.update(cx, |view, cx| {
                view.zoom = true;
                view.loupe.factor = 1.;
                view.receive_full(Instant::now(), rx, cx);
                // Trigger the frame with the first of several tag batches.
                // The current photo sorts after the other 512 paths.
                view.management.scan_delivery = Some(Default::default());
                let inbox = &view.services.inbox;
                for i in 0..512 {
                    inbox.tags_changed(format!("other-{i:04}.jpg").into(), None);
                }
                inbox.tags_changed("selected.jpg".into(), None);
                view.services.changes.try_recv().unwrap();
                view.apply_changes(cx);
                assert!(view.management.dirty.contains(&0));
                view.receive_changes(cx).detach();
            });
            assert!(tx.try_send(Update::Begin(1792, 256)).is_ok());
            for column in [3, 0, 1, 2, 4, 5, 6] {
                let tile = Tile {
                    x: column * 256,
                    y: 0,
                    w: 256,
                    h: 256,
                    image: drawable(image::RgbaImage::new(256, 256)),
                };
                assert!(tx.try_send(Update::Pixels(tile)).is_ok());
            }
            window.refresh();
            window.draw(cx).clear(cx);
            let loupe = &model.read(cx).loupe;
            assert_eq!(loupe.tiles.len(), 5);
            assert_eq!(loupe.tiles[0].x, 768);
            assert!(loupe.zoom_tile == ZoomTile::Visible);
            assert!(!loupe.done);
            assert_eq!(tx.len(), 2);
            let view = model.read(cx);
            assert_eq!(view.management.scan_delivery.unwrap().tags, 256);
            assert!(!view.services.changes.is_empty());
            for i in 0..255 {
                view.services
                    .inbox
                    .tags_changed(format!("other-{i:04}.jpg").into(), None);
            }
        })
        .unwrap();
        assert!(tx.try_send(Update::Finished(Ok(()))).is_ok());
        cx.run_until_parked();
        cx.read(|cx| {
            let loupe = &model.read(cx).loupe;
            assert!(loupe.done);
            assert_eq!(loupe.tiles.len(), 7);
            let view = model.read(cx);
            assert_eq!(view.management.scan_delivery.unwrap().tags, 768);
            assert!(view.services.changes.is_empty());
            assert_eq!(
                loupe.tiles.iter().map(|t| t.x / 256).collect::<Vec<_>>(),
                [3, 0, 1, 2, 4, 5, 6]
            );
        });
        assert!(tx.is_closed());

        // Replace the stream without changing the selection. Park the new
        // task first, then let Space consume a terminal batch during layout.
        let (old, stale) = async_channel::bounded(1);
        let (tx, next) = async_channel::bounded(2);
        cx.update(|cx| {
            model.update(cx, |view, cx| {
                view.reset_loupe(cx);
                view.receive_full(Instant::now(), stale, cx);
                view.reset_loupe(cx);
                view.receive_full(Instant::now(), next, cx);
            });
        });
        assert!(matches!(
            old.try_send(Update::Begin(1, 1)),
            Err(async_channel::TrySendError::Closed(_))
        ));
        cx.run_until_parked();
        assert_eq!(old.receiver_count(), 0);
        cx.update(|cx| {
            model.update(cx, |view, cx| {
                assert!(view.loupe.size.is_none());
                assert!(tx.try_send(Update::Begin(32, 16)).is_ok());
                assert!(
                    tx.try_send(Update::Finished(Err("cancelled".into())))
                        .is_ok()
                );
                view.take_zoom_batch(cx);
                assert_eq!(tx.len(), 2);
                view.loupe.pending_cycles = 1;
                view.take_zoom_batch(cx);
                assert!(tx.is_closed() && tx.is_empty());
                assert!(view.loupe.done && view.loupe.full_updates.is_none());
                assert_eq!(view.loupe.error.as_deref(), Some("cancelled"));
                assert!(view.loupe.size.is_none());
            });
        });
        cx.run_until_parked();
        assert_eq!(tx.receiver_count(), 0);
        cx.quit();
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[cfg(feature = "quality-check")]
    #[test]
    fn jpeg_fit_starts_only_a_still_visible_zoom_before_the_next_draw() {
        use crate::{
            app::{
                preview::drawable,
                profile::Profile,
                services::{Request, Services, isolate_preview_registry},
            },
            browsing::grid::Thumbnail,
        };
        use gpui::{AppContext, size};
        use gpui_kit::base::Root;
        use std::time::Duration;

        let _registry = isolate_preview_registry();
        let profile = Profile::new(true).unwrap();
        let (app, events) = oxy_core::OxyApp::open(profile.paths()).unwrap();
        let app = Arc::new(app);
        let services =
            Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
        let path = profile.paths().data_dir.join("selected.jpg");
        image::RgbImage::new(4097, 16).save(&path).unwrap();
        services.select_grid(Request::new(1, path.clone()));
        let mut cx = gpui::TestAppContext::single();
        cx.update(crate::ui::theme::init);
        let fit = (4096, 16);
        let model = cx.update(|cx| {
            cx.new(|cx| {
                let mut v = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
                v.count = 1;
                v.session.selected = v.session.add(vec![path.clone()]);
                v.grid.shown = false;
                v.grid.images.insert(
                    0,
                    Some(Thumbnail {
                        image: drawable(image::RgbaImage::new(512, 2)),
                        display_size: Some((4097, 16).into()),
                    }),
                );
                v.loupe.factor = 1.;
                v.zoom = true;
                v.resume_jpeg_zoom(fit, cx);
                assert!(v.loupe.started.is_none());
                v
            })
        });
        let window = cx.open_window(size(px(1000.), px(600.)), |window, cx| {
            Root::new(model.clone(), window, cx)
        });
        cx.update_window(window.into(), |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            model.update(cx, |v, cx| {
                assert!(v.services.waiting_for_fit(v.count));
                v.resume_jpeg_zoom((4095, 16), cx);
                v.grid.shown = true;
                v.resume_jpeg_zoom(fit, cx);
                v.grid.shown = false;
                v.zoom = false;
                v.resume_jpeg_zoom(fit, cx);
                v.zoom = true;
                v.loupe.offset.0 = 10.;
                v.resume_jpeg_zoom(fit, cx);
                v.loupe.offset.0 = 0.;
                v.open_video(path.with_extension("mp4"), cx);
                v.resume_jpeg_zoom(fit, cx);
                assert!(v.loupe.started.is_none());
                v.run(&Command::Escape, window, cx);
                v.resume_jpeg_zoom(fit, cx);
                let started = v.loupe.started.unwrap();
                assert!(!v.services.waiting_for_fit(v.count));
                v.begin_full(window, cx);
                assert_eq!(v.loupe.started, Some(started));
            });
        })
        .unwrap();
        cx.quit();
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[cfg(feature = "quality-check")]
    #[test]
    fn video_between_thumbnail_and_full_defers_the_prefetch_until_escape() {
        use crate::{
            app::{
                preview::drawable,
                profile::Profile,
                services::{Request, Services, isolate_preview_registry},
            },
            browsing::grid::Thumbnail,
        };
        use gpui::AppContext;
        use std::time::Duration;

        let _registry = isolate_preview_registry();
        let profile = Profile::new(true).unwrap();
        let (app, events) = oxy_core::OxyApp::open(profile.paths()).unwrap();
        let app = Arc::new(app);
        let services =
            Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
        let path = profile.paths().data_dir.join("selected.jpg");
        let pixels = image::RgbImage::new(4096, 8);
        pixels.save(&path).unwrap();
        let generation = services.warm.begin(std::slice::from_ref(&path));
        services.warm.put(
            generation,
            path.clone(),
            &std::fs::read(&path).unwrap(),
            None,
            warm::Pixels::Source(oxy_media::NativePixels::Rgb(pixels)),
        );
        services.select_grid(Request::new(1, path.clone()));
        let mut cx = gpui::TestAppContext::single();
        let window = cx.add_window(|_, _| gpui::Empty);
        let model = cx.update(|cx| {
            cx.new(|cx| {
                let mut v = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
                v.count = 1;
                v.session.selected = v.session.add(vec![path.clone()]);
                v.grid.images.insert(
                    0,
                    Some(Thumbnail {
                        image: drawable(image::RgbaImage::new(512, 1)),
                        display_size: Some((4096, 8).into()),
                    }),
                );
                v.loupe.prefetched = true;
                v.zoom = true;
                v
            })
        });
        cx.update_window(window.into(), |_, window, cx| {
            model.update(cx, |v, cx| {
                v.begin_full(window, cx);
                // The player covers the stage before its file has to open.
                v.open_video(path.with_extension("mp4"), cx);
                assert!(v.video.is_some() && !v.gallery_video);
            });
            assert!(window.simulate_next_frame(cx) > 0);
            model.update(cx, |v, cx| {
                assert!(v.loupe.started.is_none());
                assert!(v.loupe.prefetched);
                v.run(&Command::Escape, window, cx);
                assert!(v.video.is_none() && v.zoom);
                v.begin_full(window, cx);
                assert!(!v.loupe.prefetched);
            });
            window.simulate_next_frame(cx);
            model.update(cx, |v, cx| {
                let started = v.loupe.started.unwrap();
                v.begin_full(window, cx);
                assert_eq!(v.loupe.started, Some(started));
            });
        })
        .unwrap();
        cx.quit();
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[cfg(feature = "quality-check")]
    #[test]
    fn video_hides_partial_full_updates_without_losing_the_tiles() {
        use crate::app::{
            preview::drawable,
            profile::Profile,
            services::{Services, isolate_preview_registry},
        };
        use gpui::AppContext;
        use std::time::Duration;

        let _registry = isolate_preview_registry();
        let profile = Profile::new(true).unwrap();
        let (app, events) = oxy_core::OxyApp::open(profile.paths()).unwrap();
        let app = Arc::new(app);
        let services =
            Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
        let cx = gpui::TestAppContext::single();
        let (tx, rx) = async_channel::bounded(1);
        let model = cx.update(|cx| {
            cx.new(|cx| {
                let mut v = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
                v.grid.shown = false;
                v.open_video(profile.paths().data_dir.join("clip.mp4"), cx);
                assert!(v.video.is_some() && !v.gallery_video);
                v.receive_full(Instant::now(), rx, cx);
                v
            })
        });
        let (wake, notifications) = async_channel::unbounded();
        let _observer = cx.update(|cx| cx.observe(&model, move |_, _| wake.try_send(()).unwrap()));
        let send = |update| {
            cx.update(|cx| model.update(cx, |v, _| v.delivery_refresh.begin_frame()));
            assert!(tx.try_send(update).is_ok());
            cx.run_until_parked();
        };
        send(Update::Begin(16, 8));
        for x in [0, 8] {
            send(Update::Pixels(Tile {
                x,
                y: 0,
                w: 8,
                h: 8,
                image: drawable(image::RgbaImage::new(8, 8)),
            }));
        }
        let partial = notifications.len();
        send(Update::Finished(Ok(())));
        cx.read(|cx| {
            let v = model.read(cx);
            assert_eq!(v.loupe.size, Some((16, 8)));
            assert_eq!(v.loupe.tiles.len(), 2);
            assert!(v.loupe.done && v.loupe.deferred_neighbors);
        });
        assert_eq!(notifications.len(), partial + 1);
        cx.quit();
        assert!(app.shutdown(Duration::from_secs(3)));
        assert_eq!(partial, 0);
    }

    #[test]
    fn critical_pressure_releases_only_the_hidden_fit_texture_once() {
        use crate::app::preview::drawable;
        use oxy_core::resources::neighbors::MemoryPressure::{Critical, Warning};

        let warm = warm::Warm::default();
        let image = drawable(image::RgbaImage::new(513, 4));
        let mut loupe = Loupe {
            size: Some((513, 4)),
            done: true,
            ..Default::default()
        };
        let retire = |l: &mut Loupe| l.hidden_fit_for_release(&image, false, &warm);
        warm.pressure_changed(Critical);
        assert!(retire(&mut loupe).is_none()); // Fit is the only layer.
        loupe.tiles.push(Tile {
            x: 0,
            y: 0,
            w: 513,
            h: 4,
            image: drawable(image::RgbaImage::new(513, 4)),
        });
        loupe.done = false;
        assert!(retire(&mut loupe).is_none());
        loupe.done = true;
        assert!(loupe.hidden_fit_for_release(&image, true, &warm).is_none());
        loupe.pending_cycles = 1;
        assert!(retire(&mut loupe).is_none());
        loupe.reset();
        let packed = drawable(image::RgbaImage::new(512, 4));
        assert!(
            loupe
                .hidden_fit_for_release(&packed, false, &warm)
                .is_none()
        );
        warm.pressure_changed(Warning);
        assert!(retire(&mut loupe).is_none());
        warm.pressure_changed(Critical);
        let texture = retire(&mut loupe).unwrap();
        assert!(Arc::ptr_eq(&texture, &image));
        drop(texture);
        assert_eq!(Arc::strong_count(&image), 1);
        assert_eq!(loupe.tiles.len(), 1);
        // A return to Fit after using the navigator must keep the new upload.
        loupe.set_factor(1., false);
        loupe.reset();
        assert!(retire(&mut loupe).is_none());
    }

    #[test]
    fn focus_frames_are_green_and_only_estimates_are_dashed() {
        use gpui::BorderStyle::{Dashed, Solid};

        for (estimated, expected) in [(false, Solid), (true, Dashed)] {
            let mut frame = focus_frame(estimated);
            let style = frame.style();
            assert_eq!(style.border_color, Some(rgb(0x30d158).into()));
            assert_eq!(style.border_style.unwrap_or_default(), expected);
        }
    }

    #[test]
    fn centered_jpeg_requires_an_unambiguous_actual_target() {
        let eligible = |loupe: &Loupe| {
            loupe
                .initial_jpeg_view(true, 2., Some(AssetKind::Jpeg))
                .is_some()
        };
        let mut loupe = Loupe::default();
        loupe.set_actual(false);
        assert!(!eligible(&loupe));
        loupe.viewport = (880., 640.);
        assert!(eligible(&loupe));
        assert!(
            loupe
                .initial_jpeg_view(false, 2., Some(AssetKind::Jpeg))
                .is_none()
        );
        assert!(
            loupe
                .initial_jpeg_view(true, 2., Some(AssetKind::Raw))
                .is_none()
        );
        assert!(
            loupe
                .initial_jpeg_view(true, 2., Some(AssetKind::Heif))
                .is_none()
        );
        loupe.offset = (1., 0.);
        assert!(!eligible(&loupe));
        loupe.offset = (0., 0.);
        loupe.zoom_anchor = (0., 20.);
        assert!(!eligible(&loupe));
        loupe.zoom_anchor = (0., 0.);
        loupe.pending_cycles = 1;
        assert!(!eligible(&loupe));
        let mut zoom = true;
        loupe.set_percent(1., &mut zoom);
        assert!(!eligible(&loupe));
        loupe.reset();
        zoom = loupe.step(2., false, (80., 0.));
        loupe.set_actual(zoom);
        assert!(!eligible(&loupe));
    }

    #[test]
    fn zoom_tile_notifications_use_the_same_snapped_edges_as_the_layer() {
        let size = (8192, 5120);
        let viewport = (688., 456.);
        let tile = Tile {
            x: 7168,
            y: 1024,
            w: 1024,
            h: 1024,
            image: crate::app::preview::drawable(image::RgbaImage::new(1024, 1024)),
        };
        let mut loupe = Loupe {
            size: Some(size),
            factor: 0.2,
            tiles: vec![tile],
            ..Default::default()
        };
        // No draw yet. The first layer still needs a notification.
        assert!(loupe.intersects(&loupe.tiles[0], true));
        for (offset, visible) in [(36.6, false), (36.1, true)] {
            loupe.offset = (offset, 0.);
            loupe.layer(None, size, true, viewport, 2., 0.1);
            assert_eq!(loupe.zoom_tile == ZoomTile::Visible, visible);
            assert_eq!(loupe.intersects(&loupe.tiles[0], true), visible);
            assert!(loupe.intersects(&loupe.tiles[0], false));
        }
    }

    #[test]
    fn filmstrip_waits_for_a_visible_zoom_tile_before_distant_preloads() {
        use crate::app::preview::drawable;
        use image::RgbaImage;

        let size = (8000, 6000);
        let viewport = (888., 656.);
        let base = drawable(RgbaImage::new(80, 60));
        let other_crop = drawable(RgbaImage::new(80, 40));
        let image = drawable(RgbaImage::new(1024, 1024));
        let tile = |x, y| Tile {
            x,
            y,
            w: 1024,
            h: 1024,
            image: Arc::clone(&image),
        };
        let mut loupe = Loupe {
            size: Some(size),
            factor: 1.,
            tiles: vec![tile(0, 0)],
            ..Default::default()
        };
        // The ordinary producer starts in the top left, outside Actual.
        loupe.layer(Some(&base), size, true, viewport, 1., 0.1);
        assert!(loupe.waiting_for_zoom_tile(true));
        loupe.tiles.push(tile(3072, 2048));
        assert!(loupe.waiting_for_zoom_tile(true));
        loupe.layer(Some(&base), size, true, viewport, 1., 0.1);
        assert!(!loupe.waiting_for_zoom_tile(true));
        // A thumbnail can finish between input and the next draw. The
        // previous viewport no longer proves that a zoom tile is visible.
        loupe.pan_input((3000., 0.), true);
        assert!(loupe.waiting_for_zoom_tile(true));
        loupe.layer(Some(&base), size, true, viewport, 1., 0.1);
        assert!(loupe.waiting_for_zoom_tile(true));
        loupe.pan_input((-3000., 0.), true);
        loupe.layer(Some(&base), size, true, viewport, 1., 0.1);
        assert!(!loupe.waiting_for_zoom_tile(true));
        loupe.scale_size = Some(size);
        assert!(loupe.step(1.5, true, (0., 0.)));
        assert!(loupe.waiting_for_zoom_tile(true));
        loupe.layer(Some(&base), size, true, viewport, 1., 0.1);
        assert!(!loupe.waiting_for_zoom_tile(true));
        // Fit releases the hold but cannot supply a tile for the next zoom.
        loupe.reset();
        assert!(!loupe.waiting_for_zoom_tile(false));
        assert!(loupe.waiting_for_zoom_tile(true));
        loupe.layer(Some(&base), size, false, viewport, 1., 0.1);
        assert!(loupe.waiting_for_zoom_tile(true));
        loupe.layer(Some(&base), size, true, viewport, 1., 0.1);
        assert!(!loupe.waiting_for_zoom_tile(true));
        // A different crop hides even intersecting tiles until completion.
        loupe.layer(Some(&other_crop), size, true, viewport, 1., 0.1);
        assert!(loupe.waiting_for_zoom_tile(true));
        loupe.done = true;
        assert!(!loupe.waiting_for_zoom_tile(true));

        let next = Loupe::default();
        assert!(next.waiting_for_zoom_tile(true));
        assert!(!next.waiting_for_zoom_tile(false));
    }

    #[test]
    fn next_space_cycle_cannot_reuse_the_previous_visible_tile() {
        use crate::app::preview::drawable;
        use image::RgbaImage;

        let size = (7952, 5304);
        let viewport = (688., 456.);
        let fit = fitted_scale(viewport, size, 2.);
        let base = drawable(RgbaImage::new(994, 663));
        let image = drawable(RgbaImage::new(1024, 1024));
        let tile = |x, y| Tile {
            x,
            y,
            w: 1024,
            h: 1024,
            image: Arc::clone(&image),
        };
        let mut loupe = Loupe {
            size: Some(size),
            tiles: vec![tile(0, 0)],
            ..Default::default()
        };
        let mut zoom = false;
        loupe.pending_cycles = 1;
        loupe.resolve_input(fit, Some(size), &mut zoom);
        loupe.layer(Some(&base), size, zoom, viewport, 2., fit);
        assert_eq!(loupe.factor, 0.2);
        assert!(!loupe.waiting_for_zoom_tile(zoom));

        // A filmstrip completion can refill the queue before the next draw.
        loupe.pending_cycles += 1;
        assert!(loupe.waiting_for_zoom_tile(zoom));
        loupe.resolve_input(fit, Some(size), &mut zoom);
        loupe.layer(Some(&base), size, zoom, viewport, 2., fit);
        assert_eq!(loupe.factor, 1.);
        assert!(loupe.waiting_for_zoom_tile(zoom));
        loupe.tiles.push(tile(3072, 2048));
        loupe.layer(Some(&base), size, zoom, viewport, 2., fit);
        assert!(!loupe.waiting_for_zoom_tile(zoom));

        loupe.pending_cycles += 1;
        loupe.resolve_input(fit, Some(size), &mut zoom);
        assert!(!zoom);
        assert!(!loupe.waiting_for_zoom_tile(zoom));
    }

    #[test]
    fn space_keeps_filmstrip_protection_until_the_draw_resolves_zoom() {
        for presses in [1, 3] {
            let mut loupe = Loupe::default();
            let mut zoom = false;
            assert!(!loupe.waiting_for_detail(zoom));
            loupe.pending_cycles = presses;
            assert!(loupe.waiting_for_detail(zoom));
            loupe.resolve_input(0.1, None, &mut zoom);
            assert!(loupe.waiting_for_detail(zoom));
            loupe.resolve_input(0.1, Some((6000, 4000)), &mut zoom);
            assert_eq!(loupe.waiting_for_detail(zoom), presses == 1);
            loupe.done = true;
            assert!(!loupe.waiting_for_detail(zoom));
        }
    }

    #[test]
    fn space_checks_the_validated_original_on_the_draw_that_resolves_the_cycle() {
        let size = (6000, 4000);
        let fit = fitted_scale((888., 656.), size, 1.);
        for (presses, target) in [(1, Some(0.2)), (2, Some(1.)), (3, None)] {
            let mut loupe = Loupe {
                pending_cycles: presses,
                ..Default::default()
            };
            let mut zoom = false;
            assert!(!loupe.check_original_after_draw(zoom));
            loupe.original = true;
            assert!(loupe.check_original_after_draw(zoom));
            loupe.resolve_input(fit, None, &mut zoom);
            assert!(!zoom);
            assert!(loupe.check_original_after_draw(zoom));
            loupe.resolve_input(fit, Some(size), &mut zoom);
            // The callback admits only a cycle that actually left Fit.
            assert_eq!(zoom.then_some(loupe.factor), target);
            assert_eq!(loupe.check_original_after_draw(zoom), target.is_some());
        }
    }

    #[test]
    fn cycle_skips_unreachable_targets_and_never_shrinks_below_fit() {
        assert_eq!(next_zoom(0.07, 0.07), Some(0.2));
        assert_eq!(next_zoom(0.2, 0.2), Some(1.));
        assert_eq!(next_zoom(0.4, 0.5), Some(1.));
        assert_eq!(next_zoom(1., 1.), None);
        assert_eq!(next_zoom(0.2, 1.2), None);
    }

    #[test]
    fn steps_before_first_frame_follow_fit_until_preview_arrives() {
        let mut state = Loupe::default();
        state.step(1.25, false, (0., 0.));
        state.step(1.25, true, (0., 0.));
        let image = crate::app::preview::drawable(image::RgbaImage::new(80, 60));
        let viewport = (800., 600.);
        let (_, thumbnail) = state.layer(Some(&image), (80, 60), true, viewport, 1., 10.);
        assert_eq!(thumbnail, (1250., 937.5));
        state.step(0.8, true, (0., 0.));
        let mut zoom = true;
        state.resolve_input(0.2, Some((4000, 3000)), &mut zoom);
        let (_, preview) = state.layer(Some(&image), (4000, 3000), true, viewport, 1., 0.2);
        assert_eq!(preview, (1000., 750.));
        state.reset();
        assert_eq!(state.pending_scale, None);
        assert_eq!(state.factor, 1.);
    }

    #[test]
    fn early_wheel_preserves_the_cursor_through_fit_and_the_pixel_limit() {
        let mut state = Loupe::default();
        let anchor = (80., -60.);
        let zoom = state.step(0.8, false, anchor);
        assert!(!zoom);
        assert_eq!(state.pending_scale, None);
        assert!(state.step(2., zoom, anchor));
        assert_eq!(state.pending_scale, Some(2.));
        assert_eq!(state.offset, (-80., 60.));
        state.step(8., true, anchor);
        let mut zoom = true;
        state.resolve_input(0.5, Some((1600, 1200)), &mut zoom);
        assert_eq!(state.pending_scale, None);
        assert_eq!(state.factor, 4.);
        assert_eq!(state.offset, (-560., 420.));
        state.step(0.5, zoom, anchor);
        assert_eq!(state.offset, (-240., 180.));
        assert!(!state.step(0.25, zoom, anchor));
        assert_eq!(state.offset, (0., 0.));
    }

    #[test]
    fn capped_relative_zoom_keeps_the_pan_before_source_size_arrives() {
        let viewport = (888., 656.);
        let size = (800, 600);
        let scale = 2.;
        let fit = fitted_scale(viewport, size, scale);
        let run = |ready, anchor| {
            let mut state = Loupe {
                viewport,
                ..Default::default()
            };
            let mut zoom = false;
            if ready {
                state.resolve_input(fit, Some(size), &mut zoom);
                state.layer(None, size, zoom, viewport, scale, fit);
            }
            zoom = state.step(3., zoom, anchor);
            state.pan_input((42., -30.), zoom);
            state.resolve_input(fit, Some(size), &mut zoom);
            state.layer(None, size, zoom, viewport, scale, fit);
            (state.factor, state.offset)
        };
        // Fit is 200%, so the zoom stops at twice Fit. Clamp at the
        // image edges before applying the drag in logical pixels.
        for (anchor, offset) in [
            ((0., 0.), (42., -30.)),
            ((80., -60.), (-38., 30.)),
            ((420., -300.), (-314., 242.)),
        ] {
            assert_eq!(run(true, anchor), (4., offset));
            assert_eq!(run(false, anchor), (4., offset));
        }
    }

    #[test]
    fn capped_relative_zoom_replays_steps_and_percentages_from_the_panned_image() {
        let viewport = (888., 656.);
        let source = (800, 600);
        let scale = 2.;
        let fit = fitted_scale(viewport, source, scale);
        for (first, then) in [(3., 1.5), (3., 0.75), (3., 0.625), (1.5, 2.), (1.5, 1.25)] {
            for percent in [false, true] {
                let run = |frame| {
                    let mut state = Loupe {
                        viewport,
                        ..Default::default()
                    };
                    let mut zoom = false;
                    if let Some(size) = frame {
                        let preview_fit = fitted_scale(viewport, size, scale);
                        state.resolve_input(
                            preview_fit,
                            (size == source).then_some(size),
                            &mut zoom,
                        );
                        state.layer(None, size, zoom, viewport, scale, preview_fit);
                    }
                    zoom = state.step(first, zoom, (80., -60.));
                    state.pan_input((12., -20.), zoom);
                    state.pan_input((30., -10.), zoom);
                    zoom = state.step(then, zoom, (50., -90.));
                    if percent {
                        state.set_percent(3.5, &mut zoom);
                        state.pan_input((7., -4.), zoom);
                    }
                    state.resolve_input(fit, Some(source), &mut zoom);
                    state.layer(None, source, zoom, viewport, scale, fit);
                    assert!(state.relative_inputs.is_empty());
                    (zoom, state.factor, state.offset)
                };
                let ready = run(Some(source));
                for frame in [None, Some((80, 60))] {
                    assert_eq!(run(frame), ready, "{first} {then} {percent} {frame:?}");
                }
            }
        }
    }

    #[test]
    fn capped_relative_zoom_preserves_interleaved_drags_and_different_anchors() {
        let viewport = (888., 656.);
        let size = (800, 600);
        let scale = 2.;
        let fit = fitted_scale(viewport, size, scale);
        for drag in [true, false] {
            let run = |ready| {
                let mut state = Loupe {
                    viewport,
                    ..Default::default()
                };
                let mut zoom = false;
                if ready {
                    state.resolve_input(fit, Some(size), &mut zoom);
                    state.layer(None, size, zoom, viewport, scale, fit);
                }
                zoom = state.step(3., zoom, (80., -60.));
                if drag {
                    state.pan_input((42., -30.), zoom);
                } else {
                    zoom = state.step(1.25, zoom, (-40., 30.));
                }
                zoom = state.step(0.75, zoom, (50., -90.));
                if drag {
                    state.pan_input((10., -10.), zoom);
                } else {
                    zoom = state.step(1.125, zoom, (20., 10.));
                }
                state.resolve_input(fit, Some(size), &mut zoom);
                state.layer(None, size, zoom, viewport, scale, fit);
                (state.factor, state.offset)
            };
            let ready = run(true);
            if drag {
                assert_eq!(ready, (3., (-6., -10.)));
            }
            assert_eq!(run(false), ready);
        }
    }

    #[test]
    fn capped_relative_zoom_bounds_the_history_for_a_slow_source() {
        let mut state = Loupe {
            viewport: (888., 656.),
            ..Default::default()
        };
        let mut zoom = state.step(3., false, (80., -60.));
        for _ in 0..MAX_RELATIVE_INPUTS {
            state.pan_input((1., 0.), zoom);
            state.pan_input((-1., 0.), zoom);
        }
        assert_eq!(state.relative_inputs.len(), MAX_RELATIVE_INPUTS);
        state.resolve_input(2., Some((800, 600)), &mut zoom);
        assert_eq!((state.factor, state.offset), (4., (-80., 60.)));
        assert!(state.relative_inputs.is_empty());

        // One slow unidirectional drag can exceed the history limit.
        let mut state = Loupe {
            viewport: (888., 656.),
            ..Default::default()
        };
        let mut zoom = state.step(3., false, (80., -60.));
        for _ in 0..256 {
            state.pan_input((1., -0.5), zoom);
        }
        assert_eq!(state.relative_inputs.len(), 1);
        state.resolve_input(2., Some((800, 600)), &mut zoom);
        assert_eq!((state.factor, state.offset), (4., (176., -68.)));
    }

    #[test]
    fn reset_discards_a_pan_before_the_relative_zoom_limit_is_known() {
        let mut state = Loupe::default();
        let zoom = state.step(3., false, (80., -60.));
        state.pan_input((42., -30.), zoom);
        state.reset();
        let mut zoom = state.step(3., false, (0., 0.));
        state.resolve_input(2., Some((800, 600)), &mut zoom);
        assert_eq!((state.factor, state.offset), (4., (0., 0.)));
    }

    #[test]
    fn switching_from_relative_to_pixel_zoom_waits_for_the_source_fit() {
        let viewport = (888., 656.);
        // Include a relative step capped at 400% and a source smaller than Fit.
        for (size, step) in [((8000, 6000), 2.), ((1600, 1200), 16.), ((400, 300), 2.)] {
            let fit = fitted_scale(viewport, size, 1.);
            for percent in [None, Some(0.75)] {
                let run = |ready: bool, draw: bool| {
                    let mut state = Loupe::default();
                    let mut zoom = false;
                    if ready {
                        state.resolve_input(fit, Some(size), &mut zoom);
                    }
                    zoom = state.step(step, zoom, (80., -60.));
                    let (image, scale) = if ready { (size, fit) } else { ((80, 60), 10.) };
                    if draw {
                        state.layer(None, image, zoom, viewport, 1., scale);
                    }
                    if let Some(percent) = percent {
                        state.set_percent(percent, &mut zoom);
                    } else {
                        state.set_actual(zoom);
                        zoom = true;
                    }
                    if draw {
                        let (_, dims) =
                            state.layer(None, image, ready && zoom, viewport, 1., scale);
                        state.pan(8., -4., dims);
                    }
                    state.resolve_input(fit, Some(size), &mut zoom);
                    state.layer(None, size, zoom, viewport, 1., fit);
                    (zoom, state.factor, state.offset)
                };
                for draw in [false, true] {
                    assert_eq!(
                        run(false, draw),
                        run(true, draw),
                        "{size:?} {percent:?} {draw}"
                    );
                }
            }
        }
    }

    #[test]
    fn switching_from_relative_to_pixel_zoom_clamps_the_center_before_the_first_frame() {
        let viewport = (888., 656.);
        let source = (8000, 6000);
        for scale in [1., 2.] {
            let fit = fitted_scale(viewport, source, scale);
            // At 1.25 times Fit, the image is 1000 × 750 logical pixels.
            // The center can move only 56 × 47 before switching zoom modes.
            for (percent, (x, y)) in [(None, (-448., 376.)), (Some(0.75), (-336., 282.))] {
                for frame in [Some(source), Some((80, 60)), None] {
                    let mut state = Loupe {
                        viewport,
                        ..Default::default()
                    };
                    let mut zoom = state.step(1.25, false, (320., -250.));
                    if let Some(size) = frame {
                        let interim_fit = fitted_scale(viewport, size, scale);
                        state.resolve_input(
                            interim_fit,
                            (size == source).then_some(size),
                            &mut zoom,
                        );
                        state.layer(None, size, zoom, viewport, scale, interim_fit);
                    }
                    if let Some(value) = percent {
                        state.set_percent(value, &mut zoom);
                    } else {
                        state.set_actual(zoom);
                        zoom = true;
                    }
                    state.resolve_input(fit, Some(source), &mut zoom);
                    state.layer(None, source, zoom, viewport, scale, fit);
                    assert_eq!((zoom, state.factor), (true, percent.unwrap_or(1.)));
                    assert_eq!(
                        state.offset,
                        (x / scale, y / scale),
                        "{scale} {percent:?} {frame:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn switching_from_relative_to_pixel_zoom_keeps_later_input_until_fit() {
        for reset in [false, true] {
            let mut state = Loupe::default();
            let mut zoom = state.step(2., false, (80., -60.));
            state.set_actual(zoom);
            state.pan(8., -4., (800., 600.));
            zoom = state.step(0.5, zoom, (60., -40.));
            state.set_percent(0.75, &mut zoom);
            if reset {
                state.reset();
                zoom = false;
            }
            // At 100% the offset was (-400, 300) before the drag.
            let expected = if reset { (0., 0.) } else { (-249., 192.) };
            for _ in 0..2 {
                state.resolve_input(0.1, Some((8000, 6000)), &mut zoom);
                assert_eq!(state.offset, expected);
            }
        }
    }

    #[test]
    fn stepping_back_to_fit_stops_region_demand_and_follows_resizes() {
        let size = (8736, 11648);
        let viewport = (888., 596.);
        let fit = fitted_scale(viewport, size, 1.);
        let mut state = Loupe::default();
        let mut zoom = false;
        state.resolve_input(fit, Some(size), &mut zoom);
        let anchor = (80., -60.);
        assert!(!state.step(0.8, zoom, anchor));
        zoom = state.step(1.25, zoom, anchor);
        assert!(zoom);
        // At this viewport height the inverse step rounds just above Fit.
        zoom = state.step(0.8, zoom, anchor);
        assert!(!zoom);
        assert_eq!(state.offset, (0., 0.));
        assert_eq!(state.factor, fit);
        let resized = (888., 656.);
        let fit = fitted_scale(resized, size, 1.);
        state.layer(None, size, zoom, resized, 1., fit);
        assert_eq!(state.ratio, fit);
    }

    #[test]
    fn steps_before_source_size_distinguish_fit_from_explicit_targets() {
        let mut state = Loupe::default();
        let mut zoom = false;
        let center = (0., 0.);
        state.resolve_input(10., None, &mut zoom);
        zoom = state.step(1.25, zoom, center);
        zoom = state.step(0.8, zoom, center);
        assert!(!zoom);
        assert_eq!(state.pending_scale, None);
        state.pending_cycles = 1;
        state.resolve_input(0.1, Some((8000, 6000)), &mut zoom);
        assert_eq!(state.take_focus_target(true), Some(0.2));

        let anchor = (80., -60.);
        for (percent, ratio) in [(None, 0.5), (None, 2.), (Some(0.75), 0.5)] {
            let mut state = Loupe::default();
            let mut zoom = false;
            state.resolve_input(10., None, &mut zoom);
            if let Some(value) = percent {
                state.set_percent(value, &mut zoom);
            } else {
                state.set_actual(false);
                zoom = true;
            }
            zoom = state.step(ratio, zoom, anchor);
            // A thumbnail without source dimensions still draws at Fit.
            let viewport = (888., 656.);
            state.resolve_input(10., None, &mut zoom);
            state.layer(None, (80, 60), false, viewport, 1., 10.);
            assert_eq!(state.origin, (44., 28.));
            state.resolve_input(0.1, Some((8000, 6000)), &mut zoom);
            state.layer(None, (8000, 6000), zoom, viewport, 1., 0.1);
            assert!(zoom);
            assert_eq!(state.factor, percent.unwrap_or(1.) * ratio);
            assert_eq!(state.zoom_anchor, anchor);
            assert_eq!(state.offset, (80. * (1. - ratio), -60. * (1. - ratio)));
        }
    }

    #[test]
    fn actual_keeps_a_drag_before_source_dimensions_arrive() {
        let viewport = (888., 656.);
        let mut state = Loupe::default();
        state.set_actual(false);
        let mut zoom = true;
        state.resolve_input(10., None, &mut zoom);
        let (_, dims) = state.layer(None, (80, 60), false, viewport, 1., 10.);
        state.pan(42., -30., dims);
        state.layer(None, (80, 60), false, viewport, 1., 10.);
        assert_eq!(state.origin, (44., 28.));
        state.resolve_input(0.1, Some((8000, 6000)), &mut zoom);
        state.layer(None, (8000, 6000), zoom, viewport, 1., 0.1);
        assert_eq!(state.offset, (42., -30.));
    }

    #[test]
    fn consecutive_zoom_steps_keep_the_same_center_with_or_without_a_draw() {
        let viewport = (888., 656.);
        let anchor = (320., -240.);
        for (size, scale, ready) in [
            ((6400, 4800), 1., true),
            ((6400, 4800), 2., true),
            ((80, 60), 1., false),
        ] {
            let fit = fitted_scale(viewport, size, scale);
            let run = |draw: bool, target: Option<f32>| {
                let mut state = Loupe::default();
                let mut zoom = false;
                state.resolve_input(fit, ready.then_some(size), &mut zoom);
                state.layer(None, size, zoom, viewport, scale, fit);
                zoom = state.step(1.25, zoom, anchor);
                if draw {
                    state.layer(None, size, zoom, viewport, scale, fit);
                    assert_eq!(state.offset, (-56., 47.));
                }
                match target {
                    None => zoom = state.step(1.25, zoom, anchor),
                    Some(1.) => state.set_actual(zoom),
                    Some(value) => state.set_percent(value, &mut zoom),
                }
                let source = (6400, 4800);
                let fit = fitted_scale(viewport, source, scale);
                state.resolve_input(fit, Some(source), &mut zoom);
                state.layer(None, source, zoom, viewport, scale, fit);
                (state.factor, state.offset)
            };
            assert_eq!(run(true, None).1, (-150., 118.75));
            for target in [None, Some(1.), Some(0.75)] {
                assert_eq!(
                    run(false, target),
                    run(true, target),
                    "{size:?} {scale} {target:?}"
                );
            }
        }
    }

    #[test]
    fn panning_after_zoom_uses_the_new_bounds_before_the_next_draw() {
        let viewport = (888., 656.);
        for (size, scale, ready) in [
            ((8000, 6000), 1., true),
            ((8000, 6000), 2., true),
            ((80, 60), 1., false),
        ] {
            let fit = fitted_scale(viewport, size, scale);
            let run = |draw: bool, anchor, delta| {
                let mut state = Loupe::default();
                let mut zoom = false;
                state.resolve_input(fit, ready.then_some(size), &mut zoom);
                state.layer(None, size, zoom, viewport, scale, fit);
                zoom = state.step(2., zoom, anchor);
                if draw {
                    state.layer(None, size, zoom, viewport, scale, fit);
                }
                state.pan_input(delta, zoom);
                state.layer(None, size, zoom, viewport, scale, fit);
                state.offset
            };
            for (anchor, delta, expected) in [
                ((80., -60.), (1., 0.), (-79., 60.)),
                // Zooming near an edge must clamp before a drag back in.
                ((420., -300.), (8., -5.), (-348., 267.)),
            ] {
                let drawn = run(true, anchor, delta);
                assert_eq!(drawn, expected);
                assert_eq!(run(false, anchor, delta), drawn);
            }
        }
    }

    #[test]
    fn pan_over_a_fitted_thumbnail_waits_for_source_bounds() {
        let viewport = (888., 656.);
        let mut state = Loupe::default();
        state.set_actual(false);
        let mut zoom = state.step(0.5, true, (80., -60.));
        state.resolve_input(10., None, &mut zoom);
        let (_, dims) = state.layer(None, (80, 60), false, viewport, 1., 10.);
        state.pan(1., 0., dims);
        state.layer(None, (80, 60), false, viewport, 1., 10.);
        assert_eq!(state.origin, (44., 28.));
        state.resolve_input(0.1, Some((8000, 6000)), &mut zoom);
        state.layer(None, (8000, 6000), zoom, viewport, 1., 0.1);
        assert_eq!(state.offset, (41., -30.));

        // A pan makes the viewport center the anchor for a larger Full.
        state.resolve_input(0.05, Some((16000, 12000)), &mut zoom);
        assert_eq!(state.offset, (82., -60.));

        let mut state = Loupe::default();
        let mut zoom = false;
        state.set_percent(0.75, &mut zoom);
        let (_, dims) = state.layer(None, (80, 60), false, viewport, 1., 10.);
        state.pan(40., -20., dims);
        let size = (1200, 800);
        let fit = fitted_scale(viewport, size, 1.);
        state.resolve_input(fit, Some(size), &mut zoom);
        state.layer(None, size, zoom, viewport, 1., fit);
        assert_eq!(state.offset, (6., 0.));
    }

    #[test]
    fn steps_from_actual_wait_for_source_fit_and_clear_the_anchor_at_fit() {
        let size = (8736, 11648);
        let fit = fitted_scale((888., 596.), size, 2.);
        let anchor = (80., -60.);
        for ratio in [1.25_f32.powi(-32), fit.next_up()] {
            let mut state = Loupe::default();
            state.set_actual(false);
            let mut zoom = state.step(ratio, true, anchor);
            state.resolve_input(10., None, &mut zoom);
            assert!(zoom);
            assert_eq!(state.factor, ratio);
            state.resolve_input(fit, Some(size), &mut zoom);
            assert!(!zoom);
            assert_eq!(state.factor, fit);
            assert_eq!(state.offset, (0., 0.));
            assert_eq!(state.zoom_anchor, (0., 0.));
        }

        let mut state = Loupe::default();
        state.set_actual(false);
        let mut zoom = state.step(0.5, true, anchor);
        // A fresh Actual command cancels the pending step even on a small image.
        state.set_actual(zoom);
        state.resolve_input(2., Some((400, 300)), &mut zoom);
        assert!(zoom);
        assert_eq!(state.factor, 1.);
    }

    #[test]
    fn cycles_wait_for_source_pixels_and_apply_once_at_the_display_scale() {
        let viewport = (888., 656.);
        let thumbnail = crate::app::preview::drawable(image::RgbaImage::new(80, 60));
        for (scale, presses, expected) in [
            (1., 1, Some(0.2)),
            (1., 2, Some(1.)),
            (1., 3, None),
            (2., 1, Some(1.)),
            (2., 2, None),
            (2., 9, Some(1.)),
        ] {
            let mut state = Loupe {
                pending_cycles: presses,
                ..Default::default()
            };
            let frame = Frame::resolve(Some((&thumbnail, None)), &state, None, None).unwrap();
            let mut zoom = false;
            let fit = fitted_scale(viewport, frame.size, scale);
            state.resolve_input(fit, frame.has_source_size.then_some(frame.size), &mut zoom);
            assert_eq!(state.take_focus_target(frame.can_focus), None);
            assert_eq!(state.pending_cycles, presses);
            let frame =
                Frame::resolve(Some((&thumbnail, None)), &state, Some((8000, 6000)), None).unwrap();
            let fit = fitted_scale(viewport, frame.size, scale);
            state.resolve_input(fit, frame.has_source_size.then_some(frame.size), &mut zoom);
            assert_eq!(state.take_focus_target(frame.can_focus), expected);
            assert_eq!(zoom, expected.is_some());
            assert_eq!(state.pending_cycles, 0);
            state.resolve_input(fit, Some(frame.size), &mut zoom);
            assert_eq!(state.take_focus_target(frame.can_focus), None);
            assert_eq!(zoom, expected.is_some());
        }
    }

    #[test]
    fn cycle_focus_survives_a_session_size_before_drawable_pixels() {
        let thumb = crate::app::preview::drawable(image::RgbaImage::new(80, 60));
        let padded = crate::app::preview::drawable(image::RgbaImage::new(60, 80));
        let viewport = (888., 656.);
        let point = focus::Region {
            x: 0.6,
            y: 0.2,
            w: 0.05,
            h: 0.1,
            synthetic: false,
        };
        for (initial, known) in [(None, true), (Some(&padded), true), (Some(&thumb), false)] {
            let mut state = Loupe {
                size: Some((8000, 6000)),
                pending_cycles: 2,
                viewport,
                ..Default::default()
            };
            let mut zoom = false;
            for (base, details, expected) in [
                (initial, known, None),
                (Some(&thumb), true, Some(1.)),
                (Some(&thumb), true, None),
            ] {
                let frame = Frame::resolve(
                    base.map(|image| (image, None)),
                    &state,
                    None,
                    Some(AssetKind::Heif),
                )
                .unwrap();
                let fit = fitted_scale(viewport, frame.size, 1.);
                state.resolve_input(fit, frame.has_source_size.then_some(frame.size), &mut zoom);
                let target = state.take_focus_target(frame.can_focus && details);
                assert!(zoom);
                assert_eq!(state.factor, 1.);
                assert_eq!(target, expected);
                if let Some(target) = target {
                    state.center_region(&point, frame.size, target);
                }
                state.layer(frame.image.as_ref(), frame.size, zoom, viewport, 1., fit);
            }
            assert!((state.offset.0 + 1000.).abs() < 0.001);
            assert!((state.offset.1 - 1500.).abs() < 0.001);
        }
    }

    #[test]
    fn manual_input_supersedes_a_delayed_cycle_focus() {
        let size = Some((8000, 6000));
        let waiting = || {
            let mut state = Loupe {
                pending_cycles: 2,
                ..Default::default()
            };
            let mut zoom = false;
            state.resolve_input(0.1, size, &mut zoom);
            assert!(zoom && state.pending_focus);
            state
        };
        let mut pan = waiting();
        pan.pan(12., 0., (8000., 6000.));
        assert_eq!(pan.take_focus_target(true), None);
        let mut step = waiting();
        step.step(1.25, true, (100., 50.));
        assert_eq!(step.take_focus_target(true), None);
        let mut actual = waiting();
        actual.set_factor(1., true);
        assert_eq!(actual.take_focus_target(true), None);
        let mut cycle = waiting();
        cycle.pending_cycles = 1;
        let mut zoom = true;
        cycle.resolve_input(0.1, size, &mut zoom);
        assert!(!zoom);
        assert_eq!(cycle.take_focus_target(true), None);
    }

    #[test]
    fn explicit_commands_replace_pending_cycles_and_ignore_thumbnail_percentages() {
        for (fit, enlarged) in [(0.12, true), (0.73_f32.next_down(), true), (0.8, false)] {
            let mut state = Loupe::default();
            let mut zoom = false;
            state.resolve_input(10., None, &mut zoom);
            state.pending_cycles = 1;
            state.set_percent(0.73, &mut zoom);
            assert_eq!(state.pending_cycles, 0);
            assert_eq!(state.factor, 0.73);
            state.resolve_input(fit, Some((4000, 3000)), &mut zoom);
            assert_eq!(zoom, enlarged);
            assert_eq!(state.factor, 0.73_f32.max(fit));
        }
        let mut state = Loupe {
            pending_cycles: 2,
            ..Default::default()
        };
        state.reset();
        assert_eq!(state.pending_cycles, 0);
    }

    #[test]
    fn fit_reserves_desktop_stage_padding_on_both_axes() {
        assert_eq!(
            super::fitted_scale((574., 648.), (4672, 7008), 1.),
            592. / 7008.
        );
        assert_eq!(super::fitted_scale((888., 800.), (1600, 960), 2.), 1.);
        assert!(super::fitted_scale((70., 50.), (100, 100), 1.) > 0.);
    }

    #[test]
    fn percentage_and_steps_preserve_a_panned_center_until_fit() {
        let mut state = Loupe {
            scale_size: Some((4000, 3000)),
            factor: 0.73,
            fit: 0.08,
            offset: (73., -146.),
            ..Default::default()
        };
        state.set_factor(1., true);
        assert_eq!(state.offset, (100., -200.));
        state.set_factor(2., true);
        assert_eq!(state.offset, (200., -400.));
        state.step(0.5, true, (0., 0.));
        assert_eq!(state.offset, (100., -200.));
        state.set_factor(state.fit, false);
        assert_eq!(state.offset, (0., 0.));
    }

    #[test]
    fn replacing_a_preview_respects_the_last_gesture_and_new_pan_bounds() {
        let viewport = (688., 456.);
        for (pan, full, expected) in [
            ((0., 0.), (3000, 2000), (-400., 320.)),
            ((100., -20.), (3000, 2000), (-400., 350.)),
            ((-5000., 5000.), (3000, 2000), (-1156., 772.)),
            ((5000., -5000.), (3000, 2000), (1156., -772.)),
            ((0., 0.), (6000, 4000), (-900., 720.)),
            ((0., 0.), (3000, 1800), (-900., 672.)),
        ] {
            let mut loupe = Loupe::default();
            let mut zoom = false;
            let preview = (6000, 4000);
            let fit = fitted_scale(viewport, preview, 1.);
            loupe.resolve_input(fit, Some(preview), &mut zoom);
            zoom = loupe.step(10., zoom, (100., -80.));
            let (_, dims) = loupe.layer(None, preview, zoom, viewport, 1., fit);
            loupe.pan(pan.0, pan.1, dims);
            let fit = fitted_scale(viewport, full, 1.);
            loupe.resolve_input(fit, Some(full), &mut zoom);
            loupe.layer(None, full, zoom, viewport, 1., fit);
            assert_eq!(loupe.offset, expected, "{pan:?} -> {full:?}");
        }
    }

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
