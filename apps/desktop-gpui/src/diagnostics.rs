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

// Keep backend names stable and never print free-form diagnostic strings.
#[cfg(feature = "quality-check")]
fn hdr_sample(diag: Option<&oxy_media::types::PreviewDiagnostics>) -> Option<String> {
    let diag = diag?;
    let backend = match diag.backend.as_deref()? {
        "libheif / Canon PQ" => "libheif-pq",
        "FFmpeg / Canon PQ" => "ffmpeg-pq",
        "libheif / Nikon HLG" => "libheif-hlg",
        "FFmpeg / Nikon HLG" => "ffmpeg-hlg",
        "ImageIO / HEVC" => "imageio",
        _ => return None,
    };
    Some(format!(
        " hdr_backend={backend} hdr_source_wait_ms={} hdr_probe_ms={} hdr_queue_ms={} hdr_decode_ms={} hdr_encode_ms={} hdr_total_ms={}",
        diag.source_wait_ms?,
        diag.probe_ms?,
        diag.queue_wait_ms?,
        diag.decode_ms?,
        diag.encode_ms?,
        diag.total_ms?
    ))
}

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

    // Navigation may replace the selection between either pair of frames.
    // A larger preview of the same selection still owns its first timer.
    pub(crate) fn after_preview_frames(
        &self,
        window: &mut Window,
        cx: &Context<Self>,
        report: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let id = self.count;
        cx.on_next_frame(window, move |view, window, cx| {
            if view.count == id {
                cx.on_next_frame(window, move |view, window, cx| {
                    if view.count == id {
                        report(view, window, cx);
                    }
                });
            }
        });
    }

    pub(crate) fn frame(&mut self, started: Instant, window: &mut Window, cx: &mut Context<Self>) {
        let Some(photo) = &self.photo else { return };
        let (w, h) = photo.size;
        let elapsed = started.elapsed();
        #[cfg(feature = "quality-check")]
        let hdr = hdr_sample(photo.diagnostics.as_ref()).unwrap_or_default();
        #[cfg(not(feature = "quality-check"))]
        let hdr = "";
        println!(
            "sample={} pixels={w}x{h} scale={} core_ms={:.2} frame_proxy_ms={:.2} pixels_ms={:.2} preview_reused={}{hdr}",
            self.count,
            window.scale_factor(),
            photo.ready.as_secs_f64() * 1000.,
            elapsed.as_secs_f64() * 1000.,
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
            self.after_preview_frames(window, cx, move |view, window, cx| {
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
                self.after_preview_frames(window, cx, Self::finish_sample);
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
        self.check_leases(LeaseCheck::Initial, start, window, cx);
    }

    fn check_leases(
        &mut self,
        check: LeaseCheck,
        start: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let registry = &self.services.core.media_resources;
        let stats = registry.stats();
        let timeout = registry.limits().publish_grace + Duration::from_millis(250);
        let left = timeout.saturating_sub(start.elapsed());
        if let Some((next, delay)) = check.retry(stats.ui_leased, stats.read_leased, left) {
            if matches!(check, LeaseCheck::Initial) {
                println!(
                    "pending_leases={} pending_reads={}",
                    stats.ui_leased, stats.read_leased
                );
            }
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(delay).await;
                let _ = this.update_in(cx, |view, window, cx| {
                    view.check_leases(next, start, window, cx);
                });
            })
            .detach();
            return;
        }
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

// A publication in flight at the final frame can drain in milliseconds.
// Take one early snapshot, then keep the original deadline for any owner
// still holding a UI or read lease. Never poll during the replay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeaseCheck {
    Initial,
    Early,
    Deadline,
}

impl LeaseCheck {
    fn retry(self, ui: usize, reads: usize, left: Duration) -> Option<(Self, Duration)> {
        if (ui == 0 && reads == 0) || left.is_zero() {
            return None;
        }
        let early = Duration::from_millis(50);
        match self {
            Self::Initial if left > early => Some((Self::Early, early)),
            Self::Initial | Self::Early => Some((Self::Deadline, left)),
            Self::Deadline => None,
        }
    }
}

#[test]
fn lease_check_keeps_the_original_deadline_for_either_owner() {
    use LeaseCheck::{Deadline, Early, Initial};

    let timeout = Duration::from_millis(5250);
    let short = Duration::from_millis(50);
    let left = timeout - Duration::from_millis(85);
    assert_eq!(Initial.retry(0, 0, timeout), None);
    assert_eq!(Initial.retry(1, 0, timeout), Some((Early, short)));
    assert_eq!(Initial.retry(0, 1, short), Some((Deadline, short)));
    assert_eq!(Early.retry(0, 0, left), None);
    for (ui, reads) in [(1, 0), (0, 1), (1, 1)] {
        assert_eq!(Early.retry(ui, reads, left), Some((Deadline, left)));
        assert_eq!(Early.retry(ui, reads, Duration::ZERO), None);
        assert_eq!(Deadline.retry(ui, reads, short), None);
    }
}

#[cfg(all(test, feature = "quality-check"))]
#[test]
fn preview_frames_reject_both_stale_callbacks_but_keep_the_current_upgrade() {
    use crate::app::{
        preview::{Photo, drawable},
        profile::Profile,
        services::Services,
    };
    use gpui::AppContext;
    use std::{cell::Cell, rc::Rc, sync::Arc};

    let profile = Profile::new(true).unwrap();
    let (app, events) = oxy_core::OxyApp::open(profile.paths()).unwrap();
    let app = Arc::new(app);
    let services = Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
    let mut cx = gpui::TestAppContext::single();
    let window = cx.add_window(|_, _| gpui::Empty);
    let model = cx
        .update(|cx| cx.new(|cx| Viewer::new(services, Default::default(), cx.focus_handle(), cx)));
    let photo = |edge| Photo {
        image: drawable(image::RgbaImage::new(edge, edge)),
        size: (edge, edge),
        display_size: None,
        bytes: 0,
        ready: Duration::ZERO,
        pixels: Duration::ZERO,
        reused: false,
        diagnostics: None,
    };
    cx.update_window(window.into(), |_, window, cx| {
        model.update(cx, |view, cx| {
            for id in [1, 2] {
                view.count = id;
                view.photo = Some(photo(id as u32));
                view.after_preview_frames(window, cx, move |_, _, _| panic!("stale sample {id}"));
            }
        });
        // Only selection 2 can schedule a second callback.
        assert_eq!(window.simulate_next_frame(cx), 2);
        let observed = Rc::new(Cell::new(None));
        let result = Rc::clone(&observed);
        model.update(cx, |view, cx| {
            view.count = 3;
            view.photo = Some(photo(3));
            view.after_preview_frames(window, cx, move |view, _, _| {
                result.set(Some((view.count, view.photo.as_ref().unwrap().size)));
            });
        });
        assert_eq!(window.simulate_next_frame(cx), 2);
        assert!(observed.get().is_none());
        model.update(cx, |view, _| view.photo = Some(photo(4)));
        assert_eq!(window.simulate_next_frame(cx), 1);
        assert_eq!(observed.get(), Some((3, (4, 4))));
    })
    .unwrap();
    cx.quit();
    assert!(app.shutdown(Duration::from_secs(3)));
}

#[cfg(all(test, feature = "quality-check"))]
#[test]
fn hdr_sample_reports_the_producer_only() {
    let mut diag = oxy_media::types::PreviewDiagnostics {
        backend: Some("libheif / Canon PQ".into()),
        source_wait_ms: Some(0),
        probe_ms: Some(15),
        queue_wait_ms: Some(1),
        decode_ms: Some(180),
        encode_ms: Some(20),
        total_ms: Some(225),
        ..Default::default()
    };
    assert_eq!(
        hdr_sample(Some(&diag)).unwrap(),
        " hdr_backend=libheif-pq hdr_source_wait_ms=0 hdr_probe_ms=15 hdr_queue_ms=1 hdr_decode_ms=180 hdr_encode_ms=20 hdr_total_ms=225"
    );
    assert!(hdr_sample(None).is_none());
    diag.backend = Some("unrecognized backend".into());
    assert!(hdr_sample(Some(&diag)).is_none());
    diag.backend = Some("FFmpeg / Canon PQ".into());
    diag.decode_ms = None;
    assert!(hdr_sample(Some(&diag)).is_none());
}
