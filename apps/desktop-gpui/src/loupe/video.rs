//! Video occupies the Loupe stage exclusively. Do not route player keys to
//! the previously selected photo's rating or file commands.
use crate::{
    Viewer,
    shell::actions::Command,
    ui::{
        components::{button, icon, row},
        theme::{BODY, CAPTION, MONO},
    },
    workspace::Layout,
};
use gpui::{Context, Entity, Window, div, prelude::*, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme,
    button::ButtonVariants,
    slider::{Slider, SliderEvent, SliderState, SliderValue},
};
use oxy_core::{
    contracts::{VideoAction, VideoState},
    playback::VideoSession,
};
use raw_window_handle::HasWindowHandle;
use std::{
    cell::Cell,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

const CONTROLS_TIMEOUT: Duration = Duration::from_millis(2500);

struct Controls {
    deadline: Option<Instant>,
    adjusting_volume: bool,
    seeking: bool,
}

impl Controls {
    fn wake(&mut self, cx: &mut Context<Player>) {
        if self
            .deadline
            .replace(Instant::now() + CONTROLS_TIMEOUT)
            .is_none()
        {
            cx.notify();
        }
    }

    fn visible(&self, auto_hide: bool, keyboard_focus: bool) -> bool {
        !auto_hide
            || self.deadline.is_some()
            || self.seeking
            || self.adjusting_volume
            || keyboard_focus
    }

    fn expire(&mut self, now: Instant) -> bool {
        if self.deadline.is_some_and(|deadline| now >= deadline) {
            self.deadline = None;
            return true;
        }
        false
    }
}

pub(crate) struct Player {
    session: VideoSession,
    state: VideoState,
    timeline: Entity<SliderState>,
    volume: Entity<SliderState>,
    controls_focus: gpui::FocusHandle,
    controls: Controls,
    audio: Audio,
    gallery: Option<Gallery>,
    error: Option<String>,
    layout: Layout,
}

struct Gallery {
    width: f32,
    previous: bool,
    next: bool,
}

// Keep the last audible level per clip. Zero mutes without overwriting it.
struct Audio {
    level: u8,
    muted: bool,
}

impl Audio {
    fn audible(&self) -> u8 {
        if self.muted { 0 } else { self.level }
    }

    fn set(&mut self, value: u8) -> impl Iterator<Item = VideoAction> + use<> {
        let volume = (value > 0 && value != self.level).then(|| {
            self.level = value;
            VideoAction::Volume(value)
        });
        let mute = (self.muted != (value == 0)).then(|| {
            self.muted = value == 0;
            VideoAction::Mute(self.muted)
        });
        // Lower the volume before enabling audio on a newly opened clip.
        volume.into_iter().chain(mute)
    }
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
        let runtime = &self.services.core.runtime;
        let session = match (gallery, self.library.directory.as_ref(), file) {
            (true, Some(root), Some(file)) => {
                VideoSession::open_gallery(runtime, path, root.clone(), file.bytes, file.modified)
            }
            _ => VideoSession::open(runtime, path),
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
    let minutes = ms / 60000;
    let seconds = ms / 1000 % 60;
    if minutes >= 60 {
        format!("{}:{:02}:{seconds:02}", minutes / 60, minutes % 60)
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

impl Player {
    fn new(session: VideoSession, layout: Layout, cx: &mut Context<Self>) -> Self {
        let timeline = cx.new(|_| SliderState::new().max(1000.).step(1.));
        let volume = cx.new(|_| SliderState::new().max(100.).step(1.));
        cx.subscribe(&timeline, |this, _, event: &SliderEvent, cx| {
            this.controls.wake(cx);
            this.controls.seeking = matches!(event, SliderEvent::Change(_));
            if let SliderEvent::Release(SliderValue::Single(n)) = event {
                this.send(VideoAction::Seek(
                    this.state.duration_ms.saturating_sub(1) * *n as u64 / 1000,
                ));
                // Keep the released thumb at the accepted target through
                // repaints before the next periodic state refresh.
                if let Ok(state) = this.session.state() {
                    this.state = state;
                }
            }
            cx.notify();
        })
        .detach();
        cx.subscribe(&volume, |this, _, event: &SliderEvent, cx| {
            this.controls.wake(cx);
            this.controls.adjusting_volume = matches!(event, SliderEvent::Change(_));
            if let SliderEvent::Change(SliderValue::Single(n)) = event {
                this.set_volume(*n as u8, cx);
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
                        // Reuse the player status tick even while the movie is paused.
                        let expired = this.controls.expire(Instant::now());
                        match this.session.state() {
                            Ok(state) if state == this.state && !expired => return true,
                            Ok(state) => {
                                if this.state.width == 0 && state.width > 0 {
                                    this.controls.wake(cx);
                                }
                                this.state = state;
                            }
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
            controls_focus: cx.focus_handle(),
            controls: Controls {
                deadline: Some(Instant::now() + CONTROLS_TIMEOUT),
                adjusting_volume: false,
                seeking: false,
            },
            audio: Audio {
                level: 100,
                muted: true,
            },
            gallery: None,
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
    pub(super) fn gallery(&mut self, width: f32, previous: bool, next: bool) {
        self.gallery = Some(Gallery {
            width,
            previous,
            next,
        });
    }
    fn set_volume(&mut self, value: u8, cx: &mut Context<Self>) {
        self.controls.wake(cx);
        for action in self.audio.set(value) {
            self.send(action);
        }
        cx.notify();
    }
    pub(crate) fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        if self.state.width > 0 {
            self.set_volume(
                if self.audio.muted {
                    self.audio.level
                } else {
                    0
                },
                cx,
            );
        }
    }
    pub(crate) fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.state.width == 0 {
            return;
        }
        self.controls.wake(cx);
        if self.state.ended {
            self.send(VideoAction::Seek(0));
        }
        self.send(VideoAction::Pause(!self.state.paused && !self.state.ended));
        cx.notify();
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.state;
        let l = self.layout;
        let volume = self.audio.audible();
        if self.volume.read(cx).value().end() != f32::from(volume) {
            self.volume.update(cx, |slider, cx| {
                slider.set_value(f32::from(volume), window, cx);
            });
        }
        let position = if self.controls.seeking {
            s.duration_ms.saturating_sub(1) * self.timeline.read(cx).value().end() as u64 / 1000
        } else if s.ended {
            s.duration_ms
        } else {
            s.position_ms
        };
        if !self.controls.seeking && s.duration_ms > 0 {
            self.timeline.update(cx, |slider, cx| {
                slider.set_value(
                    (position as f32 / s.duration_ms as f32).min(1.) * 1000.,
                    window,
                    cx,
                );
            });
        }
        let visible = s.width == 0
            || self.controls.visible(
                l.video_controls_auto_hide,
                window.last_input_was_keyboard()
                    && self.controls_focus.contains_focused(window, cx),
            );
        // All prepaint callbacks run before the picture is attached in paint.
        // Measure the Kit toolbar itself, including font scaling and compact layouts.
        let controls_bounds = Rc::new(Cell::new(None::<gpui::Bounds<gpui::Pixels>>));
        let measured = Rc::clone(&controls_bounds);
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
                    let controls = measured.get().map(|bar| {
                        [
                            bar.origin.x - bounds.origin.x,
                            bar.origin.y - bounds.origin.y,
                            bar.size.width,
                            bar.size.height,
                        ]
                        .map(|p| f64::from(f32::from(p)))
                    });
                    #[cfg(target_os = "macos")]
                    if let raw_window_handle::RawWindowHandle::AppKit(view) = handle.as_raw() {
                        // SAFETY: GPUI paints on the main thread with the live NSView.
                        unsafe { target.attach(view.ns_view.as_ptr(), rect, controls) }
                    }
                    #[cfg(not(target_os = "macos"))]
                    target.attach(
                        handle.as_raw(),
                        rect,
                        f64::from(window.scale_factor()),
                        controls,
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
        let ready = s.width > 0 && self.error.is_none();
        let (label, glyph) = if s.ended {
            ("Replay", IconName::RotateCcw)
        } else if s.paused || !ready {
            ("Play", IconName::Play)
        } else {
            ("Pause", IconName::Pause)
        };
        let width = self
            .gallery
            .as_ref()
            .map_or_else(|| f32::from(window.viewport_size().width), |g| g.width);
        let compact = (width - 24.).min(720.) < 490. * f32::from(l.font_percent) / 100.;
        let theme = cx.theme();
        let player = div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.popover)
            .text_color(theme.foreground)
            .text_size(BODY)
            .when(self.gallery.is_none(), |d| {
                d.child(
                    row()
                        .h(px(40.))
                        .flex_none()
                        .px_3()
                        .child(
                            button("video-back", l.text("Back"), Command::Escape, true)
                                .child(icon(IconName::ArrowLeft, 17.)),
                        )
                        .child(div().flex_1().truncate().child(s.name.clone())),
                )
            });
        if let Some(error) = &self.error {
            return player.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p_3()
                    .child(format!("{info} · {}", l.text(error))),
            );
        }
        let stage = gpui_kit::base::Button::new("video-stage")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_move(cx.listener(|this, _, _, cx| this.controls.wake(cx)))
            .bg(gpui::rgb(0x000000))
            .accessibility_label(l.text(label))
            .tab_stop(false)
            .disabled(!ready)
            .when(ready, Styled::cursor_pointer)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(Command::ToggleVideo), cx))
            .child(stage);
        let time = row()
            .gap_0()
            .flex_1()
            .flex_col()
            .items_start()
            .child(
                div()
                    .font_family(MONO)
                    .text_size(CAPTION)
                    .child(clock(position))
                    .when(!compact, |d| {
                        d.child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(format!(" / {}", clock(s.duration_ms))),
                        )
                    })
                    .flex(),
            )
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_size(CAPTION)
                    .text_color(theme.muted_foreground)
                    .child(if compact && ready {
                        clock(s.duration_ms)
                    } else {
                        info
                    }),
            );
        let transport = row()
            .flex_none()
            .gap(px(if compact { 2. } else { 8. }))
            .when_some(self.gallery.as_ref(), |d, g| {
                d.child(
                    button(
                        "video-prev",
                        l.text("Previous file"),
                        Command::Previous,
                        g.previous,
                    )
                    .size(px(30.))
                    .rounded(px(15.))
                    .child(icon(IconName::SkipBack, 16.)),
                )
            })
            .child(
                button("video-toggle", l.text(label), Command::ToggleVideo, ready)
                    .primary()
                    .size(px(36.))
                    .rounded(px(18.))
                    .child(icon(glyph, 18.)),
            )
            .when_some(self.gallery.as_ref(), |d, g| {
                d.child(
                    button("video-next", l.text("Next file"), Command::Next, g.next)
                        .size(px(30.))
                        .rounded(px(15.))
                        .child(icon(IconName::SkipForward, 16.)),
                )
            });
        let speaker = match volume {
            0 => IconName::VolumeX,
            1..=49 => IconName::Volume1,
            _ => IconName::Volume2,
        };
        let audio = row()
            .flex_1()
            .justify_end()
            .gap(px(8.))
            .child(
                button(
                    "video-mute",
                    l.text(if self.audio.muted { "Unmute" } else { "Mute" }),
                    Command::MuteVideo,
                    ready,
                )
                .size(px(30.))
                .rounded(px(15.))
                .child(icon(speaker, 17.)),
            )
            .child(
                div()
                    .w(px(if compact { 58. } else { 86. }))
                    .min_w_0()
                    .child(
                        Slider::new(&self.volume)
                            .disabled(!ready)
                            .accessibility_label(l.text("Volume"))
                            .bg(theme.foreground)
                            .text_color(theme.foreground),
                    ),
            )
            .when(!compact, |d| {
                d.child(
                    div()
                        .w(gpui::rems(2.25))
                        .text_right()
                        .text_size(CAPTION)
                        .text_color(theme.muted_foreground)
                        .font_family(MONO)
                        .child(format!("{volume}%")),
                )
            });
        let toolbar = gpui_kit::base::ToolbarGroup::new("video-controls")
            .label(l.text("Video controls"))
            .track_focus(&self.controls_focus)
            .tab_stop(false)
            .on_mouse_move(cx.listener(|this, _, _, cx| this.controls.wake(cx)))
            .relative()
            .flex_col()
            .items_stretch()
            .w_full()
            .max_w(px(720.))
            .flex_none()
            .rounded(px(oxy_media::video::VIDEO_CONTROL_RADIUS as f32))
            .bg(theme.popover)
            .px(px(16.))
            .pt(px(5.))
            .pb(px(10.))
            .when(visible, |d| {
                d.occlude().child(
                    gpui::canvas(
                        move |bounds, _, _| controls_bounds.set(Some(bounds)),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
            })
            .when(!visible, |d| d.opacity(0.))
            .child(
                Slider::new(&self.timeline)
                    .accessibility_label(l.text("Seek"))
                    .disabled(!ready || s.duration_ms == 0)
                    .text_color(theme.primary),
            )
            .child(row().mt(px(3.)).child(time).child(transport).child(audio));
        let overlay = div()
            .absolute()
            .left(px(12.))
            .right(px(12.))
            .bottom(px(12.))
            .flex()
            .justify_center()
            .child(toolbar);
        // Keep tab stops mounted. Behind the stage, idle controls cannot
        // intercept a click intended for the movie.
        let viewport = div().relative().flex_1().min_h_0();
        player.child(if visible {
            viewport.child(stage).child(overlay)
        } else {
            viewport.child(overlay).child(stage)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_controls_hide_once_and_remain_available_during_interaction() {
        let now = Instant::now();
        let mut controls = Controls {
            deadline: Some(now + CONTROLS_TIMEOUT),
            seeking: false,
            adjusting_volume: false,
        };
        assert!(!controls.expire(now));
        assert!(controls.visible(true, false));
        assert!(controls.expire(now + CONTROLS_TIMEOUT));
        assert!(!controls.expire(now + CONTROLS_TIMEOUT));
        assert!(!controls.visible(true, false));
        assert!(controls.visible(false, false));
        assert!(controls.visible(true, true));
        controls.seeking = true;
        assert!(controls.visible(true, false));
        controls.seeking = false;
        controls.adjusting_volume = true;
        assert!(controls.visible(true, false));
    }

    #[test]
    fn muted_drag_sets_level_before_unmuting_and_zero_preserves_it() {
        let mut audio = Audio {
            level: 100,
            muted: true,
        };
        assert_eq!(audio.audible(), 0);
        let actions = audio.set(27).collect::<Vec<_>>();
        assert!(matches!(
            actions.as_slice(),
            [VideoAction::Volume(27), VideoAction::Mute(false)]
        ));
        assert_eq!(audio.audible(), 27);
        assert_eq!(audio.set(27).count(), 0);
        assert!(matches!(audio.set(0).next(), Some(VideoAction::Mute(true))));
        assert_eq!(audio.audible(), 0);
        assert!(matches!(
            audio.set(audio.level).next(),
            Some(VideoAction::Mute(false))
        ));
        assert_eq!(audio.audible(), 27);
    }

    #[test]
    fn elapsed_time_uses_hours_for_long_clips() {
        assert_eq!(clock(3599999), "59:59");
        assert_eq!(clock(3601000), "1:00:01");
    }
}
