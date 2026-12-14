//! In-window timing proxies. No assumptions about GPU completion.
use crate::Viewer;
use gpui::{Context, ScrollStrategy, Window};
use std::time::Instant;

pub struct GridProbe {
    pub scroll: bool,
    start: Instant,
    armed: bool,
    last: Option<Instant>,
    samples: Vec<f64>,
    requests: usize,
}

impl GridProbe {
    pub fn new(scroll: bool) -> Self {
        Self {
            scroll,
            start: Instant::now(),
            armed: false,
            last: None,
            samples: Vec::new(),
            requests: 0,
        }
    }
}

impl Viewer {
    pub fn probe_grid(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(probe) = &mut self.probe else {
            return;
        };
        if probe.armed || !self.grid.shown {
            return;
        }
        probe.armed = true;
        cx.on_next_frame(window, |_, window, cx| {
            cx.on_next_frame(window, |view, window, cx| {
                let probe = view.probe.as_ref().unwrap();
                println!(
                    "grid_first_ms={:.2} items={} rows={} columns={}",
                    probe.start.elapsed().as_secs_f64() * 1000.,
                    view.session.len(),
                    view.grid.max_rows,
                    view.grid.columns
                );
                if !probe.scroll {
                    view.close_window(window, cx);
                    return;
                }
                view.scroll_probe(window, cx);
            });
        });
    }

    fn scroll_probe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let probe = self.probe.as_mut().unwrap();
        if !self.library.busy
            && self.library.next.is_none()
            && self.session.len() > 0
            && self.grid.images.len() == self.session.len()
            && !self.management.reading
            && self.management.cursor == self.session.len()
        {
            let now = Instant::now();
            if let Some(last) = probe.last {
                probe.samples.push((now - last).as_secs_f64() * 1000.);
            } else {
                probe.requests = self.grid.requests;
                println!(
                    "active={} power={:?} thermal={:?}",
                    window.is_window_active(),
                    cx.power_mode(),
                    cx.thermal_state()
                );
            }
            probe.last = Some(now);
            let i = probe.samples.len();
            if i >= 100 {
                probe.samples.sort_by(f64::total_cmp);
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
                self.close_window(window, cx);
                return;
            }
            let rows = self.session.len().div_ceil(self.grid.columns.max(1));
            let step = i.min(100 - i) * rows.saturating_sub(1) / 50;
            self.grid
                .scroll
                .scroll_to_item(step, ScrollStrategy::Center);
            cx.notify();
        }
        cx.on_next_frame(window, Self::scroll_probe);
    }
}
