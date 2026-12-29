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
    if event.touch_phase == TouchPhase::Cancelled
        || !x.is_finite()
        || !y.is_finite()
        || (x == 0. && y == 0.)
    {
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
        center: (f32, f32),
        cx: &Context<Self>,
    ) -> Div {
        // Events still target this stage if navigation reset the incoming
        // loupe before layout. Use the geometry that received the gesture.
        let anchor = move |p: gpui::Point<gpui::Pixels>| {
            (f32::from(p.x) - center.0, f32::from(p.y) - center.1)
        };
        canvas
            .on_pinch(cx.listener(move |view, e: &PinchEvent, _, cx| {
                if let Some(factor) = pinch_factor(e, view.layout.sensitivity) {
                    view.zoom_around(factor, anchor(e.position));
                    cx.notify();
                }
            }))
            .on_scroll(cx.listener(move |view, event: &ScrollEvent, _, cx| {
                match motion(event, view.layout.wheel_zoom) {
                    Some(Motion::Zoom(amount)) => {
                        let sensitivity = if event.delta.precise() {
                            f32::from(view.layout.sensitivity) / 100.
                        } else {
                            1.
                        };
                        let ratio = (amount * sensitivity).exp();
                        view.zoom_around(ratio, anchor(event.position));
                        cx.notify();
                    }
                    Some(Motion::Pan(x, y)) => {
                        view.loupe.pan_input((x, y), view.zoom);
                        if view.loupe.drawn_image.is_some() {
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
    fn scroll_after_zoom_before_the_first_image_keeps_the_requested_pan() {
        let viewport = (888., 656.);
        let source = (8000, 6000);
        let Some(Motion::Pan(x, y)) = motion(&pixels(42., -30., Moved), false) else {
            panic!("expected a pan");
        };
        for target in [Some(1.), Some(0.75), None] {
            let run = |thumbnail| {
                let mut loupe = crate::loupe::Loupe::default();
                let mut zoom = true;
                match target {
                    Some(1.) => loupe.set_actual(false),
                    Some(percent) => loupe.set_percent(percent, &mut zoom),
                    None => zoom = loupe.step(2., false, (80., -60.)),
                }
                if thumbnail {
                    loupe.resolve_input(10., None, &mut zoom);
                    loupe.layer(None, (80, 60), target.is_none(), viewport, 1., 10.);
                }
                loupe.pan_input((x, y), zoom);
                loupe.resolve_input(0.1, Some(source), &mut zoom);
                loupe.layer(None, source, zoom, viewport, 1., 0.1);
                loupe.offset
            };
            let expected = if target.is_none() {
                (-38., 30.)
            } else {
                (42., -30.)
            };
            assert_eq!(run(true), expected);
            assert_eq!(run(false), expected, "{target:?}");
        }
    }

    #[test]
    fn pending_pan_waits_for_bounds_and_respects_space_and_reset() {
        let mut loupe = crate::loupe::Loupe::default();
        loupe.pan_input((20., 30.), false);
        assert_eq!(loupe.offset, (0., 0.));
        loupe.set_actual(false);
        loupe.pan_input((300., 40.), true);
        loupe.pan_input((70., 10.), true);
        assert_eq!(loupe.offset, (370., 50.));
        loupe.pending_cycles = 1;
        loupe.pan_input((1., 1.), true);
        assert_eq!(loupe.offset, (370., 50.));
        loupe.reset();
        loupe.pan_input((1., 1.), false);
        assert_eq!(loupe.offset, (0., 0.));

        let mut zoom = loupe.step(2., false, (0., 0.));
        loupe.pan_input((370., 50.), zoom);
        loupe.resolve_input(0.1, Some((8000, 6000)), &mut zoom);
        loupe.layer(None, (8000, 6000), zoom, (888., 656.), 1., 0.1);
        assert_eq!(loupe.offset, (356., 50.));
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
        assert_eq!(motion(&pixels(f32::NAN, 0., Moved), true), None);
        assert_eq!(motion(&pixels(1., f32::INFINITY, Moved), false), None);
    }
}
