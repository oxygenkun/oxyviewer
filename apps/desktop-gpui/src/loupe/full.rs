//! Full-resolution delivery stays on the core's selected full queue.
//! One worker transforms tiles, never the event receiver or GPUI thread.
use super::{
    region::{CenteredActual, Region},
    warm::{Pixels, TILE_EDGE, tile_index, tile_rects},
};
use crate::app::services::{Request, Selection};
use gpui::RenderImage;
use oxy_core::{
    OxyApp,
    contracts::{HeifDecodeStatus, HeifFullPresentation, ImageProjection, RenderLevel},
    events::CoreEvent,
    resources::diagnostics::{LoupeStage, LoupeTileQueue},
    resources::service::LoupeTiffFull,
};
use oxy_media::control::CancellationToken;
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

// One producer per job. Windows FFmpeg grid cells can exceed the declared edge.
const LARGE_TILE_SLOTS: usize = 6;
pub(crate) const SMALL_TILE_SLOTS: usize = LARGE_TILE_SLOTS * 4;

fn tile_slots(edge: u32) -> usize {
    if (1..=512).contains(&edge) {
        SMALL_TILE_SLOTS
    } else {
        LARGE_TILE_SLOTS
    }
}

const QUEUE_PIXELS: usize = LARGE_TILE_SLOTS * TILE_EDGE as usize * TILE_EDGE as usize;

fn send_heif_frame(
    frame: image::Frame,
    slots: &mut usize,
    mut send: impl FnMut(u32, u32, image::Frame, usize) -> Result<(), String>,
) -> Result<(), String> {
    let (w, h) = frame.buffer().dimensions();
    if w == 0 || h == 0 {
        return Err("Empty HEIF tile".into());
    }
    let pixels = w as usize * h as usize;
    if pixels <= QUEUE_PIXELS {
        // Never grow the limit again. A larger predecessor may still be queued
        // when a smaller edge cell arrives. The sender waits for the new limit.
        *slots = (*slots).min(QUEUE_PIXELS / pixels);
        return send(0, 0, frame, *slots);
    }
    // A single oversized cell cannot fit even in an empty channel. Copy only
    // one display block at a time and keep counting the original event once.
    *slots = (*slots).min(LARGE_TILE_SLOTS);
    for (x, y, width, height) in tile_rects((w, h)) {
        let part = image::imageops::crop_imm(frame.buffer(), x, y, width, height).to_image();
        send(x, y, image::Frame::new(part), *slots)?;
    }
    Ok(())
}

pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub image: Arc<RenderImage>,
}

pub enum Update {
    Paged(Arc<oxy_media::LargeJpeg>),
    Begin(u32, u32),
    Pixels(Tile),
    Finished(Result<(), String>),
}

// Only the worker sends to this channel. Between the length check and
// try_send the receiver can only free slots. A closed channel must still
// interrupt the retry loop even if the receiver left a full queue behind.
fn try_send(
    output: &async_channel::Sender<Update>,
    value: Update,
    slots: usize,
) -> Result<(), async_channel::TrySendError<Update>> {
    // Completion adds no pixels. It can follow the last tile in any free
    // channel slot without bypassing FIFO order or the physical capacity.
    if slots < SMALL_TILE_SLOTS
        && output.len() >= slots
        && !matches!(value, Update::Finished(_))
        && !output.is_closed()
    {
        return Err(async_channel::TrySendError::Full(value));
    }
    output.try_send(value)
}

pub struct Job {
    pub initial: Option<CenteredActual>,
    pub tiff_revision: Option<String>,
    pub warm: crate::loupe::warm::Warm,
    pub selection_generation: u64,
    pub request: Request,
    pub events: mpsc::Receiver<CoreEvent>,
    pub output: async_channel::Sender<Update>,
}

fn last_tile(width: u32, region: Region) -> usize {
    tile_index(
        width,
        (region.x + region.w).saturating_sub(1),
        (region.y + region.h).saturating_sub(1),
    )
}

// The selected view chooses the order once, after the pixel source is known.
fn delivery_rects<F: FnMut(LoupeStage)>(
    pixels: &Pixels,
    initial: Option<CenteredActual>,
    completed: F,
) -> impl Iterator<Item = (u32, u32, u32, u32)> + use<F> {
    let size = pixels.dimensions();
    let target = initial.map(|view| view.regions(size)).filter(|(focus, _)| {
        // Prepared hits that already deliver the focus within two batches
        // finish sooner in row order. Begin occupies the first queue slot.
        !matches!(pixels, Pixels::Tiles { .. })
            || last_tile(size.0, *focus) + 1 >= 2 * LARGE_TILE_SLOTS
    });
    ranked_rects(size, target, completed)
}

fn ranked_rects<F: FnMut(LoupeStage)>(
    size: (u32, u32),
    target: Option<(Region, Region)>,
    mut completed: F,
) -> impl Iterator<Item = (u32, u32, u32, u32)> + use<F> {
    // Partition coordinates only. Leave conversion and admission lazy,
    // with no tile copies, extra queue or tracking once the job starts.
    let rank = move |&(x, y, w, h): &(u32, u32, u32, u32)| {
        let Some((focus, viewport)) = target else {
            return 2;
        };
        let intersects = |r: Region| x < r.x + r.w && y < r.y + r.h && x + w > r.x && y + h > r.y;
        if intersects(focus) {
            0
        } else if intersects(viewport) {
            1
        } else {
            2
        }
    };
    let first = if target.is_some() { 0 } else { 2 };
    (first..=2).flat_map(move |pass| {
        // The producer asks for the next rectangle only after a successful
        // send. The viewport can already be covered by the focus tiles.
        match pass {
            1 => completed(LoupeStage::CenteredFocusSent),
            2 if target.is_some() => completed(LoupeStage::CenteredViewportSent),
            _ => {}
        }
        tile_rects(size).filter(move |tile| rank(tile) == pass)
    })
}

// One 1024-row read touches almost a full band of the mapped RGB strip.
// Keep the middle half of a tile around the image center when the normal
// grid would split it. Padding is used for indexing only, never read.
fn strip_padding(height: u32) -> u32 {
    let center = height / 2 % TILE_EDGE;
    if center.abs_diff(TILE_EDGE / 2) <= TILE_EDGE / 4 {
        0
    } else {
        (TILE_EDGE + TILE_EDGE / 2 - center) % TILE_EDGE
    }
}

// Each TIFF tile is an independent source read. Start immediately in row
// order. If the first confirmed 100% view arrives between reads, prioritize
// the untouched suffix once. Never read or enqueue a tile a second time.
fn strip_rects(
    size: (u32, u32),
    mut view: impl FnMut() -> Option<CenteredActual>,
    completed: impl FnMut(LoupeStage),
) -> impl Iterator<Item = (u32, u32, u32, u32)> {
    let pad = strip_padding(size.1);
    let grid = (size.0, size.1 + pad);
    let mut rows = tile_rects(grid).enumerate();
    let mut select = Some(completed);
    let mut ranked = None;
    std::iter::from_fn(move || {
        if ranked.is_none() {
            let (sent, next) = rows.next()?;
            let Some(target) = select.as_ref().and_then(|_| view()) else {
                return Some(next);
            };
            let completed = select.take().expect("first centered target");
            let (mut focus, mut viewport) = target.regions(size);
            focus.y += pad;
            viewport.y += pad;
            if focus.w == 0 || focus.h == 0 || sent > last_tile(size.0, focus) {
                // Already covered. Do not report a second focus completion.
                return Some(next);
            }
            ranked = Some(
                ranked_rects(grid, Some((focus, viewport)), completed)
                    .filter(move |&(x, y, _, _)| tile_index(size.0, x, y) >= sent),
            );
        }
        ranked.as_mut()?.next()
    })
    .map(move |(x, y, w, h)| (x, y.saturating_sub(pad), w, h - pad.saturating_sub(y)))
}

fn checked(w: u32, h: u32) -> Result<(), String> {
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 64 * 1024 * 1024 {
        return Err("Full image exceeds the 256 MiB pixel budget".into());
    }
    Ok(())
}

impl Job {
    fn cancelled(
        &self,
        app: &OxyApp,
        selected: &Selection,
        token: Option<&CancellationToken>,
    ) -> bool {
        token.is_some_and(CancellationToken::is_cancelled)
            || self.output.is_closed()
            || app.runtime.is_stopping()
            || !selected.current(self.request.id)
    }

    fn send(&self, app: &OxyApp, selected: &Selection, value: Update) -> Result<(), String> {
        self.send_bounded(app, selected, value, LARGE_TILE_SLOTS, None)
    }

    fn send_bounded(
        &self,
        app: &OxyApp,
        selected: &Selection,
        mut value: Update,
        slots: usize,
        token: Option<&CancellationToken>,
    ) -> Result<(), String> {
        while !self.cancelled(app, selected, token) {
            match try_send(&self.output, value, slots) {
                Ok(()) => return Ok(()),
                Err(async_channel::TrySendError::Closed(_)) => break,
                Err(async_channel::TrySendError::Full(v)) => {
                    value = v;
                    app.runtime.wait_for_stop(Duration::from_millis(2));
                }
            }
        }
        Err("Cancelled".into())
    }

    pub fn present(
        self,
        app: &OxyApp,
        selected: &Selection,
        delivery: Result<HeifFullPresentation, String>,
    ) -> bool {
        let result = delivery.and_then(|value| self.load(app, selected, value));
        self.finish(app, selected, result)
    }

    pub fn present_tiff(
        self,
        app: &OxyApp,
        selected: &Selection,
        delivery: Result<LoupeTiffFull<'_>, String>,
    ) {
        let id = self.request.id;
        let result = delivery.and_then(|delivery| match delivery {
            LoupeTiffFull::Artifact(projection) => {
                if std::env::var_os("OXY_PREVIEW_TRACE").as_deref() == Some("1".as_ref()) {
                    println!("delivery=tiff_artifact id=full-{id}");
                }
                self.artifact(app, selected, *projection)
            }
            LoupeTiffFull::Strip(strip, token) => {
                // Camera quality probes also require delivery evidence without tracing.
                println!("delivery=tiff_strip id=full-{id}");
                let size = strip.dimensions();
                let cancelled = || self.cancelled(app, selected, Some(token));
                self.send_frames(
                    app,
                    selected,
                    size,
                    strip_rects(size, || selected.upgrade_view(id), |stage| stage.record(id)),
                    Some(token),
                    |x, y, w, h| strip.bgra_frame(x, y, w, h, cancelled),
                )
            }
        });
        self.finish(app, selected, result);
    }

    fn finish(&self, app: &OxyApp, selected: &Selection, result: Result<(), String>) -> bool {
        let usable = result.is_ok();
        let _ = self.send(app, selected, Update::Finished(result));
        LoupeStage::FullWorkerEnded.record(self.request.id);
        usable
    }

    fn load(
        &self,
        app: &OxyApp,
        selected: &Selection,
        delivery: HeifFullPresentation,
    ) -> Result<(), String> {
        let session = match delivery {
            HeifFullPresentation::Artifact { projection } => {
                return self.artifact(app, selected, *projection);
            }
            HeifFullPresentation::Tiles { session } => session,
        };
        println!("delivery=tiles backend={:?}", session.backend);
        let result = self.tiles(app, selected, &session);
        if result.is_err() {
            app.resource_service.cancel_heif(&session.id);
        }
        result
    }

    fn tiles(
        &self,
        app: &OxyApp,
        selected: &Selection,
        session: &oxy_core::contracts::HeifDecodeSession,
    ) -> Result<(), String> {
        checked(session.width, session.height)?;
        let slots = tile_slots(session.tile_size);
        let mut limit = slots;
        let mut queue = LoupeTileQueue::trace(self.request.id, slots);
        self.send(app, selected, Update::Begin(session.width, session.height))?;
        let mut count = 0;
        let deadline = Instant::now() + Duration::from_secs(45);
        loop {
            let event = self
                .events
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .map_err(|e| e.to_string())?;
            match event {
                CoreEvent::HeifTilePublished(t)
                    if t.session_id == session.id && t.generation == session.generation =>
                {
                    if !selected.current(self.request.id) || app.runtime.is_stopping() {
                        return Err("Cancelled".into());
                    }
                    let frame = app
                        .heif
                        .take_tile_frame(&session.id, t.generation, t.x, t.y)
                        .map_err(|e| e.to_string())?
                        .ok_or("Expired HEIF tile")?;
                    if frame.buffer().dimensions() != (t.width, t.height)
                        || (slots == SMALL_TILE_SLOTS && t.width.max(t.height) > session.tile_size)
                        || t.x.saturating_add(t.width) > session.width
                        || t.y.saturating_add(t.height) > session.height
                    {
                        return Err("Invalid HEIF tile bounds".into());
                    }
                    send_heif_frame(frame, &mut limit, |dx, dy, frame, allowed| {
                        let (w, h) = frame.buffer().dimensions();
                        if let Some(queue) = &mut queue {
                            queue.ready(
                                self.output.len(),
                                w,
                                h,
                                frame.buffer().as_raw().capacity(),
                            );
                        }
                        self.send_bounded(
                            app,
                            selected,
                            Update::Pixels(Tile {
                                x: t.x + dx,
                                y: t.y + dy,
                                w,
                                h,
                                image: Arc::new(RenderImage::new([frame])),
                            }),
                            allowed,
                            None,
                        )?;
                        if let Some(queue) = &mut queue {
                            queue.sent(self.output.len());
                        }
                        Ok(())
                    })?;
                    count += 1;
                }
                CoreEvent::HeifStatusUpdated(s)
                    if s.session_id == session.id && s.generation == session.generation =>
                {
                    if s.status == HeifDecodeStatus::Complete && count == session.expected_tiles {
                        return Ok(());
                    }
                    return Err(s.message.unwrap_or_else(|| {
                        format!(
                            "HEIF {:?}: {count}/{} tiles",
                            s.status, session.expected_tiles
                        )
                    }));
                }
                _ => {}
            }
        }
    }

    fn artifact(
        &self,
        app: &OxyApp,
        selected: &Selection,
        projection: ImageProjection,
    ) -> Result<(), String> {
        let identity = super::warm::recent::Identity::for_decode(&projection);
        let mut shared = selected.take_original(self.request.id, &projection);
        let mut result = projection.result.ok_or("No full artifact")?;
        use oxy_core::contracts::MediaSatisfaction;
        let upgrading = result.satisfaction == Some(MediaSatisfaction::Interim);
        if upgrading {
            if let Some(key) = result.resource.take() {
                app.media_resources.release(&key.resource_id);
            }
            if let Err(error) = shared {
                // The interim belongs to a replacement source. No upgrade
                // for this subscription can supply the selected image.
                self.request.cancel_full(&app.resource_service);
                return Err(error);
            }
            let deadline = Instant::now() + Duration::from_secs(45);
            loop {
                let event = self
                    .events
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .map_err(|e| e.to_string())?;
                let CoreEvent::ImageProjectionUpdated(update) = event else {
                    continue;
                };
                if update.path != projection.path
                    || update.level != RenderLevel::Full
                    || update.valid_at != projection.valid_at
                    || update.source_revision != projection.source_revision
                    || update.state_revision <= projection.state_revision
                {
                    continue;
                }
                if let Some(error) = update.error {
                    return Err(error);
                }
                if update
                    .result
                    .as_ref()
                    .is_some_and(|result| result.satisfaction == Some(MediaSatisfaction::Satisfied))
                {
                    // A terminal variant still needs the Preview's pinned file
                    // revision. Transfer its lease below even on a mismatch.
                    shared = selected.take_original(self.request.id, &update);
                    result = update.result.ok_or("Missing full result")?;
                    break;
                }
            }
        }
        println!(
            "delivery=artifact kind={:?} origin={:?}",
            result.kind,
            result.image_facts.as_ref().map(|f| f.source.origin)
        );
        if let Some(diagnostics) = &result.diagnostics {
            println!(
                "full_backend={:?} fallback={:?}",
                diagnostics.backend, diagnostics.fallback_reason
            );
            if let (Some(decode), Some(encode), Some(total)) = (
                diagnostics.decode_ms,
                diagnostics.encode_ms,
                diagnostics.total_ms,
            ) {
                println!(
                    "full_decode_ms={decode} full_encode_ms={encode} backend_total_ms={total}"
                );
            }
        }
        let key = result
            .resource
            .take()
            .ok_or("Missing full resource")?
            .resource_id;
        let registry = &app.media_resources;
        let lease = registry.resolve(&key);
        registry.release(&key);
        let id = self.request.id;
        let output = &self.output;
        let cancelled = || output.is_closed() || !selected.current(id) || app.runtime.is_stopping();
        if cancelled() {
            return Err("Cancelled".into());
        }
        let lease = lease.ok_or("Expired full resource")?;
        // Always transfer the new descriptor's lease before rejecting a
        // changed source or reusing a still-live compressed input.
        let mut bytes = if let Some(bytes) = shared? {
            LoupeStage::FullValidationStarted.record(id);
            lease.validate_current().map_err(|e| e.to_string())?;
            #[cfg(feature = "quality-check")]
            println!("selection={} original=shared", self.request.id);
            bytes
        } else {
            LoupeStage::FullReadStarted.record(id);
            Arc::new(
                app.resource_service
                    .materialize_loupe(registry, &lease, cancelled)
                    .map_err(|e| e.to_string())?,
            )
        };
        LoupeStage::FullBytesReady.record(id);
        drop(lease);
        if cancelled() {
            return Err("Cancelled".into());
        }
        // Materialize once under the same source lease as ordinary Full.
        // The selected view keeps compressed bytes, never a giant raster.
        if oxy_media::LargeJpeg::needed(&bytes) {
            let source = oxy_media::LargeJpeg::open_shared(bytes, result.geometry)
                .map_err(|e| format!("Large JPEG ({:?}): {e}", result.geometry))?;
            return self.send(app, selected, Update::Paged(Arc::new(source)));
        }
        let centered = self.initial.is_some();
        let prepared = self
            .warm
            .take_for(
                self.selection_generation,
                &self.request.path,
                &bytes,
                result.geometry,
                cancelled,
            )
            .map_err(|e| e.to_string())?;
        let mut pixels = if let Some(warm) = prepared {
            if std::env::var_os("OXY_PREVIEW_TRACE").as_deref() == Some("1".as_ref()) {
                println!("selection={} predecoded=hit", self.request.id);
            }
            warm
        } else if let Some(source) = identity.as_ref().and_then(|key| {
            self.warm
                .join(self.request.id, key, &mut bytes, centered, cancelled)
        }) {
            if std::env::var_os("OXY_PREVIEW_TRACE").as_deref() == Some("1".as_ref()) {
                println!("selection={} predecoded=joined", self.request.id);
            }
            Pixels::Source(source)
        } else {
            LoupeStage::FullDecodeStarted.record(id);
            // An interim can finish long before color conversion starts.
            // Only lend the idle helper to a still-centered TIFF upgrade.
            let zooming = || {
                use oxy_core::contracts::AssetKind;
                centered
                    || (upgrading
                        && AssetKind::from_path(&self.request.path) == Some(AssetKind::Tiff)
                        && selected.upgrade_view(id).is_some())
            };
            let decoded = oxy_media::zoom_artifact_source(&bytes, &result, zooming, cancelled);
            Pixels::Source(decoded.map_err(|e| e.to_string())?)
        };
        // A claim may have switched to the producer's allocation. Sample
        // only the input held by Full now, even when another reader shares it.
        pixels.record_storage(id, bytes.capacity());
        drop(bytes);
        // A cached sensor development can have a confirmed zoom target
        // just like an upgrade. Sample once before the first tile.
        let developed = identity.is_some()
            && result.kind == oxy_core::contracts::PreviewKind::Developed
            && matches!(pixels, Pixels::Source(_));
        let target = if upgrading || developed {
            selected.upgrade_view(id)
        } else {
            self.initial
        };
        self.send_frames(
            app,
            selected,
            pixels.dimensions(),
            delivery_rects(&pixels, target, |stage| {
                stage.record(id);
            }),
            None,
            |x, y, w, h| pixels.next_frame(x, y, w, h),
        )
    }

    fn send_frames(
        &self,
        app: &OxyApp,
        selected: &Selection,
        size: (u32, u32),
        rects: impl Iterator<Item = (u32, u32, u32, u32)>,
        token: Option<&CancellationToken>,
        mut frame: impl FnMut(u32, u32, u32, u32) -> Result<image::Frame, oxy_media::MediaError>,
    ) -> Result<(), String> {
        let id = self.request.id;
        let (width, height) = size;
        checked(width, height)?;
        let mut queue = LoupeTileQueue::trace(id, LARGE_TILE_SLOTS);
        let send = |update| self.send_bounded(app, selected, update, LARGE_TILE_SLOTS, token);
        send(Update::Begin(width, height))?;
        for (index, (x, y, w, h)) in rects.enumerate() {
            if self.cancelled(app, selected, token) {
                return Err("Cancelled".into());
            }
            let tile = frame(x, y, w, h).map_err(|e| e.to_string())?;
            if let Some(queue) = &mut queue {
                queue.ready(self.output.len(), w, h, tile.buffer().as_raw().capacity());
            }
            let image = Arc::new(RenderImage::new([tile]));
            send(Update::Pixels(Tile { x, y, w, h, image }))?;
            if let Some(queue) = &mut queue {
                queue.sent(self.output.len());
            }
            if index == 0 {
                LoupeStage::FirstTileSent.record(id);
            }
        }
        if self.cancelled(app, selected, token) {
            return Err("Cancelled".into());
        }
        LoupeStage::FullTilesSent.record(id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxy_core::contracts::PreviewPriority;

    #[test]
    fn centered_jpeg_delivers_focus_then_viewport_without_reordering_small_hits() {
        use oxy_core::contracts::AssetKind;
        use oxy_media::NativePixels;

        let size = (3073, 2051);
        let view = CenteredActual::new((1200., 400.), 2.);
        let original: Vec<_> = tile_rects(size).collect();
        let mut rgb = image::RgbImage::new(size.0, size.1);
        for &(x, y, _, _) in &original {
            rgb.put_pixel(x, y, image::Rgb([(x / 1024) as u8, (y / 1024) as u8, 49]));
        }
        let mut pixels = Pixels::Source(NativePixels::Rgb(rgb));
        let unexpected = |_| panic!("row-order delivery has no centered target");
        assert!(delivery_rects(&pixels, None, unexpected).eq(original.iter().copied()));
        let sent = std::cell::Cell::new(0usize);
        let mut stages = Vec::new();
        let mut order: Vec<_> = delivery_rects(&pixels, view, |stage| {
            stages.push((stage, sent.get()));
        })
        .inspect(|_| sent.set(sent.get() + 1))
        .collect();
        assert!(matches!(
            stages.as_slice(),
            [
                (LoupeStage::CenteredFocusSent, 2),
                (LoupeStage::CenteredViewportSent, 6)
            ]
        ));
        // The focus straddles two rows. Four more tiles cover the viewport.
        assert_eq!(
            &order[..6],
            &[
                original[1],
                original[5],
                original[0],
                original[2],
                original[4],
                original[6]
            ]
        );
        order.sort_by_key(|&(x, y, ..)| (y, x));
        assert_eq!(order, original);
        assert_eq!(order.last(), Some(&(3072, 2048, 1, 3)));

        let check = |pixels: &mut Pixels| {
            for (x, y, w, h) in delivery_rects(pixels, view, |_| {}) {
                let tile = pixels.next_frame(x, y, w, h).unwrap();
                assert_eq!(tile.buffer().dimensions(), (w, h));
                assert_eq!(
                    tile.buffer().get_pixel(0, 0).0,
                    [49, (y / 1024) as u8, (x / 1024) as u8, 255]
                );
            }
        };
        check(&mut pixels);
        let Pixels::Source(source) = pixels else {
            unreachable!()
        };
        let mut prepared =
            Pixels::prepare(source, AssetKind::Jpeg, 0, 0, || Some(64 * 1024 * 1024))
                .unwrap()
                .unwrap();
        assert!(matches!(prepared, Pixels::Tiles { .. }));
        assert!(delivery_rects(&prepared, view, unexpected).eq(original));
        check(&mut prepared);
    }

    #[test]
    fn centered_jpeg_delivers_late_prepared_focus_before_the_edges() {
        let size = (24 * 1024 + 7, 16);
        let rgb =
            image::RgbImage::from_fn(size.0, size.1, |x, _| image::Rgb([0, 0, (x / 1024) as u8]));
        let mut pixels = Pixels::prepare(
            oxy_media::NativePixels::Rgb(rgb),
            oxy_core::contracts::AssetKind::Jpeg,
            0,
            0,
            || Some(2 * 1024 * 1024),
        )
        .unwrap()
        .unwrap();
        assert!(delivery_rects(&pixels, None, |_| panic!()).eq(tile_rects(size)));
        let view = CenteredActual::new((2600., 16.), 1.);
        let mut columns = Vec::new();
        for (x, y, w, h) in delivery_rects(&pixels, view, |_| {}) {
            let frame = pixels.next_frame(x, y, w, h).unwrap();
            columns.push(frame.buffer().get_pixel(0, 0)[0]);
        }
        assert_eq!(&columns[..4], &[11, 12, 10, 13]);
        columns.sort_unstable();
        assert!(columns.into_iter().eq(0..25));
    }

    #[test]
    fn a_centered_z6_view_reads_one_band_across_the_original_seam() {
        let size = (6048, 4024);
        for (viewport, scale) in [((1200., 720.), 1.), ((551., 512.), 2.)] {
            let target = CenteredActual::new(viewport, scale).unwrap();
            let (_, visible) = target.regions(size);
            assert!(visible.y < 2048 && visible.y + visible.h > 2048);
            let sent = std::cell::Cell::new(0);
            let mut end = None;
            let tiles: Vec<_> = strip_rects(
                size,
                || Some(target),
                |stage| {
                    if matches!(stage, LoupeStage::CenteredViewportSent) {
                        end = Some(sent.get());
                    }
                },
            )
            .inspect(|_| sent.set(sent.get() + 1))
            .collect();
            let viewport_tiles = &tiles[..end.unwrap()];
            assert_eq!(viewport_tiles.len(), 2);
            assert!(
                viewport_tiles
                    .iter()
                    .all(|&(_, y, _, h)| { y <= visible.y && y + h >= visible.y + visible.h })
            );
        }
    }

    #[test]
    fn tiff_prioritizes_only_unread_tiles_when_zoom_arrives_between_reads() {
        for size in [(8256, 5504), (6048, 4024)] {
            let mut original = Vec::new();
            let bands: &[u32] = if size.1 == 4024 {
                &[476, 1024, 1024, 1024, 476]
            } else {
                &[1024, 1024, 1024, 1024, 1024, 384]
            };
            let mut y = 0;
            for &height in bands {
                original.extend(tile_rects((size.0, height)).map(|(x, _, w, h)| (x, y, w, h)));
                y += height;
            }
            assert_eq!(y, size.1);
            let target = CenteredActual::new((1234., 916.), 2.).unwrap();
            let (focus, viewport) = target.regions(size);
            let last = original
                .iter()
                .rposition(|&(x, y, _, _)| x < focus.x + focus.w && y < focus.y + focus.h)
                .unwrap();
            for prefix in 0..=original.len() {
                let sent = std::cell::Cell::new(0);
                let mut stages = Vec::new();
                let mut observed = false;
                let actual: Vec<_> = strip_rects(
                    size,
                    || {
                        assert!(!observed, "later views cannot move the target");
                        observed = sent.get() == prefix;
                        observed.then_some(target)
                    },
                    |stage| stages.push((stage, sent.get())),
                )
                .inspect(|_| sent.set(sent.get() + 1))
                .collect();
                if prefix > last {
                    assert_eq!(actual, original);
                    assert!(stages.is_empty());
                    continue;
                }
                let mut expected = original.clone();
                let rank = |&(x, y, w, h): &(u32, u32, u32, u32)| {
                    let outside = |r: Region| {
                        x >= r.x + r.w || y >= r.y + r.h || x + w <= r.x || y + h <= r.y
                    };
                    usize::from(outside(focus)) + usize::from(outside(viewport))
                };
                expected[prefix..].sort_by_key(rank);
                assert_eq!(actual, expected, "size {size:?}, sent {prefix}");
                let covered = |group| {
                    prefix
                        + actual[prefix..]
                            .iter()
                            .take_while(|tile| rank(tile) <= group)
                            .count()
                };
                assert!(matches!(stages.as_slice(), [
                    (LoupeStage::CenteredFocusSent, n),
                    (LoupeStage::CenteredViewportSent, m),
                ] if *n == covered(0) && *m == covered(1)));
            }
        }
    }

    #[test]
    fn centered_delivery_reports_only_complete_groups() {
        let pixels = Pixels::Source(oxy_media::NativePixels::Rgba(image::RgbaImage::new(
            2048, 32,
        )));
        let target = CenteredActual::new((80., 32.), 1.);
        // Both tiles touch the focus. Dropping the iterator after one
        // rectangle leaves both groups incomplete.
        assert_eq!(
            delivery_rects(&pixels, target, |_| panic!())
                .take(1)
                .count(),
            1
        );
        let mut stages = Vec::new();
        assert_eq!(
            delivery_rects(&pixels, target, |stage| stages.push(stage)).count(),
            2
        );
        assert!(matches!(
            stages.as_slice(),
            [
                LoupeStage::CenteredFocusSent,
                LoupeStage::CenteredViewportSent
            ]
        ));
    }

    #[test]
    fn completion_follows_queued_tiles_without_reserving_more_pixels() {
        use async_channel::TrySendError;
        for queued in [LARGE_TILE_SLOTS, SMALL_TILE_SLOTS - 1, SMALL_TILE_SLOTS] {
            let (tx, rx) = async_channel::bounded(SMALL_TILE_SLOTS);
            for n in 0..queued {
                tx.try_send(Update::Begin(n as u32, 512)).unwrap();
            }
            let finish = || try_send(&tx, Update::Finished(Ok(())), LARGE_TILE_SLOTS);
            if queued == SMALL_TILE_SLOTS {
                assert!(matches!(finish(), Err(TrySendError::Full(_))));
            } else {
                finish().unwrap();
                for n in 0..queued {
                    assert!(matches!(rx.try_recv(), Ok(Update::Begin(i, 512)) if i == n as u32));
                }
                assert!(matches!(rx.try_recv(), Ok(Update::Finished(Ok(())))));
            }
            rx.close();
            assert!(matches!(finish(), Err(TrySendError::Closed(_))));
        }
    }

    #[test]
    fn heif_grid_limits_large_cells_and_splits_only_oversized_frames() {
        let mut slots = LARGE_TILE_SLOTS;
        for (w, h, expected) in [(1024, 1024, 6), (2200, 2560, 1), (128, 16, 1)] {
            let frame = image::Frame::new(image::RgbaImage::new(w, h));
            let original = frame.buffer().as_ptr();
            send_heif_frame(frame, &mut slots, |x, y, frame, limit| {
                assert_eq!((x, y, limit), (0, 0, expected));
                assert_eq!(frame.buffer().as_ptr(), original);
                Ok(())
            })
            .unwrap();
        }
        let mut pixels = image::RgbaImage::new(3073, 2048);
        pixels.put_pixel(3072, 2047, image::Rgba([5, 8, 13, 21]));
        let mut area = 0;
        let mut slots = LARGE_TILE_SLOTS;
        send_heif_frame(
            image::Frame::new(pixels),
            &mut slots,
            |x, y, frame, limit| {
                let (w, h) = frame.buffer().dimensions();
                assert!(limit * w as usize * h as usize <= QUEUE_PIXELS);
                area += w * h;
                if (x, y) == (3072, 1024) {
                    assert_eq!(frame.buffer().get_pixel(0, 1023).0, [5, 8, 13, 21]);
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(area, 3073 * 2048);
    }

    #[test]
    fn pending_tiles_share_the_same_byte_limit_and_stop_on_close() {
        use async_channel::TrySendError;
        for (edge, limit) in [(512, 24), (513, 6), (1024, 6)] {
            let (tx, rx) = async_channel::bounded(SMALL_TILE_SLOTS);
            let send = || try_send(&tx, Update::Begin(edge, edge), tile_slots(edge));
            for _ in 0..limit {
                send().unwrap();
            }
            assert!(matches!(send(), Err(TrySendError::Full(_))));
            assert!(rx.len() * edge as usize * edge as usize * 4 <= 24 * 1024 * 1024);
            rx.try_recv().unwrap();
            send().unwrap();
            rx.close();
            assert!(matches!(send(), Err(TrySendError::Closed(_))));
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    #[test]
    #[ignore = "requires the local Nikon D850 TIFF"]
    fn cancelling_tiff_after_a_recent_fit_hit_unblocks_the_full_tile_queue() {
        use crate::app::{
            profile::Profile,
            services::{Services, isolate_preview_registry},
        };
        let _registry = isolate_preview_registry();
        let profile = Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0).unwrap();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/cameras/nikon_d850.tif")
            .canonicalize()
            .unwrap();
        for id in 1..=2 {
            let photo = services
                .preview(Request::new(id, path.clone()))
                .recv_blocking()
                .unwrap()
                .unwrap();
            assert_eq!(photo.reused, id == 2);
        }
        let updates = services.full();
        let deadline = Instant::now() + Duration::from_secs(10);
        while updates.len() < LARGE_TILE_SLOTS {
            assert!(!updates.is_closed() && Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        // Keep both the selected consumer and the full queue alive. Only the
        // Core session token can end the producer without another receive.
        assert!(
            services
                .core
                .resource_service
                .cancel_preview(path, RenderLevel::Full, "full-2")
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        while !updates.is_closed() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(updates.len(), LARGE_TILE_SLOTS + 1);
        assert!(matches!(updates.try_recv(), Ok(Update::Begin(8256, 5504))));
        for _ in 1..LARGE_TILE_SLOTS {
            assert!(matches!(updates.try_recv(), Ok(Update::Pixels(_))));
        }
        assert!(matches!(updates.try_recv(), Ok(Update::Finished(Err(_)))));
        assert!(services.core.shutdown(Duration::from_secs(3)));
        let stats = services.core.media_resources.stats();
        assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
    }

    #[test]
    #[ignore = "requires the local landscape, rotated and Adobe RGB camera JPEGs"]
    fn centered_jpeg_matches_row_order_for_every_camera_tile() {
        compare_camera_tiles(
            &[
                "nikon_z50.JPG",
                "canon_eos_r6.JPG",
                "nikon_z7.JPG",
                "sony_a7r_iiia.JPG",
            ],
            false,
        );
    }

    #[test]
    #[ignore = "requires the local camera JPEGs and sony_fx3.JPG"]
    fn centered_prepared_tiles_match_every_pixel_of_a_cold_full() {
        compare_camera_tiles(
            &[
                "nikon_z50.JPG",
                "canon_eos_r6.JPG",
                "DSC_0293.JPG",
                "fujifilm_gfx_50s_ii.JPG",
            ],
            true,
        );
    }

    #[test]
    #[ignore = "requires the local 2043.ARW and RAW development"]
    fn centered_raw_upgrade_matches_row_order_for_every_camera_tile() {
        compare_camera_tiles(&["2043.ARW"], false);
    }

    #[test]
    #[ignore = "requires Nikon D850 and Z6 TIFF fixtures"]
    fn centered_tiff_upgrade_matches_row_order_for_every_camera_tile() {
        compare_camera_tiles(&["nikon_d850.tif", "nikon_z_6.tif"], false);
    }

    fn compare_camera_tiles(names: &[&str], prefetch: bool) {
        use oxy_core::contracts::AssetKind;
        let _registry = crate::app::services::isolate_preview_registry();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = crate::app::services::Services::start(
            Arc::new(app),
            events,
            async_channel::bounded(1).0,
        )
        .unwrap();
        let folder =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        for (index, name) in names.iter().enumerate() {
            let path = folder.join(name).canonicalize().unwrap();
            let upgrade = matches!(
                AssetKind::from_path(&path),
                Some(AssetKind::Raw | AssetKind::Tiff)
            );
            let mut reference = std::collections::BTreeMap::new();
            let mut size = None;
            // The third RAW pass has a cached development and a zoom.
            let passes = if AssetKind::from_path(&path) == Some(AssetKind::Raw) {
                3
            } else {
                2
            };
            for pass in 0..passes {
                let mut remaining = reference.clone();
                let id = 6 * index + 2 * pass + 1;
                let hits = services.warm.hits();
                let prepare = prefetch && pass == 1;
                if prepare {
                    services.warm.clear();
                    services.select_grid(Request::new(id - 1, folder.join("sony_fx3.JPG")));
                    let generation = services.warm.begin(std::slice::from_ref(&path));
                    services
                        .neighbors
                        .try_send(Some(crate::app::services::NeighborBatch {
                            id: id - 1,
                            candidates: vec![(path.clone(), None)],
                            sharpen: false,
                            generation,
                        }))
                        .unwrap();
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while !services.warm.contains(&path) {
                        assert!(Instant::now() < deadline, "waiting for {name}");
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
                let request = Request::new(id, path.clone());
                services.preview(request).recv_blocking().unwrap().unwrap();
                // A TIFF strip can start delivering before the next draw.
                // RAW still receives its target during the interim upgrade.
                let centered = if upgrade { pass != 1 } else { pass == 1 };
                let target = centered.then(|| CenteredActual::new((534., 400.), 2.).unwrap());
                let updates = if AssetKind::from_path(&path) == Some(AssetKind::Tiff) {
                    services.update_upgrade_view(id, target);
                    services.full()
                } else if upgrade {
                    let updates = services.full();
                    services.update_upgrade_view(id, target);
                    updates
                } else {
                    services.full_with(Default::default(), target)
                };
                let mut count = 0;
                let mut area = 0_u64;
                loop {
                    match updates.recv_blocking().unwrap() {
                        Update::Paged(_) => panic!("unexpected paged fixture"),
                        Update::Begin(w, h) => assert_eq!(*size.get_or_insert((w, h)), (w, h)),
                        Update::Pixels(tile) => {
                            let key = (tile.x, tile.y, tile.w, tile.h);
                            if count == 0 {
                                if let Some(target) = target.filter(|_| {
                                    !prepare
                                        || matches!(
                                            *name,
                                            "DSC_0293.JPG" | "fujifilm_gfx_50s_ii.JPG"
                                        )
                                }) {
                                    // The focus can straddle a tile boundary.
                                    let (focus, _) = target.regions(size.unwrap());
                                    assert!((tile.x..tile.x + tile.w).contains(&focus.x), "{name}");
                                    assert!((tile.y..tile.y + tile.h).contains(&focus.y), "{name}");
                                } else {
                                    assert_eq!((tile.x, tile.y), (0, 0));
                                }
                            }
                            if pass == 0 {
                                assert!(reference.insert(key, tile.image).is_none());
                            } else {
                                let expected = remaining.remove(&key).unwrap();
                                assert!(
                                    tile.image.as_bytes(0).unwrap()
                                        == expected.as_bytes(0).unwrap(),
                                    "{name} {key:?}"
                                );
                            }
                            count += 1;
                            area += u64::from(key.2) * u64::from(key.3);
                        }
                        Update::Finished(result) => {
                            result.unwrap();
                            break;
                        }
                    }
                }
                let (width, height) = size.unwrap();
                assert_eq!(area, u64::from(width) * u64::from(height));
                let size = (width, height);
                let ordinary = tile_rects(size).count();
                if count != ordinary {
                    assert_eq!(AssetKind::from_path(&path), Some(AssetKind::Tiff));
                    assert_eq!(
                        count,
                        strip_rects(size, || None, |_| unreachable!()).count()
                    );
                }
                assert_eq!(services.warm.hits() - hits, usize::from(prepare), "{name}");
                assert!(remaining.is_empty());
            }
        }
        assert!(services.core.shutdown(Duration::from_secs(3)));
    }

    #[test]
    #[ignore = "requires DSC00449.HIF and a native HEIF decoder"]
    fn native_loupe_delivers_base_and_full_independently() {
        use oxy_core::resources::service::LoupeOptions;
        let _registry = crate::app::services::isolate_preview_registry();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/DSC00449.HIF")
            .canonicalize()
            .unwrap();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = crate::app::services::Services::start(
            Arc::new(app),
            events,
            async_channel::bounded(1).0,
        )
        .unwrap();
        let start = Instant::now();
        let display = services.open(Request::new(1, path.clone()), Some(LoupeOptions::default()));
        let updates = display.full.unwrap();
        let mut tiles = Vec::new();
        let mut first = None;
        loop {
            match updates.recv_blocking().unwrap() {
                Update::Paged(_) => panic!("Unexpected oversized fixture"),
                Update::Begin(w, h) => assert_eq!((w, h), (4672, 7008)),
                Update::Pixels(tile) => {
                    first.get_or_insert_with(|| start.elapsed());
                    tiles.push(tile);
                }
                Update::Finished(result) => {
                    result.unwrap();
                    break;
                }
            }
        }
        let all = start.elapsed();
        assert_eq!(tiles.iter().map(|t| t.w * t.h).sum::<u32>(), 4672 * 7008);
        let photo = display.base.recv_blocking().unwrap().unwrap();
        if cfg!(any(target_os = "macos", target_os = "windows")) {
            let logical = Some((4672, 7008).into());
            let grid = crate::browsing::grid::thumbnail(
                &services.core,
                path,
                "grid-size".into(),
                PreviewPriority::Visible,
                || false,
            )
            .unwrap();
            assert_eq!(grid.display_size, logical);
            assert_eq!(photo.display_size, logical);
            let mut sizes = vec![photo.size];
            while let Ok(base) = display.base.recv_blocking() {
                let base = base.unwrap();
                assert_eq!(base.display_size, logical);
                sizes.push(base.size);
            }
            assert_eq!(sizes.last(), Some(&(1080, 1616)), "{sizes:?}");
            println!("base sizes={sizes:?}");
        }
        if cfg!(target_os = "macos") {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/DSC00511.HIF")
                .canonicalize()
                .unwrap();
            let next = services.open(Request::new(2, path), Some(LoupeOptions::default()));
            assert_eq!(
                next.base.recv_blocking().unwrap().unwrap().size,
                (1080, 1616)
            );
            while let Ok(update) = next.full.as_ref().unwrap().recv_blocking() {
                if let Update::Finished(result) = update {
                    result.unwrap();
                    break;
                }
            }
            assert!(next.base.recv_blocking().is_err());
        }
        println!(
            "base={:?} base_core={:?} first={:?} all={all:?} tiles={}",
            photo.size,
            photo.ready,
            first.unwrap(),
            tiles.len()
        );
        services.cancel();
        assert!(services.core.shutdown(Duration::from_secs(5)));
        assert_eq!(services.core.runtime.active_workers(), 0);
    }

    #[test]
    #[ignore = "requires DSC00529.ARW and DSC00449.HIF"]
    fn mixed_camera_delivery_releases_resources() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
        verify_deliveries(
            ["DSC00529.ARW", "DSC00449.HIF"].map(|file| root.join(file).canonicalize().unwrap()),
            Duration::ZERO,
            None,
        );
    }

    // No dependency on an unobscured window. This measures host CPU images and
    // leases only. Use the window replay independently for GPU and frame times.
    #[test]
    #[ignore = "requires OXY_GPUI_SOAK_DIR with twelve ordinary camera JPEGs"]
    fn repeated_camera_delivery_drains_after_soak() {
        let root = std::fs::canonicalize(std::env::var_os("OXY_GPUI_SOAK_DIR").unwrap()).unwrap();
        let mut paths: Vec<_> = std::fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg")))
            .collect();
        paths.sort();
        assert_eq!(paths.len(), 12);
        let seconds = std::env::var("OXY_GPUI_SOAK_SECONDS").map_or(1800, |s| s.parse().unwrap());
        let dwell = std::env::var("OXY_GPUI_SOAK_DWELL_MS").map_or(3000, |s| s.parse().unwrap());
        let scan = std::env::var_os("OXY_GPUI_SOAK_SCAN_DIR").map(std::path::PathBuf::from);
        let start = Instant::now();
        let sequence = paths
            .into_iter()
            .cycle()
            .enumerate()
            .take_while(|(i, _)| *i < 12 || start.elapsed().as_secs() < seconds)
            .map(|(_, p)| p);
        verify_deliveries(sequence, Duration::from_millis(dwell), scan);
    }

    // Reuse nonblocking diagnostics. A contended queue must not look drained.
    fn background_drained(app: &OxyApp, start: Instant) -> bool {
        let tags = app.tag_scan.status();
        assert!(!tags.cancelled && tags.failed == 0);
        let snapshot = app.queue_diagnostics.collect(Instant::now()).unwrap();
        if snapshot.stale_queues.iter().any(|q| q == "libraryIndex") {
            return false;
        }
        let index = snapshot
            .queues
            .iter()
            .find(|q| q.name == "libraryIndex")
            .unwrap();
        let drained = index.active.is_empty() && index.pending.is_empty();
        println!(
            "elapsed_ms={} tag_steps={} embedded={} scanning={} indexing={}",
            start.elapsed().as_millis(),
            tags.processed,
            tags.reading_embedded,
            tags.running,
            !drained,
        );
        !tags.running && tags.processed > 0 && drained
    }

    fn verify_deliveries(
        paths: impl IntoIterator<Item = std::path::PathBuf>,
        dwell: Duration,
        scan: Option<std::path::PathBuf>,
    ) {
        let _registry = crate::app::services::isolate_preview_registry();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = crate::app::services::Services::start(
            Arc::new(app),
            events,
            async_channel::bounded(1).0,
        )
        .unwrap();
        let start = Instant::now();
        if let Some(root) = &scan {
            services.core.library_service.add_root(root).unwrap();
            services.core.tag_scan.start(None).unwrap();
        }
        for (id, path) in paths.into_iter().enumerate() {
            let selected = Instant::now();
            let request = Request::new(id + 1, path.clone());
            let photo = services
                .preview(request.clone())
                .recv_blocking()
                .unwrap()
                .unwrap();
            let details = services.details(request);
            let updates = services.full();
            let thumb = crate::browsing::grid::thumbnail(
                &services.core,
                path.clone(),
                format!("test-{id}"),
                PreviewPriority::Visible,
                || false,
            )
            .unwrap();
            assert_eq!(
                details.recv_blocking().unwrap().unwrap().details.asset.path,
                path
            );
            let mut expected = 0u64;
            let mut tiles = Vec::new();
            loop {
                match updates.recv_blocking().unwrap() {
                    Update::Paged(_) => panic!("Unexpected oversized fixture"),
                    Update::Begin(w, h) => expected = u64::from(w) * u64::from(h),
                    Update::Pixels(tile) => tiles.push(tile),
                    Update::Finished(result) => {
                        result.unwrap();
                        break;
                    }
                }
            }
            assert!(expected > 0);
            let received = tiles
                .iter()
                .map(|t| u64::from(t.w) * u64::from(t.h))
                .sum::<u64>();
            assert_eq!(expected, received);
            println!(
                "delivery={} tile_bytes={} preview_reused={} ready_ms={:.2}",
                id + 1,
                received * 4,
                photo.reused,
                selected.elapsed().as_secs_f64() * 1000.,
            );
            if scan.is_some() {
                background_drained(&services.core, start);
            }
            std::thread::sleep(dwell);
            drop((photo, thumb, tiles));
        }
        let registry = &services.core.media_resources;
        let stats = registry.stats();
        println!(
            "immediate leases={} reads={}",
            stats.ui_leased, stats.read_leased
        );
        if scan.is_some() {
            let deadline = Instant::now() + Duration::from_secs(60);
            while !background_drained(&services.core, start) {
                assert!(Instant::now() < deadline, "background work did not drain");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if stats.ui_leased > 0 || stats.read_leased > 0 {
            std::thread::sleep(registry.limits().publish_grace + Duration::from_millis(250));
        }
        let stats = registry.stats();
        assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
        assert!(services.core.shutdown(Duration::from_secs(3)));
        assert_eq!(services.core.runtime.active_workers(), 0);
    }

    #[test]
    #[ignore = "requires DSC00529.ARW and its unrotated JpgFromRaw reference"]
    fn camera_pair_at_actual_pixels() {
        let _registry = crate::app::services::isolate_preview_registry();
        let profile = crate::app::profile::Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let services = crate::app::services::Services::start(
            Arc::new(app),
            events,
            async_channel::bounded(1).0,
        )
        .unwrap();
        let raw = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/DSC00529.ARW")
            .canonicalize()
            .unwrap();
        let reference = image::open(std::env::var_os("OXY_CAMERA_JPEG").unwrap())
            .unwrap()
            .rotate90()
            .into_rgb8();
        let _preview = services
            .preview(Request::new(1, raw))
            .recv_blocking()
            .unwrap()
            .unwrap();
        let updates = services.full();
        let mut errors = [0u64; 3];
        let mut pixels = 0u64;
        loop {
            match updates.recv_blocking().unwrap() {
                Update::Paged(_) => panic!("Unexpected oversized fixture"),
                Update::Begin(w, h) => assert_eq!((w, h), reference.dimensions()),
                Update::Pixels(tile) => {
                    for (i, pixel) in tile
                        .image
                        .as_bytes(0)
                        .unwrap()
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .enumerate()
                    {
                        let rgb = reference
                            .get_pixel(tile.x + i as u32 % tile.w, tile.y + i as u32 / tile.w);
                        for c in 0..3 {
                            errors[c] += u64::from(rgb[c].abs_diff(pixel[2 - c]));
                        }
                        pixels += 1;
                    }
                }
                Update::Finished(result) => {
                    result.unwrap();
                    break;
                }
            }
        }
        assert_eq!(
            pixels,
            u64::from(reference.width()) * u64::from(reference.height())
        );
        let mean = errors.map(|value| value as f64 / pixels as f64);
        println!("paired pixels={pixels} mean_rgb_error={mean:?}");
        assert!(mean.iter().all(|v| *v <= 3.));
        assert!(services.core.shutdown(Duration::from_secs(3)));
    }
}
