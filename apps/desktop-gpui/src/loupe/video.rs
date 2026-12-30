//! Video occupies the Loupe stage exclusively. Do not route player keys to
//! the previously selected photo's rating or file commands.
mod luts;
#[cfg(feature = "quality-check")]
pub(crate) mod replay;
mod timeline;
use crate::{
    Viewer,
    shell::actions::Command,
    ui::{
        components::{button, icon, row},
        theme::{BODY, CAPTION, MONO, ROW_GAP, space},
    },
    workspace::Layout,
};
use gpui::{Context, Entity, RenderImage, StyledImage, Window, div, img, prelude::*, px};
use gpui_kit::assets::IconName;
use gpui_kit::base::{Transition, transition};
use gpui_kit::component::{
    ActiveTheme, Disableable, Selectable, Sizable,
    button::{Button, ButtonVariants},
    slider::{Slider, SliderEvent, SliderState, SliderValue},
};
use oxy_core::{
    contracts::{VideoAction, VideoSpeed, VideoState},
    playback::VideoSession,
};
#[cfg(not(target_os = "macos"))]
use raw_window_handle::HasWindowHandle;
#[cfg(not(target_os = "macos"))]
use std::{cell::Cell, rc::Rc};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

const BAR_MAX_WIDTH: f32 = 1040.;
const CONTROLS_TIMEOUT: Duration = Duration::from_secs(5);
const CONTROLS_FADE: Duration = Duration::from_millis(200);

struct Controls {
    deadline: Option<Instant>,
    leaving_until: Option<Instant>,
    adjusting_volume: bool,
    seeking: bool,
}

impl Controls {
    fn leave(&mut self, now: Instant) -> bool {
        if self.seeking || self.adjusting_volume || self.deadline.is_none() {
            return false;
        }
        // The same pointer movement that left the bar also reaches the stage.
        self.deadline = None;
        self.leaving_until = Some(now + CONTROLS_FADE);
        true
    }

    fn wake(&mut self, cx: &mut Context<Player>) {
        self.leaving_until = None;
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum VideoPanel {
    Speed,
    Luts,
}

pub(crate) struct Player {
    #[cfg(target_os = "macos")]
    native_view: Option<gpui::NativeView>,
    session: VideoSession,
    poster: Option<Arc<RenderImage>>,
    state: VideoState,
    timeline: Entity<SliderState>,
    timeline_focus: gpui::FocusHandle,
    volume: Entity<SliderState>,
    controls_focus: gpui::FocusHandle,
    controls: Controls,
    panel: Option<VideoPanel>,
    speed_trigger: gpui::FocusHandle,
    speed_selection: gpui::FocusHandle,
    luts: luts::Panel,
    gallery: Option<Gallery>,
    error: Option<String>,
    layout: Layout,
}

struct Gallery {
    width: f32,
    previous: bool,
    next: bool,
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
        let core = &self.services.core;
        let session = match (gallery, self.library.directory.as_ref(), file) {
            (true, Some(root), Some(file)) => VideoSession::open_gallery(
                &core.runtime,
                &core.video_preferences,
                path,
                root.clone(),
                file.bytes,
                file.modified,
            ),
            _ => VideoSession::open(&core.runtime, &core.video_preferences, path),
        };
        self.gallery_video = gallery && session.is_ok();
        match session {
            Ok(session) => {
                let layout = self.layout;
                // Bind the existing filmstrip image to this selection only. A
                // standalone clip must never inherit the last gallery poster.
                let poster = self
                    .session
                    .selected
                    .filter(|_| gallery)
                    .and_then(|i| self.grid.images.get(&i)?.as_ref())
                    .map(|thumbnail| Arc::clone(&thumbnail.image));
                self.video = Some(cx.new(|cx| Player::new(session, layout, poster, cx)));
                if !gallery {
                    // The hidden grid won't measure another viewport until
                    // playback ends. Its queued work can yield immediately.
                    self.grid.prediction_task = None;
                    self.grid
                        .thumbnails
                        .reprioritize(&core.resource_service, &[], 0..0, 0);
                }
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
    fn new(
        session: VideoSession,
        layout: Layout,
        poster: Option<Arc<RenderImage>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let timeline = cx.new(|_| SliderState::new().max(1.).step(1.));
        let volume = cx.new(|_| SliderState::new().max(100.).step(1.));
        cx.subscribe(&timeline, |this, _, event: &SliderEvent, cx| {
            this.controls.wake(cx);
            this.controls.seeking = matches!(event, SliderEvent::Change(_));
            if let SliderEvent::Release(SliderValue::Single(n)) = event {
                this.send(VideoAction::Seek(timeline::target_ms(
                    *n,
                    this.state.duration_ms,
                )));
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
        let state = session.state().unwrap_or_default();
        let poster = poster.filter(|_| state.width == 0);
        let mut showing_poster = poster.is_some();
        cx.spawn(async move |this, cx| {
            loop {
                // A GPUI poster can cover the native picture until this tick.
                let ms = if cfg!(target_os = "macos") && showing_poster {
                    16
                } else {
                    100
                };
                cx.background_executor()
                    .timer(Duration::from_millis(ms))
                    .await;
                if !this
                    .update(cx, |this, cx| {
                        // Reuse the player status tick even while the movie is paused.
                        let expired = this.controls.expire(Instant::now());
                        match this.session.state() {
                            Ok(state) if state == this.state && !expired => return true,
                            Ok(state) => {
                                if this.state.width == 0 && state.width > 0 {
                                    showing_poster = false;
                                    this.poster = None;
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
            #[cfg(target_os = "macos")]
            native_view: None,
            state,
            poster,
            timeline,
            timeline_focus: cx.focus_handle().tab_stop(true),
            volume,
            session,
            layout,
            controls_focus: cx.focus_handle(),
            panel: None,
            speed_trigger: cx.focus_handle(),
            speed_selection: cx.focus_handle(),
            luts: luts::Panel::new(cx),
            controls: Controls {
                deadline: Some(Instant::now() + CONTROLS_TIMEOUT),
                leaving_until: None,
                adjusting_volume: false,
                seeking: false,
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
    fn toolbar_hovered(&mut self, inside: &bool, _: &mut Window, cx: &mut Context<Self>) {
        if !inside
            && self.layout.video_controls_auto_hide
            && self.panel.is_none()
            && self.controls.leave(Instant::now())
        {
            cx.notify();
        }
    }

    pub(super) fn gallery(&mut self, width: f32, previous: bool, next: bool) {
        self.gallery = Some(Gallery {
            width,
            previous,
            next,
        });
    }
    pub(crate) fn close_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(panel) = self.panel.take() else {
            return false;
        };
        let trigger = match panel {
            VideoPanel::Speed => &self.speed_trigger,
            VideoPanel::Luts => &self.luts.trigger,
        };
        window.focus(trigger, cx);
        self.controls.wake(cx);
        cx.notify();
        true
    }

    fn speed_button(&self, ready: bool, cx: &Context<Self>) -> Button {
        let speed = format!("{}×", self.state.speed.multiplier());
        let label = self.layout.text("Playback speed");
        Button::new("video-speed")
            .ghost()
            .xsmall()
            .compact()
            .disabled(!ready)
            .track_focus(&self.speed_trigger)
            .accessibility_label(format!("{label} · {speed}"))
            .tooltip(label)
            .flex_none()
            .h(px(28.))
            .px_1()
            .when(
                self.state.speed != VideoSpeed::Normal || self.panel == Some(VideoPanel::Speed),
                |b| b.text_color(cx.theme().primary),
            )
            .child(speed)
            .child(icon(IconName::ChevronDown, 12.))
            .on_click(cx.listener(|this, _, window, cx| {
                if this.panel == Some(VideoPanel::Speed) {
                    this.close_panel(window, cx);
                } else {
                    this.panel = Some(VideoPanel::Speed);
                    window.focus(&this.speed_selection, cx);
                    cx.notify();
                }
            }))
    }

    fn speed_panel(&self, cx: &Context<Self>) -> gpui::Div {
        row()
            .flex_wrap()
            .justify_center()
            .py_1()
            .children(VideoSpeed::ALL.map(|speed| {
                let selected = self.state.speed == speed;
                Button::new(("video-speed-option", speed as usize))
                    .ghost()
                    .xsmall()
                    .compact()
                    .selected(selected)
                    .when(selected, |b| b.track_focus(&self.speed_selection))
                    .label(format!("{}×", speed.multiplier()))
                    .min_w(gpui::rems(2.7))
                    .h(px(26.))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.state.speed != speed {
                            this.send(VideoAction::Speed(speed));
                            this.state.speed = speed;
                        }
                        this.close_panel(window, cx);
                    }))
            }))
    }

    fn set_volume(&mut self, value: u8, cx: &mut Context<Self>) {
        self.controls.wake(cx);
        let audio = self.state.audio.with_volume(value);
        if audio != self.state.audio {
            self.send(VideoAction::Audio(audio));
            self.state.audio = audio;
        }
        cx.notify();
    }
    pub(crate) fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        if self.state.width > 0 {
            self.set_volume(
                if self.state.audio.muted {
                    self.state.audio.level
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

#[cfg(target_os = "macos")]
pub(crate) fn native_video_view(
    presentation: &oxy_media::video::Presentation,
    window: &mut Window,
    cx: &mut gpui::App,
) -> std::io::Result<gpui::NativeView> {
    let view = presentation.embedded_view()?;
    // SAFETY: render runs on the main thread. The live presentation
    // lends an unattached NSView once and GPUI retains it until detach.
    let view = unsafe { gpui::NativeView::new(view, window, cx) }.map_err(std::io::Error::other)?;
    view.set_background(gpui::rgb(0), cx);
    Ok(view)
}

pub(crate) fn video_stage(
    surface: Option<impl IntoElement>,
    poster: Option<&Arc<RenderImage>>,
    input: impl IntoElement,
) -> gpui::Div {
    // Paint the input target after the native view so GPUI keeps mouse
    // and keyboard dispatch. Menus and tooltips use normal scene order.
    div()
        .absolute()
        .inset_0()
        .bg(gpui::rgb(0))
        .children(surface)
        .when_some(poster, |d, poster| {
            d.child(
                img(Arc::clone(poster))
                    .absolute()
                    .inset_0()
                    .size_full()
                    .object_fit(gpui::ObjectFit::Contain),
            )
        })
        .child(input)
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(target_os = "macos")]
        if self.native_view.is_none() && self.error.is_none() {
            match native_video_view(&self.session.presentation, window, cx) {
                Ok(view) => self.native_view = Some(view),
                Err(error) => self.error = Some(error.to_string()),
            }
        }
        let s = &self.state;
        let l = self.layout;
        let volume = self.state.audio.audible();
        if self.volume.read(cx).value().end() != f32::from(volume) {
            self.volume.update(cx, |slider, cx| {
                slider.set_value(f32::from(volume), window, cx);
            });
        }
        let position = if self.controls.seeking {
            timeline::target_ms(self.timeline.read(cx).value().end(), s.duration_ms)
        } else if s.ended {
            s.duration_ms
        } else {
            s.position_ms
        };
        if !self.controls.seeking {
            let max = s.duration_ms.saturating_sub(1).max(1) as f32;
            let value = (position as f32).min(max);
            let slider = self.timeline.read(cx);
            if slider.max_value() != max || slider.value().end() != value {
                self.timeline.update(cx, |slider, cx| {
                    if slider.max_value() != max {
                        slider.set_max(max, window, cx);
                    }
                    slider.set_value(value, window, cx);
                });
            }
        }
        let visible = self.panel.is_some()
            || s.width == 0
            || self.controls.visible(
                l.video_controls_auto_hide,
                window.last_input_was_keyboard()
                    && self.controls_focus.contains_focused(window, cx),
            );
        let fade = transition(
            "video-controls-fade",
            if visible { 1_f32 } else { 0. },
            Transition::new(if visible {
                Duration::ZERO
            } else {
                CONTROLS_FADE
            }),
            window,
            cx,
        );
        let painted = fade > 0.;
        // Only out-of-scene video layers need a cutout for the toolbar.
        #[cfg(not(target_os = "macos"))]
        let controls_bounds = Rc::new(Cell::new(None::<gpui::Bounds<gpui::Pixels>>));
        #[cfg(not(target_os = "macos"))]
        let surface = {
            let measured = Rc::clone(&controls_bounds);
            let target = self.session.presentation.clone();
            Some(
                gpui::canvas(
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
                            target.attach(
                                handle.as_raw(),
                                rect,
                                f64::from(window.scale_factor()),
                                controls,
                            );
                        }
                    },
                )
                .size_full(),
            )
        };
        #[cfg(target_os = "macos")]
        let surface = self.native_view.clone();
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
        let compact = (width - 24.).min(BAR_MAX_WIDTH) < 490. * f32::from(l.font_percent) / 100.;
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
        let stage_command = if self.panel.is_some() {
            Command::Escape
        } else {
            Command::ToggleVideo
        };
        let input = gpui_kit::base::Button::new("video-stage")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_move(cx.listener(|this, _, _, cx| {
                if this
                    .controls
                    .leaving_until
                    .is_none_or(|until| Instant::now() >= until)
                {
                    this.controls.wake(cx);
                }
            }))
            .accessibility_label(l.text(label))
            .tab_stop(false)
            .disabled(!ready)
            .when(ready, Styled::cursor_pointer)
            .on_click(move |_, window, cx| {
                window.dispatch_action(Box::new(stage_command), cx);
            });
        let stage = video_stage(surface, self.poster.as_ref(), input);
        let time = row()
            .gap_0()
            .flex_1()
            .flex_col()
            .items_start()
            .child(
                div()
                    .font_family(MONO)
                    .text_size(CAPTION)
                    .child(timeline::time_label(position, self.controls.seeking))
                    .when(!compact, |d| {
                        d.child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(format!(" / {}", clock(s.duration_ms))),
                        )
                    })
                    .flex(),
            )
            .min_w_0()
            .overflow_hidden();
        let detail = div()
            .flex_1()
            .truncate()
            .text_size(CAPTION)
            .text_color(theme.muted_foreground)
            .child(if compact && ready {
                clock(s.duration_ms)
            } else {
                info
            });
        let speed = self.speed_button(ready, cx);
        let time = if compact {
            time.child(row().w_full().gap_0().child(detail).child(speed.h(px(20.))))
        } else {
            row()
                .flex_1()
                .child(time.child(detail.w_full().flex_none()))
                .child(speed)
        };
        let transport = row()
            .flex_none()
            .gap(if compact { space().xxs } else { space().sm })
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
            .min_w_0()
            .justify_end()
            .gap(if compact { space().xxs } else { ROW_GAP })
            .child(self.lut_button(ready, width, cx))
            .child(
                button(
                    "video-mute",
                    l.text(if self.state.audio.muted {
                        "Unmute"
                    } else {
                        "Mute"
                    }),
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
            .when(width >= 660., |d| {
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
        let toolbar = div()
            .id("video-bar")
            .flex()
            .track_focus(&self.controls_focus)
            .hover_listener_mode(gpui::HoverListenerMode::InputModalityIndependent)
            .on_hover(cx.listener(Self::toolbar_hovered))
            .on_mouse_move(cx.listener(|this, _, _, cx| this.controls.wake(cx)))
            .relative()
            .flex_col()
            .items_stretch()
            .w_full()
            .max_w(px(BAR_MAX_WIDTH))
            .flex_none()
            .rounded(px(oxy_media::video::VIDEO_CONTROL_RADIUS as f32))
            .bg(theme.popover)
            .px(space().lg)
            .pt(px(5.))
            .pb(px(10.))
            .when(painted, |d| {
                #[cfg(not(target_os = "macos"))]
                let d = d.child(
                    gpui::canvas(
                        move |bounds, _, _| controls_bounds.set(Some(bounds)),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                );
                d.occlude()
            })
            .opacity(fade * f32::from(l.video_controls_opacity) / 100.)
            .when(self.panel == Some(VideoPanel::Luts), |d| {
                d.child(self.lut_panel(window, cx))
            })
            .when(self.panel == Some(VideoPanel::Speed), |d| {
                d.child(self.speed_panel(cx))
            })
            .child(
                gpui_kit::base::ToolbarGroup::new("video-controls")
                    .label(l.text("Video controls"))
                    .tab_stop(false)
                    .flex_col()
                    .items_stretch()
                    .child(self.seek_bar(ready && s.duration_ms > 0, window, cx))
                    .child(row().mt(px(3.)).child(time).child(transport).child(audio)),
            );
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
        player.child(if painted {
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
            leaving_until: None,
            seeking: false,
            adjusting_volume: false,
        };
        assert!(!controls.expire(now + Duration::from_millis(4999)));
        assert!(controls.visible(true, false));
        assert!(controls.expire(now + Duration::from_secs(5)));
        assert!(!controls.expire(now + CONTROLS_TIMEOUT));
        assert!(!controls.visible(true, false));
        assert!(controls.visible(false, false));
        assert!(controls.visible(true, true));
        controls.seeking = true;
        assert!(controls.visible(true, false));
        controls.seeking = false;
        controls.adjusting_volume = true;
        assert!(controls.visible(true, false));
        controls.deadline = Some(now + CONTROLS_TIMEOUT);
        assert!(!controls.leave(now));
        controls.adjusting_volume = false;
        assert!(controls.visible(true, false));
        assert!(controls.leave(now));
        assert!(!controls.visible(true, false));
        assert!(controls.visible(false, false));
    }

    #[test]
    fn elapsed_time_uses_hours_for_long_clips() {
        assert_eq!(clock(3599999), "59:59");
        assert_eq!(clock(3601000), "1:00:01");
    }
}
