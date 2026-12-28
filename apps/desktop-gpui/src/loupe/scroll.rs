//! Route Loupe scroll input independently of the photo being loaded.
use crate::{Viewer, shell::actions::Command};
use gpui::{
    Context, Div, MouseButton, NavigationDirection, ScrollEvent, ScrollSource, TouchPhase,
    prelude::*, px,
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

impl Viewer {
    pub(super) fn loupe_scroll_events(
        &self,
        canvas: Div,
        dimensions: Option<(f32, f32)>,
        cx: &Context<Self>,
    ) -> Div {
        canvas
            .on_pinch(cx.listener(|view, e: &gpui::PinchEvent, window, cx| {
                let factor = (1. + e.delta).powf(f32::from(view.layout.sensitivity) / 100.);
                view.zoom_at(factor, e.position, window);
                cx.notify();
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
                        if let Some(dims) = dimensions {
                            view.loupe.pan(x, y, dims);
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
