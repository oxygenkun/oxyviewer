//! Video occupies the Loupe stage exclusively. Do not route player keys to
//! the previously selected photo's rating or file commands.
use crate::{Viewer, shell::actions::Command, workspace::Layout};
use gpui::{Context, Entity, Window, div, prelude::*, px};
use gpui_kit::component::{
    ActiveTheme,
    button::Button,
    slider::{Slider, SliderEvent, SliderState, SliderValue},
};
use oxy_core::{
    contracts::{VideoAction, VideoState},
    playback::VideoSession,
};
use raw_window_handle::HasWindowHandle;
use std::{path::PathBuf, time::Duration};

pub(crate) struct Player {
    session: VideoSession,
    state: VideoState,
    timeline: Entity<SliderState>,
    volume: Entity<SliderState>,
    dragging: bool,
    error: Option<String>,
    layout: Layout,
}

impl Viewer {
    pub(crate) fn choose_video(&mut self, cx: &mut Context<Self>) {
        if !self.can_load() {
            return;
        }
        self.picking = true;
        let choice = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(self.layout.text("Open video…").to_string().into()),
        });
        cx.spawn(async move |this, cx| {
            let result = choice.await;
            let _ = this.update(cx, |view, cx| {
                view.picking = false;
                if let Ok(Ok(Some(paths))) = result
                    && let Some(path) = paths.into_iter().next()
                {
                    view.open_video(path, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn open_video(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.start_video(path, false, cx);
    }
    pub(crate) fn start_video(&mut self, path: PathBuf, gallery: bool, cx: &mut Context<Self>) {
        if self.closing.is_some() {
            return;
        }
        let file = self
            .session
            .selected
            .and_then(|i| self.session.marks[i].file);
        let session = match (gallery, self.library.directory.as_ref(), file) {
            (true, Some(root), Some(file)) => {
                VideoSession::open_gallery(path, root.clone(), file.bytes, file.modified)
            }
            _ => VideoSession::open(path),
        };
        self.gallery_video = gallery && session.is_ok();
        match session {
            Ok(session) => {
                let layout = self.layout;
                self.video = Some(cx.new(|cx| Player::new(session, layout, cx)));
            }
            Err(error) => self.error = Some(error.to_string()),
        }
        cx.notify();
    }
}
fn clock(ms: u64) -> String {
    format!("{:02}:{:02}", ms / 60000, ms / 1000 % 60)
}

impl Player {
    fn new(session: VideoSession, layout: Layout, cx: &mut Context<Self>) -> Self {
        let timeline = cx.new(|_| SliderState::new().max(1000.).step(1.));
        let volume = cx.new(|_| SliderState::new().max(100.).default_value(100.));
        cx.subscribe(&timeline, |this, _, event: &SliderEvent, cx| {
            this.dragging = matches!(event, SliderEvent::Change(_));
            if let SliderEvent::Release(SliderValue::Single(n)) = event {
                this.send(VideoAction::Seek(
                    this.state.duration_ms.saturating_sub(1) * *n as u64 / 1000,
                ));
                // Keep the released thumb at the accepted target through
                // repaints before the next periodic state refresh.
                if let Ok(state) = this.session.state() {
                    this.state = state;
                }
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&volume, |this, _, event: &SliderEvent, _| {
            if let SliderEvent::Release(SliderValue::Single(n)) = event {
                this.send(VideoAction::Volume(*n as u8));
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if !this
                    .update(cx, |this, cx| {
                        match this.session.state() {
                            Ok(state) if state == this.state => return true,
                            Ok(state) => this.state = state,
                            Err(error) => this.error = Some(error),
                        }
                        cx.notify();
                        this.error.is_none()
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            state: session.state().unwrap_or_default(),
            timeline,
            volume,
            session,
            layout,
            dragging: false,
            error: None,
        }
    }
    fn send(&mut self, action: VideoAction) {
        if self.error.is_none()
            && let Err(error) = self.session.control(action)
        {
            self.error = Some(error);
        }
    }
    pub(crate) fn toggle_mute(&mut self) {
        self.send(VideoAction::Mute(!self.state.muted));
    }
    pub(crate) fn toggle(&mut self) {
        if self.state.ended {
            self.send(VideoAction::Seek(0));
        }
        self.send(VideoAction::Pause(!self.state.paused && !self.state.ended));
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.state;
        let l = self.layout;
        let position = if s.ended {
            s.duration_ms
        } else {
            s.position_ms
        };
        if !self.dragging && s.duration_ms > 0 {
            self.timeline.update(cx, |slider, cx| {
                slider.set_value(
                    (position as f32 / s.duration_ms as f32).min(1.) * 1000.,
                    window,
                    cx,
                );
            });
        }
        let target = self.session.presentation.clone();
        let stage = gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                if let Ok(handle) = HasWindowHandle::window_handle(window) {
                    let rect = [
                        bounds.origin.x,
                        bounds.origin.y,
                        bounds.size.width,
                        bounds.size.height,
                    ]
                    .map(|p| f64::from(f32::from(p)));
                    #[cfg(target_os = "macos")]
                    if let raw_window_handle::RawWindowHandle::AppKit(view) = handle.as_raw() {
                        // SAFETY: GPUI paints on the main thread with the live NSView.
                        unsafe { target.attach(view.ns_view.as_ptr(), rect, None) }
                    }
                    #[cfg(not(target_os = "macos"))]
                    target.attach(
                        handle.as_raw(),
                        rect,
                        f64::from(window.scale_factor()),
                        None,
                    );
                }
            },
        )
        .size_full();
        let info = if self.error.is_some() {
            l.text("Video unavailable").to_string()
        } else if s.width == 0 {
            l.text("Opening video…").to_string()
        } else {
            format!(
                "{} × {}  ·  {}{}",
                s.width,
                s.height,
                if s.hardware { "HW" } else { "SW" },
                if s.hdr { "  ·  HDR → SDR" } else { "" }
            )
        };
        let player = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .text_sm()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_2()
                    .child(Button::new("video-back").label(l.text("Back")).on_click(
                        |_, window, cx| window.dispatch_action(Box::new(Command::Escape), cx),
                    ))
                    .child(div().flex_1().truncate().child(s.name.clone()))
                    .child(info),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .bg(gpui::rgb(0x000000))
                    .child(stage),
            );
        if let Some(error) = &self.error {
            return player.child(div().p_2().child(l.text(error).to_owned()));
        }
        player.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .p_2()
                .child(
                    Button::new("video-toggle")
                        .label(l.text(if s.ended {
                            "Replay"
                        } else if s.paused {
                            "Play"
                        } else {
                            "Pause"
                        }))
                        .on_click(cx.listener(|this, _, _, _| this.toggle())),
                )
                .child(format!("{} / {}", clock(position), clock(s.duration_ms)))
                .child(div().flex_1().child(Slider::new(&self.timeline)))
                .child(
                    Button::new("video-mute")
                        .label(l.text(if s.muted { "Unmute" } else { "Mute" }))
                        .on_click(cx.listener(|this, _, _, _| {
                            this.toggle_mute();
                        })),
                )
                .child(div().w(px(90.)).child(Slider::new(&self.volume))),
        )
    }
}
