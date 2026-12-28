//! Retain a bounded native-pixel window over a large opaque JPEG. Decoding
//! runs on one replaceable worker. Selection and viewport changes cancel it.
use super::{Loupe, Tile};
use crate::Viewer;
use async_channel::Sender;
use gpui::{Context, Task};
use oxy_media::LargeJpeg;
use std::sync::Arc;

const TILE: u32 = 1024;
pub(crate) const EDGE: u32 = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Region {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Region {
    fn viewport(loupe: &Loupe, size: (u32, u32)) -> Self {
        // Snap to the source grid and retain a small margin for panning.
        // At very wide zooms, the fitted preview fills the outer edges.
        let axis = |length: u32, origin: f32, span: f32| {
            let start = (-origin / loupe.ratio).floor().clamp(0., length as f32) as u32;
            let end = ((span - origin) / loupe.ratio)
                .ceil()
                .clamp(0., length as f32) as u32;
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
        let (x, w) = axis(size.0, loupe.origin.0, loupe.viewport.0);
        let (y, h) = axis(size.1, loupe.origin.1, loupe.viewport.1);
        Self { x, y, w, h }
    }

    pub(crate) fn tiles(
        self,
        image: &image::RgbaImage,
        cancelled: impl Fn() -> bool,
    ) -> Result<Vec<Tile>, String> {
        if image.dimensions() != (self.w, self.h) {
            return Err("Unexpected region dimensions".into());
        }
        let mut tiles = Vec::new();
        for y in (0..self.h).step_by(TILE as usize) {
            for x in (0..self.w).step_by(TILE as usize) {
                if cancelled() {
                    return Err("Cancelled".into());
                }
                let w = TILE.min(self.w - x);
                let h = TILE.min(self.h - y);
                let pixels =
                    oxy_media::copy_bgra_frame(image, x, y, w, h).map_err(|e| e.to_string())?;
                tiles.push(Tile {
                    x: self.x + x,
                    y: self.y + y,
                    w,
                    h,
                    image: Arc::new(gpui::RenderImage::new([pixels])),
                });
            }
        }
        Ok(tiles)
    }
}

pub(crate) struct Job {
    pub id: usize,
    source: Arc<LargeJpeg>,
    region: Region,
    reply: Sender<Result<Vec<Tile>, String>>,
}

impl Job {
    pub(crate) fn run(self, stale: impl Fn() -> bool) {
        let cancelled = || self.reply.is_closed() || stale();
        if cancelled() {
            return;
        }
        let Region { x, y, w, h } = self.region;
        let result = self
            .source
            .region(x, y, w, h, cancelled)
            .map_err(|e| e.to_string())
            .and_then(|pixels| self.region.tiles(&pixels, cancelled));
        if !cancelled() {
            let _ = self.reply.try_send(result);
        }
    }
}

pub(crate) struct Paged {
    source: Arc<LargeJpeg>,
    requested: Option<Region>,
    task: Option<Task<()>>,
}

impl Paged {
    pub(super) fn new(source: Arc<LargeJpeg>) -> Self {
        Self {
            source,
            requested: None,
            task: None,
        }
    }
}

impl Viewer {
    pub(super) fn refresh_region(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &self.loupe.paged else {
            return;
        };
        if !self.zoom {
            // The compressed native source is ready. Fit uses the existing
            // uniform preview and does not need any native tiles.
            let page = self.loupe.paged.as_mut().unwrap();
            page.task = None;
            page.requested = None;
            self.loupe.done = true;
            for tile in self.loupe.tiles.drain(..) {
                cx.drop_image(tile.image, None);
            }
            return;
        }
        if self.loupe.ratio <= 0. {
            return;
        }
        let region = Region::viewport(&self.loupe, page.source.dimensions());
        if page.requested == Some(region) {
            return;
        }
        let page = self.loupe.paged.as_mut().unwrap();
        // Dropping the old task closes its receiver, including during decode.
        page.task = None;
        page.requested = Some(region);
        self.loupe.done = false;
        self.loupe.error = None;
        let id = self.count;
        let (reply, response) = async_channel::bounded(1);
        let job = Job {
            id,
            source: Arc::clone(&page.source),
            region,
            reply,
        };
        if let Err(error) = self.services.request_region(job) {
            self.loupe.done = true;
            self.loupe.error = Some(error);
            return;
        }
        page.task = Some(cx.spawn(async move |this, cx| {
            let Ok(result) = response.recv().await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                if id != view.count
                    || view.loupe.paged.as_ref().and_then(|p| p.requested) != Some(region)
                {
                    return;
                }
                view.loupe.done = true;
                match result {
                    Ok(tiles) => {
                        for tile in std::mem::replace(&mut view.loupe.tiles, tiles) {
                            cx.drop_image(tile.image, None);
                        }
                    }
                    Err(error) => {
                        eprintln!("Full region unavailable: {error}");
                        view.loupe.error = Some(error);
                    }
                }
                cx.notify();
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
        let pixels = image::RgbaImage::new(r.w, r.h);
        let tiles = r.tiles(&pixels, || false).unwrap();
        assert_eq!(tiles.len(), 2);
        let edge = &tiles[1];
        assert_eq!((edge.x, edge.y, edge.w, edge.h), (1262, 471, 1, 17));
        assert!(r.tiles(&pixels, || true).is_err());
        assert!(r.tiles(&image::RgbaImage::new(1, 1), || false).is_err());
    }
}
