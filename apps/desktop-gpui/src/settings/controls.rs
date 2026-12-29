//! Present Base controls inside preference rows. Base owns pointer, keyboard
//! and accessibility input. The slider state and settings stay with the viewer.
use super::Setting;
use crate::{shell::actions::Command, ui::theme::*};
use gpui::{
    App, ElementId, Entity, IntoElement, RenderOnce, Window, div, prelude::*, px, relative,
};
use gpui_kit::{
    base::{
        LogicalStyledExt, Progress, ProgressIndicator, ProgressTrack, Slider, SliderIndicator,
        SliderThumb, SliderTrack, Switch, SwitchThumb, SwitchTrack, Transition, spring, transition,
    },
    component::{ActiveTheme, ThemeStyled, slider::SliderState},
};

pub(super) fn preference_row<S: Styled>(row: S, density: Density) -> S {
    row.flex()
        .items_center()
        .w_full()
        .min_h(density.setting_row())
        .px(density.panel_spacing().sm)
        .gap(px(10.))
}

#[derive(IntoElement)]
pub(super) struct RangeField {
    state: Entity<SliderState>,
    label: &'static str,
}

pub(super) fn range_field(state: &Entity<SliderState>, label: &'static str) -> RangeField {
    RangeField {
        state: state.clone(),
        label,
    }
}

impl RenderOnce for RangeField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = &self.state;
        let focus = window
            .use_keyed_state(("preference-slider", state.entity_id()), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let theme = cx.theme();
        let position = relative(state.read(cx).percentage().end);
        // Leave the pointer target at control height. Only the painted rail is thin.
        let thumb = SliderThumb::new(state)
            .absolute()
            .inset_s(position, cx)
            .ms(px(-7.), cx)
            .top(px(-5.))
            .size(px(14.))
            .rounded_full()
            .border_1()
            .border_color(theme.slider_bar)
            .bg(theme.slider_thumb)
            .shadow_sm()
            .hover(|s| s.bg(theme.secondary_active))
            .active(|s| s.bg(theme.primary))
            .when(focus.is_focused(window), |s| s.focus_ring_style(window, cx))
            // The Base thumb stops the track press so it cannot move the value.
            .on_mouse_down(gpui::MouseButton::Left, {
                let focus = focus.clone();
                move |_, window, cx| focus.focus(window, cx)
            });
        Slider::new(state)
            .accessibility_label(self.label)
            .track_focus(&focus)
            .flex()
            .flex_1()
            .min_w(px(90.))
            .px(px(7.))
            .cursor_pointer()
            .child(
                SliderTrack::new(state)
                    .flex()
                    .items_center()
                    .w_full()
                    .h(px(CONTROL))
                    .child(
                        SliderIndicator::new(state)
                            .relative()
                            .w_full()
                            .h(px(4.))
                            .rounded_full()
                            .bg(theme.input)
                            .child(
                                div()
                                    .absolute()
                                    .h_full()
                                    .w(position)
                                    .inset_s(px(0.), cx)
                                    .rounded_full()
                                    .bg(theme.slider_bar),
                            )
                            .child(thumb),
                    ),
            )
    }
}

#[derive(IntoElement)]
pub(crate) struct SwitchRow {
    compact: bool,
    density: Density,
    id: &'static str,
    label: &'static str,
    checked: bool,
    setting: Setting,
}

pub(crate) fn switch_row(
    id: &'static str,
    label: &'static str,
    checked: bool,
    setting: Setting,
) -> SwitchRow {
    SwitchRow {
        compact: false,
        density: Density::Standard,
        id,
        label,
        checked,
        setting,
    }
}

impl SwitchRow {
    pub(super) fn density(mut self, density: Density) -> Self {
        self.density = density;
        self
    }

    pub(crate) fn compact(mut self) -> Self {
        self.compact = true;
        self
    }
}

impl RenderOnce for SwitchRow {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let focus = window
            .use_keyed_state(self.id, cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let offset = spring(
            (self.id, "thumb"),
            if self.checked { px(12.) } else { px(0.) },
            cx.theme().motion_tokens().spring_move,
            window,
            cx,
        );
        let theme = cx.theme();
        let track = SwitchTrack::new("track")
            .checked(self.checked)
            .flex_none()
            .relative()
            .w(px(28.))
            .h(px(16.))
            .rounded_full()
            .border_1()
            .border_color(theme.transparent)
            .when(
                focus.is_focused(window) && window.last_input_was_keyboard(),
                |s| s.focus_ring_style(window, cx),
            )
            .bg(if self.checked {
                theme.primary
            } else {
                theme.switch
            })
            .child(
                SwitchThumb::new(self.checked)
                    .absolute()
                    .inset_s(px(1.) + offset, cx)
                    .top(px(1.))
                    .size(px(12.))
                    .rounded_full()
                    .bg(if self.checked {
                        theme.primary_foreground
                    } else {
                        theme.switch_thumb
                    }),
            );
        Switch::new(self.id)
            .track_focus(&focus)
            .checked(self.checked)
            .accessibility_label(self.label)
            .map(|row| preference_row(row, self.density))
            .when(self.compact, |row| {
                row.min_h(px(34.))
                    .px(space().xxs)
                    .gap_1()
                    .text_size(CAPTION)
            })
            .rounded(theme.radius)
            .cursor_pointer()
            .hover(|s| s.bg(theme.group_box))
            .active(|s| s.bg(theme.input))
            .child(div().flex_1().min_w_0().child(self.label))
            .child(track)
            .on_change(move |_, _, window, cx| {
                window.dispatch_action(Box::new(Command::Settings(self.setting)), cx);
            })
    }
}

#[derive(IntoElement)]
pub(super) struct Meter {
    id: ElementId,
    label: &'static str,
    percent: f32,
}

pub(super) fn meter(id: impl Into<ElementId>, label: &'static str, used: u64, total: u64) -> Meter {
    Meter {
        id: id.into(),
        label,
        percent: 100. * used.min(total) as f32 / total.max(1) as f32,
    }
}

impl RenderOnce for Meter {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let motion = cx.theme().motion_tokens();
        let value = transition(
            (self.id.clone(), "indicator"),
            self.percent,
            Transition::new(motion.duration_normal).easing(motion.easing_move.clone()),
            window,
            cx,
        );
        let theme = cx.theme();
        Progress::new(self.id)
            .accessibility_label(self.label)
            .value(self.percent)
            .w_full()
            .h(px(6.))
            .child(
                ProgressTrack::new()
                    .size_full()
                    .rounded_full()
                    .bg(theme.border)
                    .child(
                        ProgressIndicator::new()
                            .h_full()
                            .w(relative(value / 100.))
                            .rounded_full()
                            .bg(theme.progress_bar),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_stays_inside_the_track_even_when_the_budget_changes() {
        for (used, total, expected) in [(0, 0, 0.), (0, 4, 0.), (1, 4, 25.), (8, 4, 100.)] {
            let bar = meter("usage", "Usage", used, total);
            assert!((bar.percent - expected).abs() < f32::EPSILON);
        }
    }
}
