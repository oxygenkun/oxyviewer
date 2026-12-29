//! The Base slider uses milliseconds, including during a drag. Keep the
//! pointer target taller than the painted rail without shifting its endpoints.
use super::{Player, clock};
use crate::ui::theme::space;
use gpui::{Context, Window, div, prelude::*, px, relative};
use gpui_kit::{
    base::{LogicalStyledExt, Slider, SliderIndicator, SliderThumb, SliderTrack},
    component::{ActiveTheme, ThemeStyled},
};

pub(super) fn target_ms(value: f32, duration_ms: u64) -> u64 {
    (value as u64).min(duration_ms.saturating_sub(1))
}

pub(super) fn time_label(ms: u64, seeking: bool) -> String {
    if seeking {
        format!("{}.{:03}", clock(ms), ms % 1000)
    } else {
        clock(ms)
    }
}

impl Player {
    pub(super) fn seek_bar(&self, enabled: bool, window: &Window, cx: &Context<Self>) -> Slider {
        let state = &self.timeline;
        let position = relative(state.read(cx).percentage().end);
        let theme = cx.theme();
        let focus = &self.timeline_focus;
        let thumb = SliderThumb::new(state)
            .disabled(!enabled)
            .absolute()
            .inset_s(position, cx)
            .ms(px(-2.), cx)
            .top(px(-5.))
            .w(px(4.))
            .h(px(12.))
            .rounded_full()
            .bg(theme.primary)
            .when(enabled, |t| {
                t.hover(|s| s.bg(theme.foreground))
                    .when(
                        focus.is_focused(window) && window.last_input_was_keyboard(),
                        |s| s.focus_ring_style(window, cx),
                    )
                    .on_mouse_down(gpui::MouseButton::Left, {
                        let focus = focus.clone();
                        move |_, window, cx| focus.focus(window, cx)
                    })
            });
        Slider::new(state)
            .accessibility_label(self.layout.text("Seek"))
            .disabled(!enabled)
            .when(enabled || focus.is_focused(window), |s| {
                s.track_focus(&focus.clone().tab_stop(enabled))
            })
            .w_full()
            .px(space().xxs)
            .when(enabled, Styled::cursor_pointer)
            .when(!enabled, |s| s.opacity(0.5))
            .child(
                SliderTrack::new(state)
                    .disabled(!enabled)
                    .flex()
                    .items_center()
                    .w_full()
                    .h(px(22.))
                    .child(
                        SliderIndicator::new(state)
                            .relative()
                            .w_full()
                            .h(px(2.))
                            .rounded_full()
                            .bg(theme.foreground.opacity(0.22))
                            .child(
                                div()
                                    .absolute()
                                    .inset_s(px(0.), cx)
                                    .h_full()
                                    .w(position)
                                    .bg(theme.primary),
                            )
                            .child(thumb),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seek_preview_and_release_keep_subsecond_targets_on_long_clips() {
        let duration = 7_200_000;
        let target = target_ms(3_601_007., duration);
        assert_eq!(target, 3_601_007);
        assert_eq!(time_label(target, true), "1:00:01.007");
        assert_eq!(time_label(target, false), "1:00:01");
        assert_eq!(target_ms(duration as f32, duration), duration - 1);
        assert_eq!(target_ms(0., 0), 0);
    }
}
