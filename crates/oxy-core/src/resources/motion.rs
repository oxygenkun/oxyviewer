//! Read scroll speed in viewport units. Only a displacement can change the
//! direction or extend the lifetime of a prediction.
use std::time::{Duration, Instant};

pub const IDLE_MS: u64 = 150;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Speed {
    Slow,
    Fast,
    Jump,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    speed: Speed,
    screens: u32,
    enter: u32,
    sustain: u32,
}

// First match wins. Keep the same ordered rules in the generated WebView
// contract so a scroll event never needs a round trip to Core.
pub const RULES: [Rule; 3] = [
    Rule {
        speed: Speed::Jump,
        screens: 4,
        enter: 0,
        sustain: 0,
    },
    Rule {
        speed: Speed::Fast,
        screens: 0,
        enter: 12,
        sustain: 7,
    },
    Rule {
        speed: Speed::Slow,
        screens: 0,
        enter: 0,
        sustain: 0,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Movement {
    pub backward: bool,
    pub speed: Speed,
}

#[derive(Default)]
pub struct ScrollMotion {
    sample: Option<(f32, f32, Instant)>,
    movement: Option<Movement>,
}

impl ScrollMotion {
    pub fn observe(&mut self, offset: f32, extent: f32, now: Instant) {
        if !offset.is_finite() || !extent.is_finite() || extent <= 0.0 {
            *self = Self::default();
            return;
        }
        let sample = Some((offset, extent, now));
        let Some((previous, _, then)) = self.sample.filter(|&(_, size, _)| size == extent) else {
            self.sample = sample;
            self.movement = None;
            return;
        };
        if previous == offset {
            return;
        }
        let backward = offset < previous;
        let sustain = self
            .current(now)
            .is_some_and(|m| m.backward == backward && m.speed == Speed::Fast);
        let screens = (offset - previous).abs() / extent;
        let seconds = now.saturating_duration_since(then).as_secs_f32();
        self.movement = RULES
            .iter()
            .find(|rule| {
                let rate = if sustain { rule.sustain } else { rule.enter };
                screens >= rule.screens as f32 && screens >= rate as f32 * seconds
            })
            .map(|rule| Movement {
                backward,
                speed: rule.speed,
            });
        self.sample = sample;
    }

    pub fn current(&self, now: Instant) -> Option<Movement> {
        let (movement, deadline) = self.prediction()?;
        (now < deadline).then_some(movement)
    }

    pub(super) fn prediction(&self) -> Option<(Movement, Instant)> {
        let (_, _, then) = self.sample?;
        Some((self.movement?, then + Duration::from_millis(IDLE_MS)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sustained_steps_are_not_jumps_and_reversal_starts_a_new_prediction() {
        let start = Instant::now();
        let mut motion = ScrollMotion::default();
        for (ms, offset, expected) in [
            (0, 0., None),
            (20, 226., Some((false, Speed::Fast))),
            (40, 242., Some((false, Speed::Fast))),
            (60, 230., Some((true, Speed::Slow))),
            (80, 214., Some((true, Speed::Slow))),
            (100, 180., Some((true, Speed::Fast))),
            (120, 170., Some((true, Speed::Slow))),
            (500, 570., Some((false, Speed::Jump))),
            (510, 570., Some((false, Speed::Jump))),
            (650, 570., None),
        ] {
            let now = start + Duration::from_millis(ms);
            motion.observe(offset, 100., now);
            assert_eq!(
                motion.current(now).map(|m| (m.backward, m.speed)),
                expected,
                "{ms}"
            );
        }
    }

    #[test]
    fn resize_and_invalid_geometry_discard_the_old_axis() {
        let now = Instant::now();
        let mut motion = ScrollMotion::default();
        motion.observe(0., 500., now);
        motion.observe(4000., 600., now);
        assert_eq!(motion.current(now), None);
        motion.observe(0., 600., now);
        assert_eq!(motion.current(now).unwrap().speed, Speed::Jump);
        motion.observe(0., 0., now);
        motion.observe(4000., 600., now);
        assert_eq!(motion.current(now), None);
    }
}
