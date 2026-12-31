//! Isolated window replay. The frame callback is an application proxy, not GPU presentation.
use super::{Command, Loupe, LoupeStage, Viewer, geometry, region};
use gpui::{Context, Window};
use oxy_core::resources::diagnostics::LoupeView;
use std::time::{Duration, Instant};

const FRAME_TIMEOUT: Duration = Duration::from_secs(10);

// On a real window a frame callback can run after a merge but before
// layout. Only observe_layer knows what was drawn for the current input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Drawn {
    Empty,
    Base,
    Focus,
    Target,
}

pub(crate) struct ZoomProbe {
    selected: Instant,
    last_frame: Instant,
    input: Option<Instant>,
    rapid: bool,
    interval: Duration,
    pan: Option<(usize, Instant)>,
    awaiting_layer: Option<LoupeView>,
    pending_focus_scale: Option<f32>,
    drawn: Drawn,
    first_layer: bool,
    first_zoom_tile: bool,
    response_layer: Option<(Duration, (f32, f32))>,
    response: bool,
    focus: bool,
    viewport: bool,
    #[cfg(feature = "quality-check")]
    pub(crate) playback: Option<super::video::replay::Playback>,
}

impl ZoomProbe {
    pub fn new(rapid: bool) -> Self {
        let selected = Instant::now();
        Self {
            selected,
            last_frame: selected,
            input: None,
            rapid,
            interval: if std::env::var_os("OXY_GPUI_SLOW_TOUR").is_some() {
                Duration::from_millis(500)
            } else {
                Duration::from_millis(80)
            },
            pan: std::env::var_os("OXY_GPUI_PAN").map(|_| (0, Instant::now())),
            awaiting_layer: None,
            pending_focus_scale: None,
            drawn: Drawn::Empty,
            first_layer: false,
            first_zoom_tile: false,
            response_layer: None,
            response: false,
            focus: false,
            viewport: false,
            #[cfg(feature = "quality-check")]
            playback: None,
        }
    }

    fn begin_view(&mut self, id: usize, view: LoupeView) {
        // The trace is optional. The replay always waits for its own draw,
        // even when it reuses all the pixels from the previous viewport.
        view.input(id);
        self.awaiting_layer = Some(view);
        self.pending_focus_scale = None;
        self.drawn = Drawn::Empty;
    }

    // Only a new tile intersecting the original target can complete it.
    // Page merges use their own revision, and a hidden crop can delay drawing.
    pub(super) fn observe_full_tile(&mut self, id: usize, loupe: &Loupe) {
        let (Some(scale), Some(size), Some(tile)) =
            (self.pending_focus_scale, loupe.size, loupe.tiles.last())
        else {
            return;
        };
        // An immediate zoom can precede the first layout of this selection.
        let Some(target) = region::CenteredActual::new(loupe.viewport, scale) else {
            return;
        };
        let (focus, _) = target.regions(size);
        if focus.overlap(tile) > 0 && focus.covered_by(&loupe.tiles) {
            LoupeView::Actual.focus_merged(id);
            self.pending_focus_scale = None;
        }
    }

    // Observe the constructed layer before a page retarget can change its state.
    // A partial tile alone does not establish a drawable base.
    pub(super) fn observe_layer(
        &mut self,
        id: usize,
        loupe: &super::Loupe,
        frame: &geometry::Frame,
        zoom: bool,
        photo: bool,
    ) {
        if !self.first_zoom_tile
            && self.input.is_some()
            && loupe.zoom_tile == super::ZoomTile::Visible
        {
            LoupeStage::FirstZoomTileLayer.record(id);
            self.first_zoom_tile = true;
        }
        if let Some(view) = self.awaiting_layer {
            let drawn = drawn_layer(view, loupe, frame, zoom, photo);
            if !matches!(view, LoupeView::Fit) && self.drawn < Drawn::Focus && drawn >= Drawn::Focus
            {
                view.focus_layer(id);
                self.pending_focus_scale = None;
            }
            self.drawn = self.drawn.max(drawn);
            if matches!(view, LoupeView::Actual)
                && self.drawn >= Drawn::Base
                && self.response_layer.is_none()
            {
                self.response_layer = self.input.map(|input| (input.elapsed(), loupe.viewport));
            }
            if self.drawn == Drawn::Target {
                view.target_layer(id);
                self.awaiting_layer = None;
            }
        }
        if self.first_layer {
            return;
        }
        let stage = if let Some(image) = &frame.image
            && loupe.draws_base(image, frame.size, zoom)
        {
            if photo {
                LoupeStage::FirstPhotoLayer
            } else if loupe
                .interim
                .as_ref()
                .is_some_and(|i| std::sync::Arc::ptr_eq(i, image))
            {
                LoupeStage::FirstInterimLayer
            } else {
                LoupeStage::FirstThumbnailLayer
            }
        } else if loupe.done && !loupe.tiles.is_empty() && loupe.error.is_none() {
            LoupeStage::FirstFullLayer
        } else {
            return;
        };
        stage.record(id);
        self.first_layer = true;
    }
}

// Each step needs its own draw. A thumbnail, the first visible tile, or
// the old page's completion flag cannot establish viewport coverage.
fn drawn_layer(
    view: LoupeView,
    loupe: &Loupe,
    frame: &geometry::Frame,
    zoom: bool,
    photo: bool,
) -> Drawn {
    let draws_base = frame
        .image
        .as_ref()
        .is_some_and(|image| loupe.draws_base(image, frame.size, zoom));
    if matches!(view, LoupeView::Fit) {
        return match (!zoom && draws_base, photo) {
            (false, _) => Drawn::Empty,
            (true, false) => Drawn::Base,
            (true, true) => Drawn::Target,
        };
    }
    if !zoom || loupe.factor != 1. {
        return Drawn::Empty;
    }
    let visible = loupe.zoom_tile == super::ZoomTile::Visible
        || (loupe.tiles.is_empty() && draws_base && photo);
    let base = frame.image.as_ref().map(|image| (image, None));
    if visible && let Some((true, viewport)) = coverage(loupe, base, photo, None) {
        return if viewport {
            Drawn::Target
        } else {
            Drawn::Focus
        };
    }
    if draws_base {
        Drawn::Base
    } else {
        Drawn::Empty
    }
}

// The first Actual always starts from Fit. The last rendered transform
// still describes Fit at input. Project the centered, pixel-snapped target
// just as Loupe::layer will, without mutating the view or requesting pixels.
fn coverage(
    loupe: &Loupe,
    base: Option<geometry::Base<'_>>,
    photo: bool,
    input_scale: Option<f32>,
) -> Option<(bool, bool)> {
    let unavailable = Some((false, false));
    let Some(size @ (w, h)) = loupe.size else {
        return unavailable;
    };
    if w == 0 || h == 0 || loupe.error.is_some() || (loupe.needs_base() && base.is_none()) {
        return unavailable;
    }
    if loupe.tiles.is_empty() {
        let ready = loupe.paged.is_none() && loupe.done && photo;
        return Some((ready, ready));
    }
    let aligned = geometry::can_present_tiles(base, Some(size));
    if !aligned && loupe.paged.is_none() && !loupe.done {
        // An incompatible crop hides every ordinary tile until Full takes over.
        return unavailable;
    }
    let (focus, viewport) = if let Some(scale) = input_scale {
        let Some(target) = region::CenteredActual::new(loupe.viewport, scale) else {
            // Complete pixels cover any target, even before the first layout.
            return region::Region { x: 0, y: 0, w, h }
                .covered_by(&loupe.tiles)
                .then_some((true, true));
        };
        target.regions(size)
    } else {
        (
            region::Region::visible(loupe, size, 128.),
            region::Region::visible(loupe, size, f32::INFINITY),
        )
    };
    let viewport = viewport.covered_by(&loupe.tiles);
    // A mismatched page can replace its base only across the entire viewport.
    let focus = viewport || ((aligned || loupe.paged.is_none()) && focus.covered_by(&loupe.tiles));
    Some((focus, viewport))
}

// A slow source or a pending page can still produce a frame. Keep the
// ordinary replay deadline while visible work remains outstanding.
fn next_frame_check(quiet: Duration, visible: bool, loupe: &Loupe) -> Option<Duration> {
    if quiet < FRAME_TIMEOUT {
        Some(FRAME_TIMEOUT - quiet)
    } else if visible && (!loupe.done || loupe.paged.is_some()) {
        Some(FRAME_TIMEOUT)
    } else {
        None
    }
}

impl Viewer {
    pub(crate) fn start_zoom_replay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Only a real window can stop receiving display callbacks. Use a
        // single timer for the run without requesting extra frames.
        cx.spawn_in(window, async move |this, cx| {
            let mut delay = FRAME_TIMEOUT;
            loop {
                cx.background_executor().timer(delay).await;
                let Ok(Some(next)) = this.update_in(cx, Self::check_zoom_frames) else {
                    break;
                };
                delay = next;
            }
        })
        .detach();
        self.replay_zoom(window, cx);
    }

    fn check_zoom_frames(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Duration> {
        let probe = self.zoom_probe.as_ref()?;
        let quiet = probe.last_frame.elapsed();
        let visible = window.is_visible();
        if let Some(delay) = next_frame_check(quiet, visible, &self.loupe) {
            return Some(delay);
        }
        println!(
            "zoom_stall={} quiet_ms={} active={} visible={visible} full_done={} tiles={} input_seen={} response_seen={} focus_seen={} viewport_seen={}",
            self.count,
            quiet.as_millis(),
            window.is_window_active(),
            self.loupe.done,
            self.loupe.tiles.len(),
            probe.input.is_some(),
            probe.response,
            probe.focus,
            probe.viewport,
        );
        self.zoom_probe = None;
        self.services.cancel();
        self.close_window(window, cx);
        None
    }

    fn replay_zoom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.step_zoom(window, cx) {
            Ok(false) => {
                if let Some(probe) = &mut self.zoom_probe {
                    probe.last_frame = Instant::now();
                    cx.on_next_frame(window, Self::replay_zoom);
                }
            }
            Ok(true) => self.finish_smoke(Instant::now(), window, cx),
            Err(error) => {
                eprintln!("{error}");
                self.close_window(window, cx);
            }
        }
    }

    // Both real and simulated frames advance the same selection and zoom commands.
    pub(crate) fn step_zoom(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<bool, String> {
        let mut probe = self.zoom_probe.take().ok_or("Missing zoom replay")?;
        let id = self.count;
        let elapsed = probe.selected.elapsed();
        if elapsed > Duration::from_secs(120) || self.error.is_some() || self.loupe.error.is_some()
        {
            return Err(format!("selection={id} failed or timed out"));
        }
        let skipping = probe.rapid && !self.paths.is_empty();
        let delay = if probe.rapid {
            0
        } else {
            [0, 50, 150, 500][(id - 1) % 4]
        };
        let mut advance = skipping && elapsed >= probe.interval;
        if let Some((5, since)) = probe.pan {
            if !self.zoom || self.loupe.factor != 1. {
                return Err(format!("selection={id} did not restore Actual"));
            }
            advance = self.loupe.done && probe.drawn == Drawn::Target;
            if advance {
                LoupeView::Rezoom.covered(id, self.loupe.merged_region_revision());
                println!(
                    "selection={id} rezoom_proxy_ms={:.2}",
                    since.elapsed().as_secs_f64() * 1000.
                );
            }
        } else if let Some((step @ (3 | 4), since)) = probe.pan {
            // Wait for the normal render to withdraw the native page.
            if self.zoom {
                return Err(format!(
                    "selection={id} relative zoom did not return to Fit"
                ));
            }
            let fit = probe.drawn >= Drawn::Base
                && self.loupe.done
                && self.loupe.tiles.is_empty()
                && (self.loupe.ratio * window.scale_factor() - self.loupe.fit).abs() < 0.001;
            if fit && step == 3 {
                println!(
                    "selection={id} fit_proxy_ms={:.2} fit_tiles=0",
                    since.elapsed().as_secs_f64() * 1000.
                );
                probe.pan = Some((4, since));
            }
            // Fit can initially show the thumbnail while the preview is still
            // decoding. Verify the upgrade and a fresh page on the same selection.
            if fit && probe.drawn == Drawn::Target {
                LoupeView::Fit.covered(id, None);
                println!(
                    "selection={id} fit_preview_proxy_ms={:.2}",
                    since.elapsed().as_secs_f64() * 1000.
                );
                probe.pan = Some((5, Instant::now()));
                probe.begin_view(id, LoupeView::Rezoom);
                self.run(&Command::Actual, window, cx);
            }
        } else if let Some(start) = probe.input {
            let ms = start.elapsed().as_secs_f64() * 1000.;
            if !self.zoom || self.loupe.factor != 1. {
                return Err(format!(
                    "selection={id} lost actual zoom enabled={} factor={} fit={} offset={:?} grid={}",
                    self.zoom,
                    self.loupe.factor,
                    self.loupe.fit,
                    self.loupe.offset,
                    self.grid.shown,
                ));
            }
            if self.loupe.ratio > 0.
                && (self.loupe.ratio * window.scale_factor() - 1.).abs() < 0.001
            {
                let viewport = probe.drawn == Drawn::Target;
                if !probe.response && probe.drawn >= Drawn::Base {
                    LoupeStage::ResponseProxy.record(id);
                    let (layer, (width, height)) = probe.response_layer.ok_or_else(|| {
                        format!("selection={id} missing actual zoom layer timestamp")
                    })?;
                    println!(
                        "selection={id} response_proxy_ms={ms:.2} response_layer_ms={:.2} layer_view_pt={width}x{height}",
                        layer.as_secs_f64() * 1000.
                    );
                    probe.response = true;
                }
                if !probe.focus && probe.drawn >= Drawn::Focus {
                    LoupeStage::FocusProxy.record(id);
                    println!("selection={id} focus_proxy_ms={ms:.2}");
                    probe.focus = true;
                }
                if !probe.viewport && viewport {
                    LoupeStage::ViewportProxy.record(id);
                    LoupeView::Actual.covered(id, self.loupe.merged_region_revision());
                    println!("selection={id} viewport_proxy_ms={ms:.2}");
                    probe.viewport = true;
                }
                advance = probe.focus && probe.viewport && self.loupe.done;
                if advance && let Some((step, since)) = &mut probe.pan {
                    advance = false;
                    if viewport {
                        let moves = [LoupeView::Pan, LoupeView::PanBack];
                        if *step > 0 {
                            moves[*step - 1].covered(id, self.loupe.merged_region_revision());
                            println!(
                                "selection={id} pan_step={step} pan_proxy_ms={:.2} offset_px={:.1}",
                                since.elapsed().as_secs_f64() * 1000.,
                                self.loupe.offset.0 / self.loupe.ratio
                            );
                        }
                        let single_step = std::env::var("OXY_GPUI_PAN").as_deref() == Ok("step");
                        if *step == 2 && single_step && self.loupe.paged.is_some() {
                            *step += 1;
                            *since = Instant::now();
                            probe.begin_view(id, LoupeView::Fit);
                            self.run(&Command::Step(-32), window, cx);
                        } else if *step == 2 {
                            advance = true;
                        } else {
                            let l = &mut self.loupe;
                            let (w, h) = l.size.unwrap();
                            let dims = (w as f32 * l.ratio, h as f32 * l.ratio);
                            let (x, y) = if *step != 0 {
                                (-l.offset.0, -l.offset.1)
                            } else if single_step {
                                (region::TILE as f32 * l.ratio, 0.)
                            } else {
                                dims
                            };
                            let view = moves[*step];
                            *step += 1;
                            *since = Instant::now();
                            probe.begin_view(id, view);
                            l.pan(x, y, dims);
                            cx.notify();
                        }
                    }
                }
            }
        } else if !skipping && elapsed >= Duration::from_millis(delay) {
            // A zero-delay input can precede the first layout of this photo.
            // Keep that empty viewport distinct from the first response layer.
            let window_size = window.viewport_size();
            let (width, height) = self.loupe.viewport;
            let scale = window.scale_factor();
            let refresh = window
                .refresh_interval(cx)
                .filter(|interval| !interval.is_zero())
                .map_or_else(
                    || "unknown".to_owned(),
                    |interval| interval.as_nanos().to_string(),
                );
            let base = self.loupe_base();
            let ready = coverage(&self.loupe, base, self.photo.is_some(), Some(scale));
            let flag = |value: bool| if value { "true" } else { "false" };
            let (focus, viewport) =
                ready.map_or(("unknown", "unknown"), |(f, v)| (flag(f), flag(v)));
            println!(
                "selection={id} delay_ms={delay} input_ms={:.2} base={} full_ready={} focus_ready={focus} viewport_ready={viewport} proxy=layer window_pt={}x{} input_view_pt={width}x{height} input_scale={scale} refresh_ns={refresh}",
                elapsed.as_secs_f64() * 1000.,
                base.is_some(),
                self.loupe.done && self.loupe.paged.is_none() && self.loupe.error.is_none(),
                f32::from(window_size.width),
                f32::from(window_size.height),
            );
            probe.input = Some(Instant::now());
            LoupeStage::ZoomInput.record(id);
            probe.begin_view(id, LoupeView::Actual);
            if !self.loupe.done
                && self.loupe.paged.is_none()
                && ready.is_some_and(|(focus, _)| !focus)
            {
                probe.pending_focus_scale = Some(window.scale_factor());
            }
            self.run(&Command::Actual, window, cx);
        }
        if advance {
            // The first viewport is complete. Keep the next selection and its
            // input clock together, after the player returns to this photo.
            #[cfg(feature = "quality-check")]
            if let Some(playback) = &mut probe.playback
                && !playback.step(self, window, cx)?
            {
                self.zoom_probe = Some(probe);
                return Ok(false);
            }
            let ms = elapsed.as_secs_f64() * 1000.;
            let cancelled = !self.loupe.done;
            if !skipping {
                self.run(&Command::Fit, window, cx);
            }
            let Some(next) = self.paths.pop_front() else {
                println!("selection={id} leave_ms={ms:.2} cancelled={cancelled}");
                self.services.cancel();
                return Ok(true);
            };
            let mut next_probe = ZoomProbe::new(probe.rapid);
            self.run(
                &Command::Select(self.session.index(&next).unwrap()),
                window,
                cx,
            );
            if self.count == id {
                // A second click restarts input timing, not the media request.
                println!("reselect={id} after_ms={ms:.2}");
                next_probe.first_layer = probe.first_layer;
            } else {
                println!("selection={id} leave_ms={ms:.2} cancelled={cancelled}");
            }
            probe = next_probe;
        }
        self.zoom_probe = Some(probe);
        if advance {
            // Dispatch zero-delay Actual in the same turn as Select.
            self.step_zoom(window, cx)
        } else {
            Ok(false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{app::preview::drawable, loupe::full::Tile};
    use image::RgbaImage;

    #[test]
    fn missing_callbacks_fail_hidden_or_finished_replays_only_after_a_full_quiet_period() {
        let mut loupe = Loupe::default();
        let tick = Duration::from_millis(16);
        assert_eq!(
            next_frame_check(tick, false, &loupe),
            Some(FRAME_TIMEOUT - tick)
        );
        assert_eq!(next_frame_check(FRAME_TIMEOUT, false, &loupe), None);
        assert_eq!(
            next_frame_check(FRAME_TIMEOUT * 2, true, &loupe),
            Some(FRAME_TIMEOUT)
        );
        loupe.done = true;
        assert_eq!(
            next_frame_check(FRAME_TIMEOUT - tick, true, &loupe),
            Some(tick)
        );
        assert_eq!(next_frame_check(FRAME_TIMEOUT, true, &loupe), None);
    }

    fn tile(x: u32, y: u32, w: u32, h: u32) -> Tile {
        Tile {
            x,
            y,
            w,
            h,
            image: drawable(RgbaImage::new(w, h)),
        }
    }

    #[test]
    fn target_layer_waits_for_draws_after_thumbnail_focus_and_viewport_arrive() {
        let size = (768, 256);
        let viewport = (512., 256.);
        let mut loupe = Loupe {
            size: Some(size),
            factor: 1.,
            ..Default::default()
        };
        let preview = drawable(RgbaImage::new(48, 16));
        let frame = geometry::Frame::resolve(Some((&preview, None)), &loupe, None, None).unwrap();
        let mut probe = ZoomProbe::new(false);
        probe.input = Some(Instant::now());
        probe.begin_view(1, LoupeView::Actual);
        assert_eq!(loupe.viewport, (0., 0.));
        probe.pending_focus_scale = Some(1.);
        let draw = |loupe: &mut Loupe, probe: &mut ZoomProbe, zoom| {
            loupe.layer(frame.image.as_ref(), size, zoom, viewport, 1., 0.5);
            probe.observe_layer(1, loupe, &frame, zoom, false);
        };
        // A fitted thumbnail cannot establish a response at Actual.
        draw(&mut loupe, &mut probe, false);
        assert_eq!(probe.drawn, Drawn::Empty);
        assert!(probe.response_layer.is_none());
        draw(&mut loupe, &mut probe, true);
        assert_eq!(probe.drawn, Drawn::Base);
        let response = probe.response_layer.unwrap();
        assert_eq!(response.1, viewport);

        // Simulate replies between a layout and the next frame callback.
        loupe.tiles.push(tile(256, 0, 128, 256));
        probe.observe_full_tile(1, &loupe);
        assert!(probe.pending_focus_scale.is_some());
        loupe.tiles.push(tile(384, 0, 128, 256));
        probe.observe_full_tile(1, &loupe);
        assert!(probe.pending_focus_scale.is_none());
        assert_eq!(coverage(&loupe, None, false, None), Some((true, false)));
        assert_eq!(probe.drawn, Drawn::Base);
        draw(&mut loupe, &mut probe, true);
        assert_eq!(probe.drawn, Drawn::Focus);
        loupe
            .tiles
            .extend([tile(0, 0, 256, 256), tile(512, 0, 256, 256)]);
        assert_eq!(coverage(&loupe, None, false, None), Some((true, true)));
        assert_eq!(probe.drawn, Drawn::Focus);
        draw(&mut loupe, &mut probe, true);
        assert_eq!(probe.drawn, Drawn::Target);

        probe.begin_view(1, LoupeView::PanBack);
        assert_eq!(probe.drawn, Drawn::Empty);
        draw(&mut loupe, &mut probe, true);
        assert_eq!(probe.drawn, Drawn::Target);
        assert_eq!(probe.response_layer, Some(response));
    }

    #[test]
    fn target_layer_waits_for_each_viewport_after_the_first_visible_tile() {
        let size = (512, 160);
        let viewport = (256., 160.);
        let mut loupe = Loupe {
            size: Some(size),
            factor: 1.,
            tiles: vec![tile(0, 0, 256, 160)],
            ..Default::default()
        };
        let preview = drawable(RgbaImage::new(32, 10));
        let frame = geometry::Frame::resolve(Some((&preview, None)), &loupe, None, None).unwrap();
        let mut probe = ZoomProbe::new(false);
        probe.input = Some(Instant::now());
        probe.begin_view(1, LoupeView::Actual);
        let draw = |loupe: &mut Loupe, probe: &mut ZoomProbe| {
            loupe.layer(frame.image.as_ref(), size, true, viewport, 1., 0.5);
            probe.observe_layer(1, loupe, &frame, true, true);
        };
        draw(&mut loupe, &mut probe);
        assert!(probe.first_layer && probe.first_zoom_tile);
        assert!(matches!(probe.awaiting_layer, Some(LoupeView::Actual)));
        loupe.tiles.push(tile(256, 0, 128, 160));
        draw(&mut loupe, &mut probe);
        assert!(probe.awaiting_layer.is_none());

        // The last page was complete, but a pan exposes another 128 pixels.
        loupe.done = true;
        loupe.pan(-128., 0., (512., 160.));
        probe.begin_view(1, LoupeView::Pan);
        assert_eq!(probe.drawn, Drawn::Empty);
        draw(&mut loupe, &mut probe);
        assert!(matches!(probe.awaiting_layer, Some(LoupeView::Pan)));
        loupe.tiles.push(tile(384, 0, 128, 160));
        draw(&mut loupe, &mut probe);
        assert!(probe.awaiting_layer.is_none());
    }

    #[test]
    fn target_layer_distinguishes_fit_preview_from_thumbnail_and_tile_free_full() {
        let size = (64, 32);
        let mut loupe = Loupe {
            size: Some(size),
            factor: 1.,
            done: true,
            ..Default::default()
        };
        let image = drawable(RgbaImage::new(64, 32));
        let frame = geometry::Frame::resolve(Some((&image, None)), &loupe, None, None).unwrap();
        let draw = |loupe: &mut Loupe, zoom| {
            loupe.layer(frame.image.as_ref(), size, zoom, (32., 16.), 1., 0.5);
        };
        draw(&mut loupe, false);
        let fit = LoupeView::Fit;
        assert_eq!(drawn_layer(fit, &loupe, &frame, false, false), Drawn::Base);
        assert_eq!(drawn_layer(fit, &loupe, &frame, false, true), Drawn::Target);
        let rezoom = LoupeView::Rezoom;
        assert_eq!(
            drawn_layer(rezoom, &loupe, &frame, false, true),
            Drawn::Empty
        );
        draw(&mut loupe, true);
        assert_eq!(drawn_layer(fit, &loupe, &frame, true, true), Drawn::Empty);
        assert_eq!(
            drawn_layer(rezoom, &loupe, &frame, true, false),
            Drawn::Base
        );
        assert_eq!(
            drawn_layer(rezoom, &loupe, &frame, true, true),
            Drawn::Target
        );
        loupe.done = false;
        assert_eq!(drawn_layer(rezoom, &loupe, &frame, true, true), Drawn::Base);
    }

    #[test]
    fn input_coverage_uses_the_centered_actual_transform_before_the_first_zoom_frame() {
        let size = (768, 768);
        let viewport = (200., 128.);
        let mut loupe = Loupe {
            size: Some(size),
            tiles: vec![tile(0, 0, 256, 256)],
            ..Default::default()
        };
        let fit = crate::loupe::fitted_scale(viewport, size, 2.);
        loupe.layer(None, size, false, viewport, 2., fit);
        assert_eq!(
            coverage(&loupe, None, false, Some(2.)),
            Some((false, false))
        );
        loupe.tiles.push(tile(256, 256, 256, 256));
        let at_input = coverage(&loupe, None, false, Some(2.));
        assert_eq!(at_input, Some((true, false)));
        assert_eq!(coverage(&loupe, None, false, Some(1.)), Some((true, true)));
        let padded = drawable(RgbaImage::new(16, 9));
        assert_eq!(
            coverage(&loupe, Some((&padded, None)), false, Some(2.)),
            Some((false, false))
        );
        loupe.set_actual(false);
        loupe.layer(None, size, true, viewport, 2., fit);
        assert_eq!(coverage(&loupe, None, false, None), at_input);

        // With an odd source width the snapped center exposes one more column.
        loupe.size = Some((769, 768));
        assert_eq!(
            coverage(&loupe, None, false, Some(2.)),
            Some((false, false))
        );
    }

    #[test]
    fn input_coverage_distinguishes_missing_geometry_from_missing_or_complete_pixels() {
        let image = drawable(RgbaImage::new(64, 32));
        let base = Some((&image, None));
        let mut loupe = Loupe {
            size: Some((64, 32)),
            done: true,
            ..Default::default()
        };
        assert_eq!(coverage(&loupe, base, true, Some(2.)), Some((true, true)));
        assert_eq!(
            coverage(&loupe, base, false, Some(2.)),
            Some((false, false))
        );
        loupe.done = false;
        loupe.tiles.push(tile(0, 0, 32, 32));
        assert_eq!(coverage(&loupe, base, true, Some(2.)), None);
        loupe.viewport = (480., 320.);
        assert_eq!(coverage(&loupe, base, true, Some(0.)), None);
        loupe.tiles.push(tile(32, 0, 32, 32));
        loupe.original = true;
        assert_eq!(
            coverage(&loupe, None, false, Some(2.)),
            Some((false, false))
        );
        loupe.done = true;
        loupe.viewport = (0., 0.);
        assert_eq!(coverage(&loupe, None, false, Some(2.)), Some((true, true)));
        loupe.size = Some((0, 32));
        assert_eq!(coverage(&loupe, base, true, Some(2.)), Some((false, false)));
    }

    #[test]
    fn input_coverage_requires_a_page_and_hides_unaligned_partial_tiles() {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode_image(&image::RgbImage::new(512, 160))
            .unwrap();
        let mut loupe = Loupe {
            viewport: (180., 100.),
            done: true,
            ..Default::default()
        };
        loupe.set_page(std::sync::Arc::new(
            oxy_media::LargeJpeg::open(bytes, None).unwrap(),
        ));
        let image = drawable(RgbaImage::new(32, 10));
        let base = Some((&image, None));
        let padded = drawable(RgbaImage::new(32, 32));
        let crop = Some((&padded, None));
        assert_eq!(coverage(&loupe, base, true, Some(2.)), Some((false, false)));
        loupe.tiles.push(tile(128, 0, 256, 160));
        assert_eq!(coverage(&loupe, base, true, Some(2.)), Some((true, false)));
        assert_eq!(coverage(&loupe, crop, true, Some(2.)), Some((false, false)));
        loupe.viewport.0 = 128.;
        assert_eq!(coverage(&loupe, crop, true, Some(2.)), Some((true, true)));
        assert_eq!(
            coverage(&loupe, None, false, Some(2.)),
            Some((false, false))
        );
    }
}
