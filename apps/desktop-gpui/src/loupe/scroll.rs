//! Route Loupe scroll input independently of the photo being loaded.
use crate::{Viewer, shell::actions::Command};
use gpui::{
    Context, Div, MouseButton, NavigationDirection, PinchEvent, ScrollEvent, ScrollSource,
    TouchPhase, prelude::*, px,
};

#[derive(Debug, PartialEq)]
enum Motion {
    Zoom(f32),
    Pan(f32, f32),
}

fn motion(event: &ScrollEvent, wheel_zoom: bool) -> Option<Motion> {
    let delta = event.delta.pixel_delta(px(20.));
    let (x, y) = (f32::from(delta.x), f32::from(delta.y));
    if event.touch_phase == TouchPhase::Cancelled || (x == 0. && y == 0.) {
        return None;
    }
    let m = event.modifiers;
    if event.source == ScrollSource::Touch
        || (event.delta.precise()
            && !(m.control || m.platform || m.alt || m.shift)
            && (!wheel_zoom || y == 0.))
    {
        return Some(Motion::Pan(x, y));
    }
    (y != 0.).then_some(Motion::Zoom(y * 0.002))
}

fn pinch_factor(event: &PinchEvent, sensitivity: u16) -> Option<f32> {
    // Some platforms bracket a pinch with zero deltas. Passing 1x to step
    // would cancel Space or its focus target while the photo is loading.
    if event.phase == TouchPhase::Cancelled || event.delta == 0. || event.delta <= -1. {
        return None;
    }
    let factor = (1. + event.delta).powf(f32::from(sensitivity) / 100.);
    (factor.is_finite() && factor > 0. && factor != 1.).then_some(factor)
}

impl Viewer {
    pub(super) fn loupe_scroll_events(
        &self,
        canvas: Div,
        image_size: Option<(u32, u32)>,
        cx: &Context<Self>,
    ) -> Div {
        canvas
            .on_pinch(cx.listener(|view, e: &PinchEvent, window, cx| {
                if let Some(factor) = pinch_factor(e, view.layout.sensitivity) {
                    view.zoom_at(factor, e.position, window);
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(move |view, event: &ScrollEvent, window, cx| {
                match motion(event, view.layout.wheel_zoom) {
                    Some(Motion::Zoom(amount)) => {
                        let sensitivity = if event.delta.precise() {
                            f32::from(view.layout.sensitivity) / 100.
                        } else {
                            1.
                        };
                        let ratio = (amount * sensitivity).exp();
                        view.zoom_at(ratio, event.position, window);
                        cx.notify();
                    }
                    Some(Motion::Pan(x, y)) => {
                        if let Some(size) = image_size {
                            view.loupe
                                .pan_input((x, y), size, view.zoom, window.scale_factor());
                            cx.notify();
                        }
                    }
                    None => {}
                }
            }))
            // GPUI also delivers native macOS swipe events as navigation buttons.
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|view, _, window, cx| view.run(&Command::Previous, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|view, _, window, cx| view.run(&Command::Next, window, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ScrollDelta, TouchPhase::*, point};

    fn pixels(x: f32, y: f32, touch_phase: TouchPhase) -> ScrollEvent {
        ScrollEvent {
            delta: ScrollDelta::Pixels(point(px(x), px(y))),
            touch_phase,
            ..Default::default()
        }
    }

    #[test]
    fn empty_or_cancelled_pinches_preserve_space_before_the_first_frame() {
        let mut loupe = crate::loupe::Loupe {
            pending_cycles: 1,
            ..Default::default()
        };
        let mut zoom = false;
        for (phase, delta) in [
            (Started, 0.),
            (Moved, f32::EPSILON / 4.),
            (Ended, 0.),
            (Cancelled, 0.5),
        ] {
            let event = PinchEvent {
                phase,
                delta,
                ..Default::default()
            };
            if let Some(factor) = pinch_factor(&event, 100) {
                zoom = loupe.step(factor, zoom, (80., -60.));
            }
        }
        loupe.resolve_input(0.1, Some((8000, 6000)), &mut zoom);
        assert!(zoom);
        assert_eq!(loupe.take_focus_target(true), Some(0.2));
    }

    #[test]
    fn pinch_keeps_nonzero_deltas_at_gesture_boundaries() {
        for phase in [Started, Moved, Ended] {
            let mut event = PinchEvent {
                phase,
                delta: 0.5,
                ..Default::default()
            };
            assert_eq!(pinch_factor(&event, 200), Some(2.25));
            event.delta = -0.5;
            assert_eq!(pinch_factor(&event, 100), Some(0.5));
        }
    }

    #[test]
    fn wheel_zoom_respects_preference_and_modifier_override() {
        let mut event = pixels(10., 20., Started);
        assert!(matches!(motion(&event,true),Some(Motion::Zoom(n)) if n>0.));
        assert_eq!(motion(&event, false), Some(Motion::Pan(10., 20.)));
        event.modifiers.alt = true;
        assert_eq!(motion(&event, false), motion(&event, true));
        let line = ScrollEvent {
            delta: ScrollDelta::Lines(point(0., 1.)),
            ..Default::default()
        };
        assert!(matches!(motion(&line, false), Some(Motion::Zoom(_))));
    }
    #[test]
    fn horizontal_scroll_pans_without_navigating() {
        for phase in [Started, Moved, Ended] {
            assert_eq!(
                motion(&pixels(-50., 0., phase), true),
                Some(Motion::Pan(-50., 0.))
            );
        }
        assert_eq!(motion(&pixels(50., 0., Cancelled), true), None);
    }
}
