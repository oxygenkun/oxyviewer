//! Standalone playback surface, deliberately independent of the photo profile.
use gpui::{
    App, Bounds, Context, Entity, ObjectFit, QuitMode, RenderImage, Window, WindowBounds,
    WindowOptions, div, img, prelude::*, px, rgb, size,
};
use gpui_kit::component::{
    Theme, ThemeMode,
    button::Button,
    slider::{Slider, SliderEvent, SliderState, SliderValue},
};
use oxy_core::playback::Playback;
use oxy_media::video::{Status, Transfer};
use std::{sync::Arc, time::Duration};

gpui::actions!(video_probe, [CloseProbe]);

struct Player {
    playback: Arc<Playback>,
    status: Status,
    frame: Option<Arc<RenderImage>>,
    timeline: Entity<SliderState>,
    volume: Entity<SliderState>,
    dragging: bool,
    error: Option<String>,
}

fn time(ms: u64) -> String {
    format!("{:02}:{:02}", ms / 60000, ms / 1000 % 60)
}

impl Player {
    fn new(playback: Arc<Playback>, cx: &mut Context<Self>) -> Self {
        let timeline = cx.new(|_| SliderState::new().max(1000.).step(1.));
        let volume = cx.new(|_| SliderState::new().max(100.).default_value(100.));
        cx.subscribe(&timeline, |this, _, event: &SliderEvent, _| {
            this.dragging = matches!(event, SliderEvent::Change(_));
            if let SliderEvent::Release(SliderValue::Single(n)) = event {
                this.playback
                    .seek(this.status.duration.saturating_sub(1) * *n as u64 / 1000);
            }
        })
        .detach();
        cx.subscribe(&volume, |this, _, event: &SliderEvent, _| {
            if let SliderEvent::Release(SliderValue::Single(n)) = event {
                this.playback.volume(*n as u8);
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(8))
                    .await;
                if !this.update(cx, Player::poll).unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
        Self {
            playback,
            timeline,
            volume,
            status: Status::default(),
            frame: None,
            dragging: false,
            error: None,
        }
    }

    fn poll(&mut self, cx: &mut Context<Self>) -> bool {
        match self.playback.take() {
            Ok(Some(packet)) => {
                self.status = packet.status;
                let layout = packet.status.layout;
                let Some(pixels) =
                    image::RgbaImage::from_raw(layout.width, layout.height, packet.pixels)
                else {
                    self.error = Some("Invalid video frame".into());
                    cx.notify();
                    return false;
                };
                let next = Arc::new(RenderImage::new([image::Frame::new(pixels)]));
                if let Some(old) = self.frame.replace(next) {
                    cx.drop_image(old, None);
                } else {
                    eprintln!(
                        "GPUI first frame received at {} ms",
                        self.playback.elapsed_ms()
                    );
                }
                cx.notify();
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return false;
            }
            Ok(None) => {}
        }
        true
    }
}

impl Render for Player {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.status;
        let position = if s.ended { s.duration } else { s.position };
        if !self.dragging && s.duration > 0 {
            let progress = (position as f32 / s.duration as f32).min(1.) * 1000.;
            self.timeline
                .update(cx, |slider, cx| slider.set_value(progress, window, cx));
        }
        let toolbar_height = px(60.);
        let controls = div()
            .h(toolbar_height)
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .p_3()
            .bg(rgb(0x171717))
            .child(
                Button::new("pause")
                    .label(if s.ended {
                        "Replay"
                    } else if s.paused {
                        "Play"
                    } else {
                        "Pause"
                    })
                    .on_click(cx.listener(|this, _, _, _| {
                        if this.status.ended {
                            this.playback.seek(0);
                        }
                        this.playback
                            .pause(!this.status.paused && !this.status.ended);
                    })),
            )
            .child(format!("{} / {}", time(position), time(s.duration)))
            .child(div().flex_1().child(Slider::new(&self.timeline)))
            .when(s.transfer != Transfer::Other, |row| {
                row.child("HDR · SDR preview")
            })
            .child(
                Button::new("mute")
                    .label(if s.muted { "Unmute" } else { "Mute" })
                    .on_click(cx.listener(|this, _, _, _| {
                        this.playback.mute(!this.status.muted);
                    })),
            )
            .child(div().w(px(90.)).child(Slider::new(&self.volume)));
        let canvas = div()
            .flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center();
        let canvas = if let Some(error) = &self.error {
            canvas.child(error.clone())
        } else if let Some(frame) = &self.frame {
            // The texture always holds the native raster. Account for
            // non-square pixels only at the final presentation step.
            let viewport = window.viewport_size();
            let height = (viewport.height - toolbar_height).min(viewport.width / s.layout.aspect);
            canvas.child(
                img(Arc::clone(frame))
                    .w(height * s.layout.aspect)
                    .h(height)
                    .object_fit(ObjectFit::Fill),
            )
        } else {
            canvas.child("Opening video…")
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x0a0a0a))
            .text_color(rgb(0xfafafa))
            .text_sm()
            .child(canvas)
            .child(controls)
    }
}

fn main() -> std::io::Result<()> {
    let playback = Arc::new(Playback::from_example_args()?);
    let session = Arc::clone(&playback);
    gpui_platform::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            let keys = if cfg!(target_os = "macos") {
                ["cmd-w", "cmd-q"]
            } else {
                ["ctrl-w", "ctrl-q"]
            };
            cx.bind_keys([
                gpui::KeyBinding::new(keys[0], CloseProbe, None),
                gpui::KeyBinding::new(keys[1], CloseProbe, None),
            ]);
            cx.on_action(|_: &CloseProbe, cx| cx.quit());
            Theme::change(ThemeMode::Dark, None, cx);
            let bounds = Bounds::centered(None, size(px(960.), px(600.)), cx);
            let opening = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(620.), px(340.))),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("OxyViewer · Video · GPUI");
                    cx.new(|cx| Player::new(session, cx))
                },
            );
            cx.spawn(async move |cx| {
                if let Err(error) = opening.await {
                    eprintln!("Cannot open GPUI window: {error}");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
            cx.activate(true);
        });
    Ok(())
}
