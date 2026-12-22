//! Window probes and optional offscreen GPU verification.
#[cfg(any(debug_assertions, feature = "quality-check"))]
pub(crate) mod dashboard;
pub(crate) mod perf;
#[cfg(feature = "quality-check")]
pub(crate) mod quality;

use crate::{Viewer, shell::actions};
use gpui::{Context, Window, px, size};
use std::time::{Duration, Instant};
impl Viewer {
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
                self.loupe.offset = (30., -30.);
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
                    println!(
                        "full={} pixels={w}x{h} tiles={} bytes={bytes} full_proxy_ms={:.2}",
                        self.count,
                        self.loupe.tiles.len(),
                        self.loupe.started.unwrap().elapsed().as_secs_f64() * 1000.
                    );
                }
                if let Some(opens) = self.services.selected_media_opens() {
                    println!("selection={} media_opens={opens}", self.count);
                }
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
    fn finish_smoke(&mut self, start: Instant, window: &mut Window, cx: &mut Context<Self>) {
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
            return;
        }
        println!("smoke complete: {} previews", self.count);
        self.close_window(window, cx);
    }

    // Native GPUI allows only 200 ms in on_app_quit. Join before requesting
    // teardown so a large folder snapshot can finish outside that deadline.
}
