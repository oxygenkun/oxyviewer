//! Retain a bounded native-pixel window over a large opaque JPEG. Decoding
//! runs on one replaceable worker. Selection and viewport changes cancel it.
use super::{Loupe, Tile};
use crate::Viewer;
use async_channel::Sender;
use gpui::{Context, Task};
use oxy_core::resources::diagnostics::LoupeRegionStage;
use oxy_media::{LargeJpeg, NativePixels};
use std::sync::Arc;

pub(super) const TILE: u32 = 1024;
pub(crate) const EDGE: u32 = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Region {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// The centered 1:1 view can be requested before the source size is known.
#[derive(Clone, Copy)]
pub(crate) struct CenteredActual {
    viewport: (f32, f32),
    scale: f32,
}

impl CenteredActual {
    pub(crate) fn new(viewport: (f32, f32), scale: f32) -> Option<Self> {
        [viewport.0, viewport.1, scale]
            .iter()
            .all(|v| v.is_finite() && *v > 0.)
            .then_some(Self { viewport, scale })
    }

    // Match the pixel-snapped edges of Loupe::layer, including odd source sizes.
    pub(super) fn regions(self, size: (u32, u32)) -> (Region, Region) {
        let scale = self.scale;
        let ratio = 1. / scale;
        let center =
            |span: f32, edge: u32| ((span - edge as f32 * ratio) * 0.5 * scale).round() / scale;
        let origin = (
            center(self.viewport.0, size.0),
            center(self.viewport.1, size.1),
        );
        let visible = |extent| Region::visible_at(self.viewport, origin, ratio, size, extent);
        (visible(128.), visible(f32::INFINITY))
    }
}

impl Region {
    // Clip the visible source pixels before adding any paging margin.
    // A finite extent restricts the check to the center of the viewport.
    pub(super) fn visible(loupe: &Loupe, size: (u32, u32), extent: f32) -> Self {
        Self::visible_at(loupe.viewport, loupe.origin, loupe.ratio, size, extent)
    }

    fn visible_at(
        viewport: (f32, f32),
        origin: (f32, f32),
        ratio: f32,
        size: (u32, u32),
        extent: f32,
    ) -> Self {
        if ratio <= 0. {
            return Self {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            };
        }
        let axis = |origin: f32, span: f32, limit: u32| {
            let inset = (span * 0.5 - extent * ratio).max(0.);
            let start = (((inset - origin) / ratio).floor() as u32).min(limit);
            let end = ((span - inset - origin) / ratio).ceil() as u32;
            (start, end.min(limit).saturating_sub(start))
        };
        let (x, w) = axis(origin.0, viewport.0, size.0);
        let (y, h) = axis(origin.1, viewport.1, size.1);
        Self { x, y, w, h }
    }

    fn viewport(loupe: &Loupe, size: (u32, u32)) -> Self {
        // Snap to the source grid and retain a small margin for panning.
        // At very wide zooms, the fitted preview fills the outer edges.
        let visible = Self::visible(loupe, size, f32::INFINITY);
        let axis = |length: u32, start: u32, span: u32| {
            let end = start + span;
            let first = start.saturating_sub(128) / TILE * TILE;
            let last = (end + 128).div_ceil(TILE) * TILE;
            if last - first <= EDGE {
                (first, last.min(length) - first)
            } else {
                let center = (start + end) / 2;
                let offset = center.saturating_sub(EDGE / 2).div_ceil(256) * 256;
                let offset = if end - start <= EDGE {
                    offset.clamp(end.saturating_sub(EDGE), start)
                } else {
                    offset
                };
                (offset.min(length.saturating_sub(EDGE)), EDGE.min(length))
            }
        };
        let (x, w) = axis(size.0, visible.x, visible.w);
        let (y, h) = axis(size.1, visible.y, visible.h);
        Self { x, y, w, h }
    }

    pub(crate) fn parts(self) -> impl Iterator<Item = Self> {
        (0..self.h).step_by(TILE as usize).flat_map(move |y| {
            (0..self.w).step_by(TILE as usize).map(move |x| Self {
                x: self.x + x,
                y: self.y + y,
                w: TILE.min(self.w - x),
                h: TILE.min(self.h - y),
            })
        })
    }

    fn matches(self, tile: &Tile) -> bool {
        (self.x, self.y, self.w, self.h) == (tile.x, tile.y, tile.w, tile.h)
    }

    // Delivery tiles are disjoint in source coordinates.
    pub(super) fn covered_by(self, current: &[Tile]) -> bool {
        let covered: u64 = current
            .iter()
            .map(|t| {
                let w = (self.x + self.w)
                    .min(t.x + t.w)
                    .saturating_sub(self.x.max(t.x));
                let h = (self.y + self.h)
                    .min(t.y + t.h)
                    .saturating_sub(self.y.max(t.y));
                u64::from(w) * u64::from(h)
            })
            .sum();
        covered > 0 && covered == u64::from(self.w) * u64::from(self.h)
    }

    // At most sixteen tiles. Compare exact source rectangles, including
    // clipped edges and the finer grid used for wide viewports.
    fn missing(self, current: &[Tile]) -> Vec<Self> {
        // A smaller viewport can fit entirely inside the current page even
        // when its new tile boundaries shift. Displayed tiles are disjoint.
        if self.covered_by(current) {
            return Vec::new();
        }
        self.parts()
            .filter(|part| !current.iter().any(|tile| part.matches(tile)))
            .collect()
    }

    fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self {
            x,
            y,
            w: (self.x + self.w).max(other.x + other.w) - x,
            h: (self.y + self.h).max(other.y + other.h) - y,
        }
    }

    pub(crate) fn tiles(
        self,
        image: &NativePixels,
        parts: impl IntoIterator<Item = Self>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Vec<Tile>, String> {
        if image.dimensions() != (self.w, self.h) {
            return Err("Unexpected region dimensions".into());
        }
        let mut tiles = Vec::new();
        for Self { x, y, w, h } in parts {
            if x < self.x || y < self.y {
                return Err("Tile precedes the decoded region".into());
            }
            if cancelled() {
                return Err("Cancelled".into());
            }
            let pixels = image
                .bgra_frame(x - self.x, y - self.y, w, h)
                .map_err(|e| e.to_string())?;
            tiles.push(Tile {
                x,
                y,
                w,
                h,
                image: Arc::new(gpui::RenderImage::new([pixels])),
            });
        }
        Ok(tiles)
    }

    fn install(self, current: &mut Vec<Tile>, updates: Vec<Tile>, mut release: impl FnMut(Tile)) {
        for tile in current.extract_if(.., |tile| !self.parts().any(|part| part.matches(tile))) {
            release(tile);
        }
        current.extend(updates);
        current.sort_unstable_by_key(|t| (t.y, t.x));
    }
}

pub(crate) struct Job {
    pub id: usize,
    revision: u64,
    source: Arc<LargeJpeg>,
    missing: Vec<Region>,
    reply: Sender<Result<Vec<Tile>, String>>,
}

impl Job {
    pub(crate) fn enqueue(
        self,
        queue: &Sender<Self>,
        cancelled: impl FnOnce(usize, u64),
    ) -> Result<(), String> {
        // Replaced work never reaches run(). Its revision is local to the
        // displaced selection, which may differ from the incoming one.
        if let Some(old) = queue
            .force_send(self)
            .map_err(|_| "Region worker stopped")?
        {
            cancelled(old.id, old.revision);
        }
        Ok(())
    }

    pub(crate) fn run(self, stale: impl Fn() -> bool) {
        let record = |stage: LoupeRegionStage| stage.record(self.id, self.revision);
        let cancelled = || self.reply.is_closed() || stale();
        if cancelled() {
            record(LoupeRegionStage::Cancelled);
            return;
        }
        // One decode even for diagonal pans. The bounding rectangle can
        // include old pixels, but only missing tiles need conversion/upload.
        let Some(region) = self.missing.iter().copied().reduce(Region::union) else {
            return;
        };
        let Region { x, y, w, h } = region;
        record(LoupeRegionStage::Started);
        let result = self
            .source
            .native_region(x, y, w, h, cancelled)
            .map_err(|e| e.to_string())
            .and_then(|pixels| {
                record(LoupeRegionStage::Decoded);
                region.tiles(&pixels, self.missing, cancelled)
            });
        if cancelled() {
            record(LoupeRegionStage::Cancelled);
            return;
        }
        record(if result.is_ok() {
            LoupeRegionStage::Prepared
        } else {
            LoupeRegionStage::Failed
        });
        if self.reply.try_send(result).is_err() {
            record(LoupeRegionStage::Cancelled);
        }
    }
}

struct Reply {
    id: usize,
    revision: u64,
    result: Result<Vec<Tile>, String>,
}

pub(crate) struct Paged {
    source: Arc<LargeJpeg>,
    requested: Option<Region>,
    revision: u64,
    task: Option<Task<()>>,
    // The one reply taken from this request's channel, if input beat layout.
    ready: Option<Reply>,
}

impl Drop for Paged {
    fn drop(&mut self) {
        self.discard_ready();
    }
}

impl Paged {
    fn discard_ready(&mut self) {
        // The worker already reported Prepared or Failed. Only a successful
        // reply still needs a terminal event when the view changes.
        if let Some(reply) = self.ready.take()
            && reply.result.is_ok()
        {
            LoupeRegionStage::Cancelled.record(reply.id, reply.revision);
        }
    }

    fn replace_target(&mut self, region: Option<Region>) -> u64 {
        // Dropping the receiver cancels work even during decode. A stale
        // patch for A cannot be merged after an A → B → A round trip.
        self.task = None;
        self.discard_ready();
        self.requested = region;
        self.revision += 1;
        self.revision
    }

    fn retarget(
        &mut self,
        region: Region,
        current: &[Tile],
        pending: bool,
    ) -> Option<(u64, Vec<Region>)> {
        let missing = self.replacement(region, current, pending)?;
        Some((self.replace_target(Some(region)), missing))
    }

    // Both a running job and its completed reply can follow a margin change.
    fn replacement(
        &mut self,
        region: Region,
        current: &[Tile],
        pending: bool,
    ) -> Option<Vec<Region>> {
        if self.requested == Some(region) {
            return None;
        }
        let missing = region.missing(current);
        // Only the installed margins changed. Until this job returns the
        // displayed page is unchanged, so the same patch serves either view.
        if pending
            && !missing.is_empty()
            && self
                .requested
                .is_some_and(|old| old.missing(current) == missing)
        {
            self.requested = Some(region);
            return None;
        }
        Some(missing)
    }

    fn target_for(&self, revision: u64) -> Option<Region> {
        self.requested.filter(|_| self.revision == revision)
    }

    pub(super) fn new(source: Arc<LargeJpeg>) -> Self {
        Self {
            source,
            requested: None,
            revision: 0,
            task: None,
            ready: None,
        }
    }
}

impl Loupe {
    fn receive_region(&mut self, reply: Reply, release: impl FnMut(Tile)) -> bool {
        let waiting = self.zoom_tile() == super::ZoomTile::AwaitingDraw;
        let Some(page) = &mut self.paged else {
            return false;
        };
        let Some(region) = page.target_for(reply.revision) else {
            return false;
        };
        if waiting {
            // Keep the displayed page until the new transform is known. The
            // worker has already sent its single reply and can exit normally.
            page.ready = Some(reply);
        } else {
            self.merge_region(region, reply, release);
        }
        true
    }

    // After the transform is final, before constructing the image layer.
    // A changed request is issued by refresh_region after the draw as usual.
    pub(super) fn apply_ready_region(&mut self, zoom: bool, release: impl FnMut(Tile)) {
        if !zoom || self.ratio <= 0. {
            return;
        }
        let Some(page) = self.paged.as_ref().filter(|page| page.ready.is_some()) else {
            return;
        };
        let region = Region::viewport(self, page.source.dimensions());
        // On a miss refresh_region replaces the target and drops this reply.
        if let Some(page) = &mut self.paged
            && page.replacement(region, &self.tiles, true).is_none()
            && let Some(reply) = page.ready.take()
        {
            self.merge_region(region, reply, release);
        }
    }

    fn merge_region(&mut self, region: Region, reply: Reply, release: impl FnMut(Tile)) {
        self.done = true;
        match reply.result {
            Ok(tiles) => {
                region.install(&mut self.tiles, tiles, release);
                LoupeRegionStage::Merged.record(reply.id, reply.revision);
            }
            Err(error) => {
                eprintln!("Full region unavailable: {error}");
                self.error = Some(error);
            }
        }
    }

    /// A target change without missing pixels advances the revision too,
    /// but has no worker to associate with that viewport.
    pub(super) fn merged_region_revision(&self) -> Option<u64> {
        let page = self.paged.as_ref()?;
        (self.done && self.error.is_none() && page.task.is_some()).then_some(page.revision)
    }
}

impl Viewer {
    pub(super) fn refresh_region(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.loupe.paged else {
            return;
        };
        if !self.zoom {
            // The compressed native source is ready. Fit uses the existing
            // uniform preview and does not need any native tiles.
            if page.requested.is_some() {
                page.replace_target(None);
            }
            self.loupe.done = true;
            for tile in self.loupe.tiles.drain(..) {
                cx.drop_image(tile.image, None);
            }
            return;
        }
        if self.loupe.ratio <= 0. {
            return;
        }
        let size = page.source.dimensions();
        let region = Region::viewport(&self.loupe, size);
        let Some(page) = &mut self.loupe.paged else {
            return;
        };
        let Some((revision, missing)) = page.retarget(region, &self.loupe.tiles, !self.loupe.done)
        else {
            return;
        };
        self.loupe.error = None;
        self.loupe.done = missing.is_empty();
        if self.loupe.done {
            // Reversing a pan can return to the displayed page before its
            // replacement arrives. Cancelling that task is enough.
            return;
        }
        let id = self.count;
        let (reply, response) = async_channel::bounded(1);
        let job = Job {
            id,
            revision,
            source: Arc::clone(&page.source),
            missing,
            reply,
        };
        LoupeRegionStage::Requested.record(id, revision);
        if let Err(error) = self.services.request_region(job) {
            LoupeRegionStage::Failed.record(id, revision);
            self.loupe.done = true;
            self.loupe.error = Some(error);
            return;
        }
        page.task = Some(cx.spawn(async move |this, cx| {
            let Ok(result) = response.recv().await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                if id != view.count {
                    return;
                }
                let reply = Reply {
                    id,
                    revision,
                    result,
                };
                if view
                    .loupe
                    .receive_region(reply, |tile| cx.drop_image(tile.image, None))
                {
                    view.notify_delivery(cx);
                }
            });
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pan_tracks_native_pixels_and_reuses_the_margin() {
        let mut loupe = Loupe {
            viewport: (800., 600.),
            origin: (-2520., -2010.),
            ratio: 0.5,
            ..Default::default()
        };
        let size = (8736, 11648);
        let center = Region::viewport(&loupe, size);
        assert!(center.x <= 5040 && center.x + center.w >= 6640);
        assert!(center.y <= 4020 && center.y + center.h >= 5220);
        loupe.origin.0 -= 8.;
        assert_eq!(Region::viewport(&loupe, size), center);
        loupe.origin = (-3568., -5224.);
        let last = Region::viewport(&loupe, size);
        assert_eq!((last.x + last.w, last.y + last.h), size);
        assert!(last.w <= EDGE && last.h <= EDGE);
        loupe.origin = (0., 0.);
        let first = Region::viewport(&loupe, size);
        assert_eq!((first.x, first.y), (0, 0));
        loupe.viewport = (2048., 2400.);
        loupe.origin = (-2300., -2000.);
        let wide = Region::viewport(&loupe, size);
        assert_eq!((wide.x, wide.w, wide.h), (4600, EDGE, EDGE));
    }

    #[test]
    fn tiles_use_absolute_crop_coordinates_and_abort_as_a_set() {
        let r = Region {
            x: 238,
            y: 471,
            w: 1025,
            h: 17,
        };
        let pixels = NativePixels::Rgb(image::RgbImage::new(r.w, r.h));
        let tiles = r.tiles(&pixels, r.parts(), || false).unwrap();
        assert_eq!(tiles.len(), 2);
        let edge = &tiles[1];
        assert_eq!((edge.x, edge.y, edge.w, edge.h), (1262, 471, 1, 17));
        assert!(r.tiles(&pixels, r.parts(), || true).is_err());
        assert!(
            r.tiles(
                &NativePixels::Rgb(image::RgbImage::new(1, 1)),
                r.parts(),
                || false
            )
            .is_err()
        );
    }

    fn fill(region: Region) -> Vec<Tile> {
        let pixels = NativePixels::Rgba(image::RgbaImage::new(region.w, region.h));
        region.tiles(&pixels, region.parts(), || false).unwrap()
    }

    fn page() -> Paged {
        use image::codecs::jpeg::JpegEncoder;
        let mut bytes = Vec::new();
        JpegEncoder::new(&mut bytes)
            .encode_image(&image::RgbImage::new(8, 8))
            .unwrap();
        Paged::new(Arc::new(LargeJpeg::open(bytes, None).unwrap()))
    }

    #[test]
    fn region_queue_cancels_only_the_displaced_selection_and_revision() {
        let page = page();
        let (queue, worker) = async_channel::bounded(1);
        let mut cancelled = Vec::new();
        let mut enqueue = |id, revision| {
            let (reply, response) = async_channel::bounded(1);
            let job = Job {
                id,
                revision,
                source: Arc::clone(&page.source),
                missing: vec![Region {
                    x: 0,
                    y: 0,
                    w: 8,
                    h: 8,
                }],
                reply,
            };
            job.enqueue(&queue, |id, revision| cancelled.push((id, revision)))
                .map(|()| response)
        };
        let first = enqueue(1, 1).unwrap();
        let second = enqueue(1, 2).unwrap();
        let next = enqueue(2, 1).unwrap();
        assert!(first.is_closed() && second.is_closed());
        let current = worker.try_recv().unwrap();
        assert_eq!((current.id, current.revision), (2, 1));
        assert!(!next.is_closed());
        worker.close();
        assert_eq!(
            enqueue(2, 2).err().as_deref(),
            Some("Region worker stopped")
        );
        assert_eq!(cancelled, [(1, 1), (1, 2)]);
    }

    #[test]
    fn a_finished_page_only_releases_filmstrip_work_for_the_drawn_viewport() {
        let size = (8, 8);
        let viewport = (4., 4.);
        let mut loupe = Loupe {
            size: Some(size),
            paged: Some(page()),
            scale_size: Some(size),
            done: true,
            ..Default::default()
        };
        loupe.layer(None, size, false, viewport, 1., 0.5);
        assert!(!loupe.waiting_for_detail(false));
        // Fit needed no native region. Actual still needs a draw to find it.
        loupe.set_actual(false);
        assert!(loupe.waiting_for_zoom_tile(true));
        loupe.layer(None, size, true, viewport, 1., 0.5);
        loupe.done = false;
        assert!(loupe.waiting_for_zoom_tile(true));

        loupe.tiles = fill(Region {
            x: 0,
            y: 0,
            w: 8,
            h: 8,
        });
        loupe.done = true;
        loupe.layer(None, size, true, viewport, 1., 0.5);
        assert!(!loupe.waiting_for_detail(true));
        loupe.pan_input((1., 0.), true);
        assert!(loupe.waiting_for_zoom_tile(true));
        // The current page covers this small pan without a new job.
        loupe.layer(None, size, true, viewport, 1., 0.5);
        assert!(!loupe.waiting_for_detail(true));
        loupe.pan_input((0., 0.), true);
        assert!(!loupe.waiting_for_detail(true));

        // A failed request must not hold back the filmstrip indefinitely.
        loupe.tiles.clear();
        loupe.error = Some("region unavailable".into());
        loupe.layer(None, size, true, viewport, 1., 0.5);
        assert!(!loupe.waiting_for_detail(true));
        loupe.paged = None;
        loupe.set_actual(true);
        assert!(!loupe.waiting_for_detail(true));
    }

    #[test]
    fn only_a_finished_region_worker_can_be_linked_to_the_viewport() {
        let mut page = page();
        let target = Region {
            x: 0,
            y: 0,
            w: 8,
            h: 8,
        };
        let revision = page.replace_target(Some(target));
        page.task = Some(Task::ready(()));
        let mut loupe = Loupe {
            paged: Some(page),
            done: false,
            ..Default::default()
        };
        assert_eq!(loupe.merged_region_revision(), None);
        loupe.done = true;
        assert_eq!(loupe.merged_region_revision(), Some(revision));
        loupe.error = Some("failed".into());
        assert_eq!(loupe.merged_region_revision(), None);
        loupe.error = None;
        loupe.paged.as_mut().unwrap().replace_target(None);
        assert_eq!(loupe.merged_region_revision(), None);
        loupe.paged.as_mut().unwrap().replace_target(Some(target));
        assert_eq!(loupe.merged_region_revision(), None);
    }

    #[test]
    fn pending_strip_follows_margin_changes_but_not_a_reversal() {
        let mut page = page();
        let viewport = |left: f32| {
            let loupe = Loupe {
                viewport: (700., 600.),
                origin: (-left, 0.),
                ratio: 1.,
                ..Default::default()
            };
            Region::viewport(&loupe, (8736, 11648))
        };
        let first = viewport(0.);
        let wide = viewport(400.);
        let second = viewport(1152.);
        let mut current = fill(first);
        let (revision, missing) = page.retarget(wide, &current, false).unwrap();
        assert_eq!(missing, [second]);
        assert!(page.retarget(second, &current, true).is_none());
        assert_eq!(page.target_for(revision), Some(second));
        assert!(page.retarget(wide, &current, true).is_none());
        assert_eq!(page.target_for(revision), Some(wide));

        let (_, missing) = page.retarget(first, &current, true).unwrap();
        assert!(missing.is_empty());
        assert_eq!(page.target_for(revision), None);
        let (revision, _) = page.retarget(wide, &current, false).unwrap();
        assert!(page.retarget(second, &current, true).is_none());
        let target = page.target_for(revision).unwrap();
        target.install(&mut current, fill(second), |_| {});
        assert_eq!(current.len(), 1);
        assert!(second.covered_by(&current));
    }

    #[test]
    fn late_patch_for_same_target_cannot_cross_reversal_or_fit() {
        let mut page = page();
        let a = Region {
            x: 0,
            y: 0,
            w: 4,
            h: 8,
        };
        let (first, _) = page.retarget(a, &[], false).unwrap();
        page.retarget(Region { x: 4, ..a }, &[], true).unwrap();
        let (latest, _) = page.retarget(a, &[], true).unwrap();
        assert_eq!(page.target_for(first), None);
        assert_eq!(page.target_for(latest), Some(a));
        page.replace_target(None);
        assert_eq!(page.target_for(latest), None);
    }

    #[test]
    fn cancelling_before_draw_releases_the_reply_and_rejects_late_errors() {
        let region = Region {
            x: 0,
            y: 0,
            w: 8,
            h: 8,
        };
        let mut page = page();
        let revision = page.replace_target(Some(region));
        let mut loupe = Loupe {
            factor: 1.,
            paged: Some(page),
            ..Default::default()
        };
        let tiles = fill(region);
        let image = Arc::downgrade(&tiles[0].image);
        let reply = Reply {
            id: 1,
            revision,
            result: Ok(tiles),
        };
        assert!(loupe.receive_region(reply, drop));
        assert!(!loupe.done && loupe.tiles.is_empty() && image.upgrade().is_some());
        let page = loupe.paged.as_mut().unwrap();
        page.replace_target(None);
        assert!(image.upgrade().is_none());

        let latest = page.replace_target(Some(region));
        let failure = |revision| Reply {
            id: 1,
            revision,
            result: Err("decode failed".into()),
        };
        assert!(!loupe.receive_region(failure(revision), drop));
        assert!(loupe.receive_region(failure(latest), drop));
        assert!(!loupe.done && loupe.error.is_none());
        loupe.layer(None, (8, 8), true, (4., 4.), 1., 0.5);
        assert!(loupe.done && loupe.tiles.is_empty());
        assert_eq!(loupe.error.as_deref(), Some("decode failed"));
    }

    #[cfg(feature = "quality-check")]
    #[test]
    fn reply_between_reverse_pan_and_draw_keeps_the_displayed_page() {
        use crate::app::{
            profile::Profile,
            services::{Request, Services, isolate_preview_registry},
        };
        use gpui::AppContext;
        use image::codecs::jpeg::JpegEncoder;
        use std::time::{Duration, Instant};

        fn draw(view: &mut Viewer, cx: &mut Context<Viewer>) {
            view.loupe.viewport = (512., 8.);
            view.loupe
                .layer_in_viewport(None, (2048, 8), true, 1., 0.25, |tile| {
                    cx.drop_image(tile.image, None);
                });
            view.refresh_region(cx);
        }

        let _registry = isolate_preview_registry();
        let profile = Profile::new(true).unwrap();
        let (app, events) = oxy_core::OxyApp::open(profile.paths()).unwrap();
        let app = Arc::new(app);
        let services =
            Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
        services.select_grid(Request::new(1, profile.paths().data_dir.join("pan.jpg")));
        let mut bytes = Vec::new();
        JpegEncoder::new(&mut bytes)
            .encode_image(&image::RgbImage::new(2048, 8))
            .unwrap();
        let source = Arc::new(LargeJpeg::open(bytes, None).unwrap());
        let cx = gpui::TestAppContext::single();
        let model = cx.update(|cx| {
            cx.new(|cx| {
                let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
                view.count = 1;
                view.grid.shown = false;
                view.zoom = true;
                view.loupe.set_page(source);
                view.loupe.reset();
                view.loupe.offset.0 = 768.;
                draw(&mut view, cx);
                view
            })
        });
        let receive = || {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                cx.run_until_parked();
                if cx.read(|cx| {
                    let loupe = &model.read(cx).loupe;
                    assert!(loupe.error.is_none());
                    let page = loupe.paged.as_ref().unwrap();
                    page.task.as_ref().unwrap().is_ready()
                }) {
                    break;
                }
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        receive();
        let first = cx.update(|cx| {
            model.update(cx, |view, cx| {
                assert_eq!(view.loupe.tiles[0].x, 0);
                let first = Arc::clone(&view.loupe.tiles[0].image);
                view.loupe.pan_input((-1536., 0.), true);
                draw(view, cx);
                assert!(!view.loupe.done);
                // Reverse before GPUI can dispatch the right-hand tile.
                view.loupe.pan_input((1536., 0.), true);
                first
            })
        });
        receive();
        let revision = cx.update(|cx| {
            model.update(cx, |view, cx| {
                draw(view, cx);
                assert!(
                    view.loupe.done,
                    "reversing to a covered page should require no read"
                );
                assert!(Arc::ptr_eq(&view.loupe.tiles[0].image, &first));

                // Both the middle and right view need the right tile. Only
                // the latter should drop the left tile during installation.
                view.loupe.pan_input((-768., 0.), true);
                draw(view, cx);
                view.loupe.pan_input((-768., 0.), true);
                view.loupe.paged.as_ref().unwrap().revision
            })
        });
        receive();
        cx.update(|cx| {
            model.update(cx, |view, cx| {
                draw(view, cx);
                assert_eq!(view.loupe.merged_region_revision(), Some(revision));
                assert!(view.loupe.zoom_tile() == crate::loupe::ZoomTile::Visible);
                assert_eq!(view.loupe.tiles.len(), 1);
                assert_eq!(view.loupe.tiles[0].x, TILE);
            });
        });
        cx.quit();
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[test]
    fn horizontal_step_reuses_the_overlap_and_reversal_needs_no_replacement() {
        let start = Region {
            x: TILE,
            y: 17,
            w: 3 * TILE,
            h: 11,
        };
        let mut tiles = fill(start);
        let keep = Arc::clone(&tiles[1].image);
        let next = Region {
            x: 2 * TILE,
            w: 2 * TILE + 53,
            ..start
        };
        let edge = Region {
            x: 4 * TILE,
            w: 53,
            ..start
        };
        assert_eq!(next.missing(&tiles), [edge]);
        // While the strip is pending, the old page is still complete.
        assert!(start.missing(&tiles).is_empty());
        let inset = Region {
            x: TILE + 256,
            w: 2 * TILE,
            ..start
        };
        assert!(inset.missing(&tiles).is_empty());

        let mut released = vec![];
        next.install(&mut tiles, fill(edge), |tile| released.push(tile.x));
        assert_eq!(released, [TILE]);
        assert!(Arc::ptr_eq(&tiles[0].image, &keep));
        assert_eq!(tiles.len(), 3);
        assert_eq!(tiles[2].w, 53);
        assert_eq!(start.missing(&tiles), [Region { w: TILE, ..start }]);
        let shifted = Region {
            x: 2 * TILE + 256,
            ..start
        };
        assert_eq!(shifted.missing(&tiles).len(), 3);
    }

    #[test]
    fn diagonal_steps_convert_only_missing_tiles_and_do_not_publish_partial_results() {
        let start = Region {
            x: 0,
            y: 0,
            w: TILE * 2,
            h: TILE * 2,
        };
        let mut tiles = fill(start);
        let keep = Arc::clone(&tiles[3].image);
        let next = Region {
            x: TILE,
            y: TILE,
            w: TILE + 1,
            h: TILE + 1,
        };
        let missing = next.missing(&tiles);
        assert_eq!(missing.len(), 3);
        assert_eq!(missing.iter().copied().reduce(Region::union), Some(next));
        let pixels = NativePixels::Rgb(image::RgbImage::new(next.w, next.h));
        let calls = std::cell::Cell::new(0);
        assert!(
            next.tiles(&pixels, missing.clone(), || calls.replace(1) == 1)
                .is_err()
        );
        assert!(start.missing(&tiles).is_empty());
        let patch = next.tiles(&pixels, missing, || false).unwrap();
        next.install(&mut tiles, patch, |_| {});
        assert!(Arc::ptr_eq(&tiles[0].image, &keep));
        assert_eq!(tiles.len(), 4);
        assert!(
            next.parts()
                .zip(&tiles)
                .all(|(part, tile)| part.matches(tile))
        );
    }

    #[test]
    #[ignore = "requires the local 102 MP Fujifilm camera fixtures"]
    fn paged_pan_matches_complete_windows_in_both_orientations() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for name in ["fujifilm_gfx_100rf.JPG", "fujifilm_gfx_100_ii.JPG"] {
            let source =
                Arc::new(LargeJpeg::open(std::fs::read(root.join(name)).unwrap(), None).unwrap());
            let decode = |missing: Vec<Region>| {
                let (reply, response) = async_channel::bounded(1);
                let start = std::time::Instant::now();
                Job {
                    id: 1,
                    revision: 1,
                    source: Arc::clone(&source),
                    missing,
                    reply,
                }
                .run(|| false);
                let tiles = response.try_recv().unwrap().unwrap();
                (tiles, start.elapsed())
            };
            let center = Region {
                x: 3 * TILE,
                y: 3 * TILE,
                w: 3 * TILE,
                h: 2 * TILE,
            };
            let (mut current, _) = decode(center.missing(&[]));
            let right = Region {
                x: 4 * TILE,
                ..center
            };
            let down = Region {
                y: 4 * TILE,
                ..right
            };
            let mut page = Paged::new(Arc::clone(&source));
            for (target, expected_count) in [(right, 2), (down, 3), (center, 4)] {
                let (revision, missing) = page.retarget(target, &current, false).unwrap();
                let count = missing.len();
                assert_eq!(count, expected_count);
                // Narrow to the incoming strip and back before delivery.
                // Both viewport changes must share the original decode.
                if target != center {
                    let strip = missing.iter().copied().reduce(Region::union).unwrap();
                    assert!(page.retarget(strip, &current, true).is_none());
                    assert_eq!(page.target_for(revision), Some(strip));
                    assert!(page.retarget(target, &current, true).is_none());
                }
                let (patch, partial) = decode(missing);
                assert_eq!(page.target_for(revision), Some(target));
                target.install(&mut current, patch, |_| {});
                let (reference, full) = decode(target.missing(&[]));
                assert_eq!(current.len(), reference.len());
                for (tile, expected) in current.iter().zip(&reference) {
                    assert_eq!(
                        (tile.x, tile.y, tile.w, tile.h),
                        (expected.x, expected.y, expected.w, expected.h)
                    );
                    assert!(tile.image.as_bytes(0).unwrap() == expected.image.as_bytes(0).unwrap());
                }
                println!(
                    "{name} tiles={count}/{} partial={partial:?} full={full:?}",
                    reference.len()
                );
            }
        }
    }
}
