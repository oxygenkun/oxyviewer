//! In-window timing proxies. No assumptions about GPU completion.
use crate::Viewer;
use gpui::{Context, ScrollStrategy, UniformListScrollHandle, Window};
use std::time::{Duration, Instant};

/// Retain the core counters, without the directory path or session ID.
#[derive(Clone, Copy)]
pub(crate) struct ListingTiming {
    core: u64,
    resolve: u64,
    enumeration: u64,
    attributes: u64,
    sort: u64,
}

impl From<&oxy_core::contracts::DirectoryBrowseProgress> for ListingTiming {
    fn from(p: &oxy_core::contracts::DirectoryBrowseProgress) -> Self {
        Self {
            core: p.elapsed_ms,
            resolve: p.resolve_ms,
            enumeration: p.enumeration_ms,
            attributes: p.attributes_ms,
            sort: p.sort_ms,
        }
    }
}

pub struct GridProbe {
    pub scroll: bool,
    pub(crate) early_exit: bool,
    start: Instant,
    page: Option<(Duration, ListingTiming)>,
    armed: bool,
    last: Option<Instant>,
    samples: Vec<f64>,
    requests: usize,
    jump: Option<(usize, Instant)>,
    first: Option<Duration>,
    trace: Option<Box<ScrollTrace>>,
}

#[derive(Default)]
struct ScrollTrace {
    phases: Vec<Vec<ScrollSample>>,
    loading: Vec<(Duration, Replies)>,
    dropped: usize,
    pending: Replies,
}

#[derive(Default)]
struct Replies {
    count: usize,
    total: Duration,
    longest: Duration,
}

impl ScrollTrace {
    fn checkpoint(&mut self, elapsed: Duration) {
        // A blocked source can outlast the replay. Bound diagnostics even
        // then and make incomplete coverage explicit to the offline reader.
        let replies = std::mem::take(&mut self.pending);
        if self.loading.len() < 16_384 {
            self.loading.push((elapsed, replies));
        } else {
            self.dropped += 1;
        }
    }
}

struct ScrollSample {
    t: Duration,
    offset: f32,
    height: f32,
}

impl GridProbe {
    // A Windows timer may wake just before the requested instant. Check the
    // same monotonic deadline after each wake, without polling the UI thread.
    fn exit_delay(deadline: Instant, now: Instant) -> Option<Duration> {
        (now < deadline).then(|| (deadline - now).max(Duration::from_millis(1)))
    }

    #[cfg(feature = "quality-check")]
    pub(super) fn offscreen() -> Self {
        // Driven by the headless frame loop instead of on_next_frame.
        Self {
            armed: true,
            ..Self::new(true)
        }
    }

    pub fn new(scroll: bool) -> Self {
        Self {
            scroll,
            early_exit: false,
            start: Instant::now(),
            page: None,
            armed: false,
            last: None,
            samples: Vec::new(),
            requests: 0,
            first: None,
            trace: std::env::var_os("OXY_GPUI_SCROLL_TRACE").map(|_| Box::default()),
            jump: std::env::var_os("OXY_GPUI_JUMP").map(|_| (0, Instant::now())),
        }
    }

    pub(crate) fn accept_page(&mut self, timing: ListingTiming) {
        if self.page.is_none() && !self.armed {
            self.page = Some((self.start.elapsed(), timing));
        }
    }

    pub(crate) fn start_reply(&self) -> Option<Instant> {
        (self.trace.is_some() && self.last.is_none()).then(Instant::now)
    }

    pub(crate) fn finish_reply(&mut self, start: Instant) {
        if let Some(trace) = &mut self.trace {
            let elapsed = start.elapsed();
            trace.pending.count += 1;
            trace.pending.total += elapsed;
            trace.pending.longest = trace.pending.longest.max(elapsed);
        }
    }

    fn sample(&mut self, scroll: &UniformListScrollHandle, step: usize) {
        let Some(trace) = &mut self.trace else { return };
        if step == 0 {
            trace.phases.push(Vec::new());
        }
        // A jump can wait many callbacks for pixels. Only record the first
        // observation at its destination, separately from that readiness wait.
        if let Some(phase) = trace.phases.last_mut()
            && phase.len() == step
        {
            let state = scroll.0.borrow();
            phase.push(ScrollSample {
                t: self.start.elapsed(),
                offset: -f32::from(state.base_handle.offset().y),
                height: state.base_handle.bounds().size.height.into(),
            });
        }
    }

    fn report_trace(&self) {
        let Some(trace) = &self.trace else { return };
        let mut marks = Vec::new();
        for (phase, samples) in trace.phases.iter().enumerate() {
            for (step, sample) in samples.iter().enumerate() {
                marks.push(serde_json::json!({
                    "name": if step == 0 { "grid-scroll:start" } else { "grid-scroll:step" },
                    "t": sample.t.as_secs_f64() * 1000.,
                    "detail": {
                        "phase": phase, "step": step, "scrollOffset": sample.offset,
                        "viewportSize": sample.height
                    }
                }));
            }
        }
        let loading: Vec<_> = trace
            .loading
            .iter()
            .map(|(t, replies)| {
                serde_json::json!({
                    "tUs": t.as_micros(),
                    "replies": replies.count,
                    "workUs": replies.total.as_micros(),
                    "longestUs": replies.longest.as_micros(),
                })
            })
            .collect();
        println!(
            "scroll_trace={}",
            serde_json::json!({
                "marks": marks, "loading": loading, "loadingDropped": trace.dropped
            })
        );
    }
}

impl Viewer {
    // Start at folder open, even if discovery or the first frame is slow.
    // Leave ordinary paging active and close without waiting for warmup.
    pub(crate) fn start_grid_exit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let probe = self.probe.as_mut().unwrap();
        probe.early_exit = true;
        let deadline = probe.start + Duration::from_secs(3);
        cx.spawn_in(window, async move |this, cx| {
            while let Some(delay) = GridProbe::exit_delay(deadline, Instant::now()) {
                cx.background_executor().timer(delay).await;
            }
            let _ = this.update_in(cx, |view, window, cx| {
                let probe = view.probe.as_ref().unwrap();
                let elapsed = probe.start.elapsed();
                println!(
                    "grid_exit_ms={:.2} assets={} prefix={} thumbnails={} requests={} pending={} errors={} summaries={} reading={} paging={}",
                    elapsed.as_secs_f64() * 1000.,
                    view.session.len(),
                    view.session.prefix(),
                    view.grid.images.len(),
                    view.grid.requests,
                    view.grid.thumbnail_replies.len(),
                    view.grid.images.values().filter(|img| img.is_none()).count(),
                    view.management.cursor,
                    view.management.reading,
                    view.library.busy || view.library.next.is_some(),
                );
                view.close_window(window, cx);
            });
        })
        .detach();
    }

    pub fn probe_grid(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(probe) = &mut self.probe else {
            return;
        };
        if probe.armed || !self.grid.shown {
            return;
        }
        probe.armed = true;
        if probe.scroll && !probe.early_exit {
            // Sample independently of display callbacks. An obscured window
            // can otherwise hide whether the actual work has drained.
            cx.spawn_in(window, async move |this, cx| {
                for delay in [3, 12] {
                    cx.background_executor().timer(Duration::from_secs(delay)).await;
                    if this.update_in(cx, |view, window, _| {
                        if let Some(probe) = &view.probe {
                            println!(
                                "progress_ms={:.2} active={} assets={} prefix={} thumbnails={} requests={} summaries={} reading={} paging={} intervals={}",
                                probe.start.elapsed().as_secs_f64() * 1000.,
                                window.is_window_active(),
                                view.session.len(),
                                view.session.prefix(),
                                view.grid.images.len(),
                                view.grid.requests,
                                view.management.cursor,
                                view.management.reading,
                                view.library.busy || view.library.next.is_some(),
                                probe.samples.len(),
                            );
                        }
                    }).is_err() {
                        break;
                    }
                }
            }).detach();
        }
        let start = probe.start;
        let render = start.elapsed();
        cx.on_next_frame(window, move |_, window, cx| {
            let frame = start.elapsed();
            cx.on_next_frame(window, move |view, window, cx| {
                let probe = view.probe.as_ref().unwrap();
                let first = start.elapsed();
                println!(
                    "grid_first_ms={:.2} items={} rows={} columns={} grid_render_ms={:.2} grid_frame1_ms={:.2}",
                    first.as_secs_f64() * 1000.,
                    view.session.len(),
                    view.grid.max_rows,
                    view.grid.columns,
                    render.as_secs_f64() * 1000.,
                    frame.as_secs_f64() * 1000.,
                );
                if let Some((arrival, timing)) = probe.page {
                    println!(
                        "grid_page_ms={:.2} grid_core_ms={} grid_resolve_ms={} grid_enum_ms={} grid_attributes_ms={} grid_sort_ms={}",
                        arrival.as_secs_f64() * 1000.,
                        timing.core, timing.resolve, timing.enumeration, timing.attributes, timing.sort
                    );
                }
                if probe.early_exit {
                    return;
                }
                if !probe.scroll {
                    view.close_window(window, cx);
                    return;
                }
                view.scroll_probe(window, cx);
            });
        });
    }

    fn scroll_probe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.step_scroll(window, cx) {
            self.finish_smoke(Instant::now(), window, cx);
        } else {
            cx.on_next_frame(window, Self::scroll_probe);
        }
    }

    pub(super) fn grid_warmed(&self) -> bool {
        !self.library.busy
            && self.library.next.is_none()
            && self.session.len() > 0
            && self.grid.thumbnails_complete(&self.session)
            && !self.management.reading
            && self.management.cursor == self.session.len()
    }

    pub(super) fn step_scroll(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let fully_warmed = self.grid_warmed();
        let total = if self.snapshot_grid() {
            self.library.total
        } else {
            self.session.tiles().len()
        };
        let probe = self.probe.as_mut().unwrap();
        // Include the callback where warming completes. Do not charge the
        // first callback's startup time to a frame or a hot scroll interval.
        if probe.last.is_none()
            && let Some(trace) = &mut probe.trace
        {
            trace.checkpoint(probe.start.elapsed());
        }
        if let Some((phase, start)) = probe.jump {
            let cols = self.grid.columns.max(1);
            let rows = total.div_ceil(cols);
            let phases = [45, 100, 20];
            let row = |step: usize| rows.saturating_sub(1) * phases[step] / 100;
            // The viewport excludes folder cards. The initial screen may
            // contain only folders even with plenty of photos to jump to.
            if total == 0 || (self.grid.viewport.is_empty() && self.grid.folders.is_empty()) {
                return false;
            }
            if phase > 0 {
                if !self.grid.viewport.contains(&(row(phase - 1) * cols)) {
                    return false;
                }
                probe.sample(&self.grid.scroll, 1);
                let ready = self
                    .grid
                    .viewport
                    .clone()
                    .filter(|&i| {
                        self.grid_photo(i).is_some_and(|index| {
                            self.grid.images.get(&index).is_some_and(Option::is_some)
                        })
                    })
                    .count();
                if ready == 0 {
                    return false;
                }
                let probe = self.probe.as_mut().unwrap();
                let first = *probe.first.get_or_insert_with(|| start.elapsed());
                if ready != self.grid.viewport.len() {
                    return false;
                }
                println!(
                    "jump={phase} ready_proxy_ms={:.2} requests={} first_proxy_ms={:.2} visible={ready} loaded={}",
                    start.elapsed().as_secs_f64() * 1000.,
                    self.grid.requests,
                    first.as_secs_f64() * 1000.,
                    self.session.len()
                );
            }
            let probe = self.probe.as_mut().unwrap();
            probe.first = None;
            if phase == phases.len() {
                probe.jump = None;
            } else {
                probe.sample(&self.grid.scroll, 0);
                // Use the same photo index for navigation and the readiness check.
                self.grid.reveal(row(phase) * cols);
                probe.jump = Some((phase + 1, Instant::now()));
                cx.notify();
            }
            return false;
        }
        if fully_warmed {
            let now = Instant::now();
            if let Some(last) = probe.last {
                probe.samples.push((now - last).as_secs_f64() * 1000.);
            } else {
                probe.requests = self.grid.requests;
                println!(
                    "warm_proxy_ms={:.2} active={} power={:?} thermal={:?}",
                    probe.start.elapsed().as_secs_f64() * 1000.,
                    window.is_window_active(),
                    cx.power_mode(),
                    cx.thermal_state()
                );
            }
            probe.last = Some(now);
            let i = probe.samples.len();
            probe.sample(&self.grid.scroll, i);
            if i >= 100 {
                probe.samples.sort_by(f64::total_cmp);
                println!(
                    "over_two_frames_60hz={} over_50_ms={}",
                    probe.samples.iter().filter(|&&ms| ms > 1000. / 30.).count(),
                    probe.samples.iter().filter(|&&ms| ms > 50.).count()
                );
                let errors = self
                    .grid
                    .images
                    .values()
                    .filter(|img| img.is_none())
                    .count();
                println!(
                    "scroll_p50_ms={:.2} scroll_p95_ms={:.2} scroll_max_ms={:.2} repeat_requests={} errors={} retained={} rows={}",
                    probe.samples[49],
                    probe.samples[94],
                    probe.samples[99],
                    self.grid.requests - probe.requests,
                    errors,
                    self.grid.images.len(),
                    self.grid.max_rows
                );
                // Measure only the loaded-page predicate. Painting and any
                // pending sidecar I/O have independent clocks.
                let mut samples = Vec::new();
                for n in 0..100 {
                    let needle = format!("{n:02}");
                    let start = Instant::now();
                    self.session.filter(needle);
                    std::hint::black_box(&self.session.visible);
                    samples.push(start.elapsed().as_secs_f64() * 1e6);
                }
                samples.sort_by(f64::total_cmp);
                println!(
                    "filter_p50_us={:.2} filter_p95_us={:.2} filter_max_us={:.2}",
                    samples[49], samples[94], samples[99]
                );
                probe.report_trace();
                return true;
            }
            let rows = (self.grid.folders.len() + total).div_ceil(self.grid.columns.max(1));
            let step = i.min(100 - i) * rows.saturating_sub(1) / 50;
            self.grid
                .scroll
                .scroll_to_item(step, ScrollStrategy::Center);
            cx.notify();
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_timing_keeps_the_first_accepted_page_before_render() {
        let mut probe = GridProbe::new(false);
        let progress = oxy_core::contracts::DirectoryBrowseProgress {
            elapsed_ms: 123,
            enumeration_ms: 80,
            attributes_ms: 32,
            ..Default::default()
        };
        probe.accept_page((&progress).into());
        let empty = oxy_core::contracts::DirectoryBrowseProgress::default();
        probe.accept_page((&empty).into());
        let (_, first) = probe.page.unwrap();
        assert_eq!(
            (first.core, first.enumeration, first.attributes),
            (123, 80, 32)
        );

        let mut late = GridProbe::new(true);
        late.armed = true;
        late.accept_page((&progress).into());
        assert!(late.page.is_none());
    }

    #[test]
    fn grid_exit_rechecks_an_early_wakeup_against_the_original_deadline() {
        let start = Instant::now();
        let deadline = start + Duration::from_secs(3);
        let delay = |us| GridProbe::exit_delay(deadline, start + Duration::from_micros(us));
        assert_eq!(delay(0), Some(Duration::from_secs(3)));
        assert_eq!(delay(2_999_940), Some(Duration::from_millis(1)));
        assert_eq!(delay(3_000_000), None);
        assert_eq!(delay(3_001_000), None);
    }
}
