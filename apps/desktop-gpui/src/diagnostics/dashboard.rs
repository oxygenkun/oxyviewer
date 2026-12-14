//! On-demand samples only. Core owns the last usable state for busy queues.
use crate::{
    Viewer,
    shell::actions::Command,
    ui::components::{button, heading, row},
};
use gpui::{Context, Div, div, prelude::*};
use gpui_kit::component::{
    Sizable,
    alert::Alert,
    scroll::ScrollableElement,
    table::{Table, TableBody, TableCell, TableHead, TableHeader, TableRow},
};
use oxy_core::contracts::DebugQueueSnapshot;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Control {
    Toggle,
    Pause,
    Refresh,
}
#[derive(Default)]
pub struct Dashboard {
    pub open: bool,
    paused: bool,
    busy: bool,
    sample: Option<DebugQueueSnapshot>,
    error: Option<String>,
    generation: u64,
}

#[cfg(feature = "quality-check")]
impl Dashboard {
    pub(crate) fn snapshot(sample: DebugQueueSnapshot) -> Self {
        Self {
            open: true,
            paused: true,
            sample: Some(sample),
            ..Self::default()
        }
    }
}

impl Viewer {
    pub fn queues(&mut self, action: Control, cx: &mut Context<Self>) {
        let state = &mut self.dashboard;
        match action {
            Control::Toggle => {
                state.open = !state.open;
                state.paused = false;
            }
            Control::Pause => state.paused = !state.paused,
            Control::Refresh => {}
        }
        state.generation += 1;
        if state.open && (!state.paused || action == Control::Refresh) && !state.busy {
            self.sample_queues(cx);
        }
        cx.notify();
    }
    fn sample_queues(&mut self, cx: &mut Context<Self>) {
        if self.dashboard.busy || !self.dashboard.open || self.closing.is_some() {
            return;
        }
        self.dashboard.busy = true;
        let requested = Instant::now();
        self.run_worker(
            "gpui-diagnostics",
            move |app| app.queue_diagnostics.collect(requested),
            |v, result, cx| {
                let state = &mut v.dashboard;
                state.busy = false;
                if !state.open {
                    return;
                }
                match result {
                    Ok(s) => {
                        state.sample = Some(s);
                        state.error = None;
                    }
                    Err(e) => state.error = Some(e),
                }
                if state.paused {
                    return;
                }
                let generation = state.generation;
                cx.spawn(async move |this, cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    let _ = this.update(cx, |v, cx| {
                        if v.dashboard.generation == generation {
                            v.sample_queues(cx);
                        }
                    });
                })
                .detach();
            },
            cx,
        );
    }

    pub fn queue_panel(&self) -> Div {
        let s = &self.dashboard;
        let l = self.layout;
        let control = |id: &'static str, title: &'static str, action, enabled| {
            button(id, l.text(title), Command::Queues(action), enabled)
                .px_2()
                .child(l.text(title))
        };
        let mut panel = div()
            .size_full()
            .p_4()
            .child(
                row()
                    .child(heading(l.text("Worker queues")))
                    .child(div().flex_1())
                    .child(control(
                        "pause-queues",
                        if s.paused { "Resume" } else { "Pause" },
                        Control::Pause,
                        true,
                    ))
                    .child(control(
                        "refresh-queues",
                        "Refresh",
                        Control::Refresh,
                        !s.busy,
                    ))
                    .child(control("close-queues", "Close", Control::Toggle, true)),
            )
            .when_some(s.error.clone(), |d, e| {
                d.child(Alert::error("queue-error", e).small())
            });
        if let Some(sample) = &s.sample {
            panel = panel.child(format!(
                "{} · {} µs / {} µs",
                sample.captured_at_unix_ms, sample.worker_wait_micros, sample.collection_micros
            ));
            for q in &sample.queues {
                let stale = sample.stale_queues.contains(&q.name);
                panel = panel.child(div().mt_3().child(format!(
                    "{} · {} / {} · {} {} {}",
                    q.name,
                    q.active.len(),
                    q.concurrency,
                    q.pending.len(),
                    l.text("pending"),
                    if stale { l.text("Stale sample") } else { "" }
                )));
                let mut body = TableBody::new();
                for job in q.active.iter().chain(q.pending.iter()).take(30) {
                    let path = job
                        .path
                        .as_deref()
                        .or(job.root_path.as_deref())
                        .map_or_else(|| job.key.clone(), crate::workspace::name);
                    body = body.child(
                        TableRow::new()
                            .child(TableCell::new().child(job.stage.to_string()))
                            .child(
                                TableCell::new()
                                    .text_right()
                                    .child(job.priority.to_string()),
                            )
                            .child(TableCell::new().child(div().truncate().child(path))),
                    );
                }
                let titles = if l.chinese {
                    ["阶段", "优先级", "文件"]
                } else {
                    ["Stage", "Priority", "File"]
                };
                panel = panel.child(
                    Table::new()
                        .id(format!("queue-{}", q.name))
                        .xsmall()
                        .accessibility_label(q.name.to_string())
                        .child(TableHeader::new().child(
                            TableRow::new().children(titles.map(|t| TableHead::new().child(t))),
                        ))
                        .child(body),
                );
            }
        }
        div().size_full().child(
            div()
                .overflow_y_scrollbar()
                .id("queue-content")
                .size_full()
                .child(panel),
        )
    }
}
