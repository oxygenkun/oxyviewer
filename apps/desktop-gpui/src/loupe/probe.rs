//! Isolated window replay. The frame callback is an application proxy, not GPU presentation.
use super::{Command, LoupeStage, Viewer, geometry, region};
use gpui::{Context, Window};
use oxy_core::resources::diagnostics::LoupeView;
use std::time::{Duration, Instant};

pub(crate) struct ZoomProbe {
    selected: Instant,
    input: Option<Instant>,
    rapid: bool,
    interval: Duration,
    pan: Option<(usize, Instant)>,
    first_layer: bool,
    response: bool,
    focus: bool,
    viewport: bool,
}

impl ZoomProbe {
    pub fn new(rapid: bool) -> Self {
        Self {
            selected: Instant::now(),
            input: None,
            rapid,
            interval: if std::env::var_os("OXY_GPUI_SLOW_TOUR").is_some() {
                Duration::from_millis(500)
            } else {
                Duration::from_millis(80)
            },
            pan: std::env::var_os("OXY_GPUI_PAN").map(|_| (0, Instant::now())),
            first_layer: false,
            response: false,
            focus: false,
            viewport: false,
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

fn covered(view: &Viewer, extent: f32) -> bool {
    let l = &view.loupe;
    let Some((w, h)) = l.size else { return false };
    if l.tiles.is_empty() {
        return l.paged.is_none() && l.done && l.error.is_none() && view.photo.is_some();
    }
    let base = view.loupe_base();
    if l.needs_base() && base.is_none() {
        return false;
    }
    if let Some((image, _)) = base
        && !geometry::can_present_tiles(base, l.size)
        && l.draws_base(image, (w, h), view.zoom)
    {
        // Even a covered focus tile is hidden behind an incompatible crop.
        return false;
    }
    region::Region::visible(l, (w, h), extent).covered_by(&l.tiles)
}

impl Viewer {
    pub(crate) fn replay_zoom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.step_zoom(window, cx) {
            Ok(false) => cx.on_next_frame(window, Self::replay_zoom),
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
            advance = self.loupe.done && covered(self, f32::INFINITY);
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
            let fit = self.loupe.done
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
            if fit && self.photo.is_some() {
                LoupeView::Fit.covered(id, None);
                println!(
                    "selection={id} fit_preview_proxy_ms={:.2}",
                    since.elapsed().as_secs_f64() * 1000.
                );
                probe.pan = Some((5, Instant::now()));
                LoupeView::Rezoom.input(id);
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
                let focus = covered(self, 128.);
                if !probe.response && (self.loupe_base().is_some() || focus) {
                    LoupeStage::ResponseProxy.record(id);
                    println!("selection={id} response_proxy_ms={ms:.2}");
                    probe.response = true;
                }
                if !probe.focus && focus {
                    LoupeStage::FocusProxy.record(id);
                    println!("selection={id} focus_proxy_ms={ms:.2}");
                    probe.focus = true;
                }
                if !probe.viewport && covered(self, f32::INFINITY) {
                    LoupeStage::ViewportProxy.record(id);
                    LoupeView::Actual.covered(id, self.loupe.merged_region_revision());
                    println!("selection={id} viewport_proxy_ms={ms:.2}");
                    probe.viewport = true;
                }
                advance = probe.focus && probe.viewport && self.loupe.done;
                if advance && let Some((step, since)) = &mut probe.pan {
                    advance = false;
                    if covered(self, f32::INFINITY) {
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
                            LoupeView::Fit.input(id);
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
                            moves[*step].input(id);
                            l.pan(x, y, dims);
                            *step += 1;
                            *since = Instant::now();
                            cx.notify();
                        }
                    }
                }
            }
        } else if !skipping && elapsed >= Duration::from_millis(delay) {
            println!(
                "selection={id} delay_ms={delay} input_ms={:.2} base={} full_ready={}",
                elapsed.as_secs_f64() * 1000.,
                self.loupe_base().is_some(),
                self.loupe.done && self.loupe.paged.is_none() && self.loupe.error.is_none()
            );
            probe.input = Some(Instant::now());
            LoupeStage::ZoomInput.record(id);
            LoupeView::Actual.input(id);
            self.run(&Command::Actual, window, cx);
        }
        if advance {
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
