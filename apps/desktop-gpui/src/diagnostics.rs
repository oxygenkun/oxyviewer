//! Window probes and optional offscreen GPU verification.
#[cfg(any(debug_assertions, feature = "quality-check"))]
pub(crate) mod dashboard;
#[cfg(feature = "quality-check")]
pub(crate) mod offscreen;
pub(crate) mod perf;
#[cfg(feature = "quality-check")]
pub(crate) mod quality;

use crate::{Viewer, shell::actions};
use gpui::{Context, Window, px, size};
use std::time::{Duration, Instant};
impl Viewer {
    /// Drive the deadline independently of the next-frame callbacks being
    /// measured. A hidden window may stop getting frame signals altogether.
    pub(crate) fn watch_sample(&mut self, cx: &mut Context<Self>) {
        let id = self.count;
        self.smoke_watch = Some(cx.spawn(async move |this, cx| {
            let start = Instant::now();
            for delay in [5, 145] {
                cx.background_executor().timer(Duration::from_secs(delay)).await;
                let live = this.update(cx, |view, cx| {
                    if view.count != id || view.closing.is_some() {
                        return false;
                    }
                    let state = cx.debug_state();
                    let window = &state["windows"][0];
                    eprintln!(
                        "selection={id} elapsed_s={} metadata={} preview={} awaiting_render={} full_started={} full_done={} tiles={} visibility={} frame={}",
                        start.elapsed().as_secs(),
                        view.details.is_some(), view.photo.is_some(), view.measure.is_some(),
                        view.loupe.started.is_some(), view.loupe.done, view.loupe.tiles.len(),
                        window["visibility"], window["frame"]
                    );
                    true
                });
                if !matches!(live, Ok(true)) {
                    return;
                }
            }
            let _ = this.update(cx, |view, cx| {
                if view.count == id && view.closing.is_none() {
                    view.failed(format!("Selection {id} timed out after 150 seconds"), cx);
                }
            });
        }));
    }

    pub(crate) fn frame(&mut self, started: Instant, window: &mut Window, cx: &mut Context<Self>) {
        let Some(photo) = &self.photo else { return };
        let (w, h) = photo.size;
        println!(
            "sample={} pixels={w}x{h} scale={} core_ms={:.2} frame_proxy_ms={:.2} pixels_ms={:.2} preview_reused={}",
            self.count,
            window.scale_factor(),
            photo.ready.as_secs_f64() * 1000.,
            started.elapsed().as_secs_f64() * 1000.,
            photo.pixels.as_secs_f64() * 1000.,
            photo.reused
        );
        if self.smoke {
            if self.previous.upgrade().is_some() {
                self.failed("Previous drawable is still retained".into(), cx);
                return;
            }
            window.dispatch_action(Box::new(actions::Command::Actual), cx);
            let wide = self.count.is_multiple_of(2);
            let width = if wide { 1040. } else { 680. };
            window.resize(size(px(width), px(640.)));
            cx.notify();
            cx.on_next_frame(window, move |_, window, cx| {
                cx.on_next_frame(window, move |view, window, cx| {
                    if !view.zoom {
                        view.failed("Actual pixels command was not handled".into(), cx);
                        return;
                    }
                    window.focus_next(cx);
                    if view.focus.is_focused(window) || !view.focus.contains_focused(window, cx) {
                        view.failed("Tab did not focus a workspace control".into(), cx);
                        return;
                    }
                    window.focus(&view.focus, cx);
                    let viewport = f32::from(window.viewport_size().width);
                    let columns = view.layout.columns(viewport);
                    if (columns.right > 0.) != wide
                        || columns.center < 360.
                        || (!wide && columns.left > viewport * 0.35)
                    {
                        view.failed(
                            format!("Unexpected columns at {viewport}px: {columns:?}"),
                            cx,
                        );
                        return;
                    }
                    view.finish_sample(window, cx);
                });
            });
        }
    }
    fn finish_sample(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.full_smoke {
            if !self.loupe.done {
                cx.on_next_frame(window, Self::finish_sample);
                return;
            }
            if !self.loupe.presented {
                self.loupe.presented = true;
                self.loupe.offset = if self.loupe.paged.is_some() {
                    let (w, h) = self.loupe.size.unwrap();
                    if !self.loupe.tiles.iter().any(|tile| {
                        (tile.x..tile.x + tile.w).contains(&(w / 2))
                            && (tile.y..tile.y + tile.h).contains(&(h / 2))
                    }) {
                        self.failed("Missing centre tile before pan".into(), cx);
                        return;
                    }
                    // Force a different native page. Normal pan clamps to the top left.
                    (w as f32, h as f32)
                } else {
                    (30., -30.)
                };
                cx.notify();
                cx.on_next_frame(window, |_, window, cx| {
                    cx.on_next_frame(window, Self::finish_sample);
                });
                return;
            }
            if let Some(e) = &self.loupe.error {
                self.failed(format!("Full failed: {e}"), cx);
                return;
            }
        }
        match &self.details {
            None => cx.on_next_frame(window, Self::finish_sample),
            Some(Err(e)) => self.failed(format!("Metadata failed: {e}"), cx),
            Some(Ok(details)) => {
                if Some(details.asset.path.as_path()) != self.session.current()
                    || self.metadata.is_none()
                {
                    self.failed("Metadata does not match the selected photo".into(), cx);
                    return;
                }
                if self.full_smoke {
                    let (w, h) = self.loupe.size.unwrap();
                    let bytes = self
                        .loupe
                        .tiles
                        .iter()
                        .map(|t| u64::from(t.w) * u64::from(t.h) * 4)
                        .sum::<u64>();
                    let region = if self.loupe.paged.is_some() {
                        let tiles = &self.loupe.tiles;
                        if !tiles.iter().any(|t| t.x == 0 && t.y == 0) {
                            self.failed("Missing top-left tile after pan".into(), cx);
                            return;
                        }
                        let width = tiles.iter().map(|t| t.x + t.w).max().unwrap();
                        let height = tiles.iter().map(|t| t.y + t.h).max().unwrap();
                        format!(" paged=true region={width}x{height}")
                    } else {
                        String::new()
                    };
                    println!(
                        "full={} pixels={w}x{h} tiles={} bytes={bytes} full_proxy_ms={:.2}{region}",
                        self.count,
                        self.loupe.tiles.len(),
                        self.loupe.started.unwrap().elapsed().as_secs_f64() * 1000.
                    );
                }
                if let Some(opens) = self.services.selected_media_opens() {
                    println!("selection={} media_opens={opens}", self.count);
                }
                self.smoke_watch = None;
                println!("metadata={} ready", self.count);
                if let Some(next) = self.paths.pop_front() {
                    // Allow a cache write between measured selections in the
                    // HEIF performance probe. Never delay interactive browsing.
                    if let Some(ms) = std::env::var("OXY_GPUI_SMOKE_DWELL_MS")
                        .ok()
                        .and_then(|s| s.parse::<u64>().ok())
                        .filter(|ms| *ms > 0)
                    {
                        cx.spawn(async move |this, cx| {
                            cx.background_executor()
                                .timer(Duration::from_millis(ms))
                                .await;
                            let _ = this.update(cx, |view, cx| view.add(vec![next], cx));
                        })
                        .detach();
                    } else {
                        self.add(vec![next], cx);
                    }
                } else {
                    self.finish_smoke(Instant::now(), window, cx);
                }
            }
        }
    }
    // Core can republish a descriptor during persistence or cache lookup. Report
    // both observations and allow only the registry's publication grace, never
    // renew or release somebody else's lease to make a probe pass.
    pub(crate) fn finish_smoke(
        &mut self,
        start: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let registry = &self.services.core.media_resources;
        let stats = registry.stats();
        if stats.ui_leased != 0 || stats.read_leased != 0 {
            println!(
                "pending_leases={} pending_reads={}",
                stats.ui_leased, stats.read_leased
            );
            let timeout = registry.limits().publish_grace + Duration::from_millis(250);
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(timeout).await;
                let _ =
                    this.update_in(cx, |view, window, cx| view.report_leases(start, window, cx));
            })
            .detach();
        } else {
            self.report_leases(start, window, cx);
        }
    }
    fn report_leases(&mut self, start: Instant, window: &mut Window, cx: &mut Context<Self>) {
        let stats = self.services.core.media_resources.stats();
        println!(
            "leases={} reads={} peak_encoded={} drain_ms={:.2}",
            stats.ui_leased,
            stats.read_leased,
            stats.peak_encoded_bytes,
            start.elapsed().as_secs_f64() * 1000.
        );
        if stats.ui_leased != 0 || stats.read_leased != 0 {
            self.failed("Media leases did not drain".into(), cx);
            // Scroll and zoom replays are not in smoke mode. Their last
            // frame callback has already run and cannot schedule a close.
            if !self.smoke {
                self.close_window(window, cx);
            }
            return;
        }
        if self.probe.is_none() {
            println!("smoke complete: {} previews", self.count);
        }
        self.close_window(window, cx);
    }

    // Native GPUI allows only 200 ms in on_app_quit. Join before requesting
    // teardown so a large folder snapshot can finish outside that deadline.
}
