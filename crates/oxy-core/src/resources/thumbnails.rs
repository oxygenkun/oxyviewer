//! Per-view scheduling over stable photo indices. The host owns the display
//! order and retained images. Only outstanding paths and displaced indices are retained here.
use super::{
    motion::{Movement, ScrollMotion, Speed},
    neighbors::MemoryPressure,
    service::ResourceService,
    types::SchedulePlacement,
};
use oxy_media::types::{AssetKind, PreviewPriority, RenderLevel};
use std::{
    collections::{BTreeSet, HashMap},
    ops::Range,
    path::PathBuf,
    time::Instant,
};

/// Request slots shared by the grid and filmstrip, including retiring reads.
pub const THUMBNAIL_SLOTS: usize = 4;
const SCOPE: &str = "selected-thumbnail";
const VIEWPORT: &str = "gpui-thumbnail-viewport";

struct Pending {
    path: PathBuf,
    id: String,
    fallback: PreviewPriority,
    priority: PreviewPriority,
}

impl Pending {
    fn release_override(&self, service: &ResourceService) {
        if self.priority != self.fallback {
            service.release_schedule(VIEWPORT, 0, self.path.clone(), RenderLevel::Thumbnail);
        }
    }
}

#[derive(Default)]
enum Warmup {
    #[default]
    Open,
    Paused {
        waiting: bool,
    },
    Recovering(usize),
}

#[derive(Default)]
pub struct ThumbnailSchedule {
    pub grid_motion: ScrollMotion,
    warmup: Warmup,
    pending: HashMap<usize, Pending>,
    selected: Option<(usize, PathBuf)>,
    retiring: Option<usize>,
    warm: usize,
    preferred: usize,
    retries: BTreeSet<usize>,
}

impl ThumbnailSchedule {
    /// A normal signal needs to wake the view only if it stalled here.
    /// Preserve the pause across changes of folder and pressure severity.
    pub fn memory_pressure(&mut self, level: MemoryPressure) -> bool {
        if level != MemoryPressure::Normal {
            if !matches!(self.warmup, Warmup::Paused { .. }) {
                self.warmup = Warmup::Paused { waiting: false };
            }
        } else if let Warmup::Paused { waiting } = self.warmup {
            self.warmup = Warmup::Recovering(1);
            return waiting;
        }
        false
    }

    pub fn clear(&mut self, service: &ResourceService) {
        if let Warmup::Paused { waiting } = &mut self.warmup {
            *waiting = false;
        }
        self.grid_motion = ScrollMotion::default();
        self.release(service);
        for (_, request) in self.pending.drain() {
            request.release_override(service);
            service.cancel_preview(request.path, RenderLevel::Thumbnail, &request.id);
        }
        self.retiring = None;
        self.warm = 0;
        self.preferred = 0;
        self.retries.clear();
    }

    fn release(&mut self, service: &ResourceService) {
        if let Some((_, path)) = self.selected.take() {
            service.release_schedule(SCOPE, 0, path, RenderLevel::Thumbnail);
        }
    }

    /// Pass None for a cleared selection or an already retained thumbnail.
    /// Return the index to start immediately, before the next viewport update.
    pub fn select(
        &mut self,
        service: &ResourceService,
        target: Option<(usize, PathBuf)>,
        visible: &[usize],
    ) -> Option<usize> {
        if self.selected != target {
            self.release(service);
            let (index, path) = target?;
            service.upsert_schedule(
                SCOPE.into(),
                0,
                path.clone(),
                RenderLevel::Thumbnail,
                PreviewPriority::Loupe,
                SchedulePlacement::Front,
            );
            self.selected = Some((index, path));
        }
        let index = self.selected.as_ref()?.0;
        if self.pending.contains_key(&index) {
            return None;
        }
        if self.pending.len() < THUMBNAIL_SLOTS {
            return Some(index);
        }
        // A cancelled worker still counts until its blocking call returns.
        if self.retiring.is_none()
            && let Some((&old, request)) = self
                .pending
                .iter()
                .max_by_key(|(i, _)| (visible.binary_search(i).is_err(), i.abs_diff(index)))
        {
            self.retiring = Some(old);
            service.cancel_preview(request.path.clone(), RenderLevel::Thumbnail, &request.id);
        }
        None
    }

    pub fn started(&mut self, index: usize, path: PathBuf, id: String, priority: PreviewPriority) {
        debug_assert!(self.pending.len() < THUMBNAIL_SLOTS && !self.pending.contains_key(&index));
        self.pending.insert(
            index,
            Pending {
                path,
                id,
                fallback: priority,
                priority,
            },
        );
    }

    /// Slots may still be waiting for admission or queued when a new viewport
    /// arrives. Only override changed tiers. The independent selection scope
    /// keeps Loupe priority and the queue never restarts active work.
    pub fn reprioritize(
        &mut self,
        service: &ResourceService,
        order: &[usize],
        visible: Range<usize>,
        margin: usize,
    ) {
        self.reprioritize_at(service, order, visible, margin, Instant::now());
    }

    fn reprioritize_at(
        &mut self,
        service: &ResourceService,
        order: &[usize],
        visible: Range<usize>,
        margin: usize,
        now: Instant,
    ) {
        let visible = visible.start.min(order.len())..visible.end.min(order.len());
        let nearby = neighborhood(&visible, margin, self.grid_motion.current(now));
        let mut changed = false;
        for (&index, request) in &mut self.pending {
            if self.retiring == Some(index) {
                continue;
            }
            let priority = match order.binary_search(&index) {
                Ok(pos) if visible.contains(&pos) => PreviewPriority::Visible,
                Ok(pos) if nearby.contains(&pos) => PreviewPriority::Nearby,
                _ => PreviewPriority::Preload,
            };
            changed |= request.priority != priority;
            request.priority = priority;
        }
        if changed {
            let overrides = self
                .pending
                .values()
                .filter(|p| p.priority != p.fallback)
                .map(|p| (p.path.clone(), p.priority));
            service
                .queue
                .replace_thumbnail_priorities(VIEWPORT, overrides);
        }
    }

    /// Only slow motion extends the leading margin. If all those requests
    /// finish before the deadline, no idle wakeup is needed.
    pub fn prediction_deadline(
        &self,
        order: &[usize],
        visible: Range<usize>,
        margin: usize,
    ) -> Option<Instant> {
        let (movement, deadline) = self.grid_motion.prediction()?;
        if movement.speed != Speed::Slow || visible.len() <= margin {
            return None;
        }
        let idle = neighborhood(&visible, margin, None);
        self.pending
            .iter()
            .any(|(&index, request)| {
                self.retiring != Some(index)
                    && request.priority == PreviewPriority::Nearby
                    && order
                        .binary_search(&index)
                        .is_ok_and(|pos| !idle.contains(&pos))
            })
            .then_some(deadline)
    }

    /// A cancellation that lost the race with a successful read can still
    /// populate the view. A displaced failure must remain eligible for retry.
    pub fn finish(&mut self, service: &ResourceService, index: usize, success: bool) -> bool {
        if let Some(request) = self.pending.remove(&index) {
            request.release_override(service);
            // Restore one slot per completed warm read, never per draw.
            if request.fallback == PreviewPriority::Preload
                && self.retiring != Some(index)
                && let Warmup::Recovering(limit) = self.warmup
            {
                self.warmup = if limit + 1 < THUMBNAIL_SLOTS {
                    Warmup::Recovering(limit + 1)
                } else {
                    Warmup::Open
                };
            }
        }
        if self.retiring == Some(index) {
            self.retiring = None;
            if !success {
                // Remember only holes behind the cursor. Rewinding for one
                // slow file would recheck the entire warmed prefix on the UI thread.
                if index < self.warm.max(self.preferred) {
                    self.retries.insert(index);
                }
                return false;
            }
        }
        if self.selected.as_ref().is_some_and(|(i, _)| *i == index) {
            self.release(service);
        }
        true
    }

    /// Reconsider membership after a filter edit. Appending a page of stable
    /// indices never needs to revisit the existing prefix.
    pub fn matches_changed(&mut self, first: usize) {
        self.preferred = self.preferred.min(first);
    }

    /// New distant reads can occupy the decoder or conversion budget even
    /// before the first base arrives. A zero prefix keeps selection, visible and
    /// nearby work eligible without consuming a filter, retry or warm cursor.
    pub fn warm_prefix(
        loaded: usize,
        waiting_for: Option<AssetKind>,
        waiting_for_zoom_tile: bool,
    ) -> usize {
        if waiting_for_zoom_tile && matches!(waiting_for, Some(AssetKind::Jpeg | AssetKind::Tiff)) {
            0
        } else {
            loaded
        }
    }

    /// Leave capacity for a missing viewport page or the JPEG loupe's
    /// first frame and zoom detail. Admit at most one background reader
    /// and always let a new selection take a free slot.
    pub fn defer_background(&self, waiting_for: Option<AssetKind>, missing_page: bool) -> bool {
        (missing_page || waiting_for == Some(AssetKind::Jpeg))
            && !self.pending.is_empty()
            && self
                .selected
                .as_ref()
                .is_none_or(|(index, _)| self.pending.contains_key(index))
    }

    pub fn next(
        &mut self,
        order: &[usize],
        visible: Range<usize>,
        margin: usize,
        len: usize,
        matches: Option<&[usize]>,
        retained: impl Fn(usize) -> bool,
    ) -> Option<(usize, PreviewPriority)> {
        if self.pending.len() >= THUMBNAIL_SLOTS {
            return None;
        }
        let missing = |i: &usize| !retained(*i) && !self.pending.contains_key(i);
        // The selection scope raises this to Loupe. Use Visible as fallback
        // so changing selection also demotes a queued request.
        let start = visible.start.min(order.len());
        let end = visible.end.min(order.len());
        if let Some(index) = self
            .selected
            .iter()
            .map(|(i, _)| *i)
            .chain(order[start..end].iter().copied())
            .find(missing)
        {
            return Some((index, PreviewPriority::Visible));
        }
        if start < end
            && let Some(index) = nearby(
                order,
                start..end,
                margin,
                self.grid_motion.current(Instant::now()),
                missing,
            )
        {
            return Some((index, PreviewPriority::Nearby));
        }
        // Hold only distant reads. No filter, retry or sequential cursor
        // advances while the OS is asking us to reduce speculative work.
        match &mut self.warmup {
            Warmup::Paused { waiting } => {
                *waiting |= self.warm < len || self.retries.first().is_some_and(|&i| i < len);
                return None;
            }
            Warmup::Recovering(limit) if self.pending.len() >= *limit => return None,
            _ => {}
        }
        // The matching list includes collapsed burst members. A far page
        // may be visible before its intervening pages have arrived. Do not
        // let speculative reads cross that gap or skip a later insertion.
        if let Some(indices) = matches {
            let from = self.preferred.max(self.warm);
            if from < len {
                let pos = indices.partition_point(|&i| i < from);
                for &i in indices[pos..].iter().take_while(|&&i| i < len) {
                    self.preferred = i + 1;
                    if i == self.warm {
                        self.warm += 1;
                    }
                    if missing(&i) {
                        return Some((i, PreviewPriority::Preload));
                    }
                }
                self.preferred = len;
            }
        }
        while let Some(&i) = self.retries.first()
            && i < len
        {
            self.retries.pop_first();
            if missing(&i) {
                return Some((i, PreviewPriority::Preload));
            }
        }
        while self.warm < len {
            let i = self.warm;
            self.warm += 1;
            if missing(&i) {
                return Some((i, PreviewPriority::Preload));
            }
        }
        None
    }
}

// Predict only within the displayed order. The opposite side keeps the
// normal margin so a reversal doesn't displace a visible request.
fn neighborhood(visible: &Range<usize>, margin: usize, movement: Option<Movement>) -> Range<usize> {
    if visible.is_empty() {
        return visible.clone();
    }
    let ahead = match movement {
        Some(m) if m.speed == Speed::Slow => visible.len().max(margin),
        _ => margin,
    };
    let (before, after) = if movement.is_some_and(|m| m.backward) {
        (ahead, margin)
    } else {
        (margin, ahead)
    };
    visible.start.saturating_sub(before)..visible.end.saturating_add(after)
}

fn nearby(
    order: &[usize],
    visible: Range<usize>,
    margin: usize,
    movement: Option<Movement>,
    missing: impl Fn(&usize) -> bool,
) -> Option<usize> {
    let range = neighborhood(&visible, margin, movement);
    let before = || {
        order[range.start..visible.start]
            .iter()
            .rev()
            .copied()
            .find(&missing)
    };
    let after = || {
        order[visible.end..range.end.min(order.len())]
            .iter()
            .copied()
            .find(&missing)
    };
    if movement.is_some_and(|m| m.backward) {
        before().or_else(after)
    } else {
        after().or_else(before)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AppPaths, OxyApp};
    use std::time::Duration;

    fn with_service(test: impl FnOnce(&ResourceService)) {
        let dir = tempfile::tempdir().unwrap();
        let (app, _) = OxyApp::open(AppPaths::from_roots(
            dir.path().join("data"),
            dir.path().join("cache"),
        ))
        .unwrap();
        test(&app.resource_service);
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    fn target(i: usize) -> (usize, PathBuf) {
        (i, format!("{i}.HIF").into())
    }

    #[test]
    fn full_thumbnail_slots_follow_the_viewport_and_release_overrides() {
        use PreviewPriority::{Nearby, Preload, Visible};
        with_service(|service| {
            let mut schedule = ThumbnailSchedule::default();
            let order: Vec<_> = (0..40).collect();
            let slots = [20, 21, 24, 25];
            let original = [Visible, Visible, Nearby, Nearby];
            let priorities = |s: &ThumbnailSchedule| slots.map(|i| s.pending[&i].priority);
            let release = |scope: &str, i| {
                service.release_schedule(scope, 0, target(i).1, RenderLevel::Thumbnail)
            };
            for (i, priority) in slots.into_iter().zip(original) {
                schedule.started(i, target(i).1, i.to_string(), priority);
            }
            assert_eq!(schedule.next(&order, 24..28, 4, 40, None, |_| false), None);
            schedule.reprioritize(service, &order, 24..28, 4);
            assert_eq!(priorities(&schedule), [Nearby, Nearby, Visible, Visible]);
            schedule.reprioritize(service, &order, 20..24, 4);
            assert_eq!(priorities(&schedule), original);
            assert!(slots.into_iter().all(|i| !release(VIEWPORT, i)));

            assert_eq!(
                schedule.select(service, Some(target(20)), &order[20..24]),
                None
            );
            // A hidden viewport relinquishes visibility but not the selected
            // thumbnail. The two scopes have independent lifetimes.
            schedule.reprioritize(service, &order, 0..0, 4);
            assert_eq!(priorities(&schedule), [Preload; 4]);
            assert!(release(SCOPE, 20));
            assert!(schedule.finish(service, 20, true));
            assert!(!release(VIEWPORT, 20));
            assert!(release(VIEWPORT, 21));
            // No second update for an unchanged viewport.
            schedule.reprioritize(service, &order, 0..0, 4);
            assert!(!release(VIEWPORT, 21));
            schedule.clear(service);
            assert!(slots.into_iter().all(|i| !release(VIEWPORT, i)));
        });
    }

    #[test]
    fn queued_thumbnails_follow_motion_and_filter_changes() {
        use PreviewPriority::{Nearby, Preload, Visible};
        with_service(|service| {
            let mut schedule = ThumbnailSchedule::default();
            let order: Vec<_> = (0..40).map(|i| i * 2).collect();
            let slots = [12, 24, 25, 34];
            for i in slots {
                schedule.started(i, target(i).1, i.to_string(), Preload);
            }
            let mut update = |offset, time| {
                schedule.grid_motion.observe(offset, 400., time);
                schedule.reprioritize(service, &order, 10..14, 2);
                slots.map(|i| schedule.pending[&i].priority)
            };
            let now = Instant::now();
            assert_eq!(update(0., now), [Preload, Visible, Preload, Preload]);
            assert_eq!(
                update(200., now + Duration::from_millis(100)),
                [Preload, Visible, Preload, Nearby]
            );
            assert_eq!(
                update(0., now + Duration::from_millis(200)),
                [Nearby, Visible, Preload, Preload]
            );
            schedule.grid_motion = ScrollMotion::default();
            schedule.reprioritize(service, &[12, 25, 34], 0..3, 2);
            assert_eq!(
                slots.map(|i| schedule.pending[&i].priority),
                [Visible, Preload, Visible, Visible]
            );
            schedule.clear(service);
        });
    }

    #[test]
    fn slow_prediction_expires_without_another_scroll_or_completion() {
        use PreviewPriority::{Nearby, Preload, Visible};
        with_service(|service| {
            let mut schedule = ThumbnailSchedule::default();
            let order: Vec<_> = (0..40).collect();
            for i in [7, 10, 14, 17] {
                schedule.started(i, target(i).1, i.to_string(), Preload);
            }
            let deadline = |s: &ThumbnailSchedule| s.prediction_deadline(&order, 10..14, 2);
            let positions = |s: &ThumbnailSchedule| [7, 10, 14, 17].map(|i| s.pending[&i].priority);
            let start = Instant::now();
            let step = Duration::from_millis(50);
            let idle = Duration::from_millis(crate::resources::motion::IDLE_MS);
            schedule.grid_motion.observe(0., 400., start);
            schedule.grid_motion.observe(40., 400., start + step);
            let first = start + step + idle;
            schedule.reprioritize_at(service, &order, 10..14, 2, start + step);
            assert_eq!(positions(&schedule), [Preload, Visible, Nearby, Nearby]);
            assert_eq!(deadline(&schedule), Some(first));
            // Reverse before the first wakeup. The old deadline must not
            // expire the new direction or be extended by a stationary draw.
            schedule.grid_motion.observe(20., 400., start + step * 2);
            schedule.grid_motion.observe(20., 400., first);
            schedule.reprioritize_at(service, &order, 10..14, 2, first);
            assert_eq!(positions(&schedule), [Nearby, Visible, Nearby, Preload]);
            assert_eq!(deadline(&schedule), Some(first + step));
            schedule.reprioritize_at(service, &order, 10..14, 2, first + step);
            assert_eq!(positions(&schedule), [Preload, Visible, Nearby, Preload]);
            assert_eq!(deadline(&schedule), None);
            schedule.grid_motion.observe(40., 400., first + step * 2);
            schedule.reprioritize_at(service, &order, 10..14, 2, first + step * 2);
            assert!(deadline(&schedule).is_some());
            assert!(schedule.finish(service, 17, true));
            assert_eq!(deadline(&schedule), None);
            schedule.clear(service);
        });
    }

    #[test]
    fn reversing_fills_all_four_slots_on_the_new_leading_side() {
        let order: Vec<_> = (0..60).collect();
        let batch = |movement| {
            let mut started = Vec::new();
            for _ in 0..THUMBNAIL_SLOTS {
                let next = nearby(&order, 20..32, 4, movement, |i| !started.contains(i)).unwrap();
                started.push(next);
            }
            started
        };
        assert_eq!(batch(None), [32, 33, 34, 35]);
        for speed in [Speed::Slow, Speed::Fast, Speed::Jump] {
            assert_eq!(
                batch(Some(Movement {
                    backward: true,
                    speed
                })),
                [19, 18, 17, 16]
            );
        }
    }

    #[test]
    fn only_slow_motion_looks_a_screen_ahead_in_display_order() {
        let order: Vec<_> = (0..100_000).map(|i| i * 2).collect();
        for backward in [false, true] {
            let target = order[if backward { 49_988 } else { 50_023 }];
            for speed in [Speed::Slow, Speed::Fast, Speed::Jump] {
                let checks = std::cell::Cell::new(0);
                let found = nearby(
                    &order,
                    50_000..50_012,
                    4,
                    Some(Movement { backward, speed }),
                    |&i| {
                        checks.set(checks.get() + 1);
                        i == target
                    },
                );
                if speed == Speed::Slow {
                    assert_eq!(found, Some(target));
                    assert_eq!(checks.get(), 12);
                } else {
                    assert_eq!(found, None);
                    assert_eq!(checks.get(), 8);
                }
            }
        }
    }

    #[test]
    fn missing_page_leaves_room_for_the_target_and_resumes_the_warm_cursor() {
        with_service(|service| {
            let mut schedule = ThumbnailSchedule::default();
            let order = [0, 1, 2, 90_000, 90_001, 90_002];
            assert!(!schedule.defer_background(None, true));
            assert_eq!(
                schedule.next(&order[..3], 3..3, 1, 3, None, |_| false),
                Some((0, PreviewPriority::Preload))
            );
            schedule.started(0, target(0).1, "warm".into(), PreviewPriority::Preload);
            assert!(schedule.defer_background(None, true));
            assert_eq!(schedule.select(service, Some(target(2)), &[]), Some(2));
            assert!(!schedule.defer_background(None, true));
            schedule.started(2, target(2).1, "selection".into(), PreviewPriority::Visible);
            assert!(schedule.defer_background(None, true));
            assert!(!schedule.defer_background(None, false));
            for index in 90_000..90_002 {
                assert_eq!(
                    schedule.next(&order, 3..6, 1, 3, None, |_| false),
                    Some((index, PreviewPriority::Visible))
                );
                schedule.started(
                    index,
                    target(index).1,
                    index.to_string(),
                    PreviewPriority::Visible,
                );
            }
            assert_eq!(schedule.next(&order, 3..6, 1, 3, None, |_| false), None);
            assert!(schedule.finish(service, 0, true));
            assert_eq!(
                schedule.next(&order, 3..6, 1, 3, None, |i| i >= 90_000),
                Some((1, PreviewPriority::Preload))
            );
            schedule.clear(service);
        });
    }

    #[test]
    fn memory_pressure_preserves_order_and_recovers_per_completed_read() {
        use super::MemoryPressure::{Critical, Normal, Warning};
        use PreviewPriority::{Nearby, Preload, Visible};
        with_service(|service| {
            let order = [0, 1, 2, 3, 4, 5, 6, 7, 8];
            let mut schedule = ThumbnailSchedule {
                warm: 1,
                preferred: 2,
                retries: BTreeSet::from([0]),
                ..Default::default()
            };
            assert!(!schedule.memory_pressure(Warning));
            // Keep the two missing viewport reads eligible, without
            // consuming a filtered match, a displaced read or a hole.
            for (missing, expected) in [(7, Some(Visible)), (6, Some(Nearby)), (5, None), (0, None)]
            {
                assert_eq!(
                    schedule.next(&order, 7..8, 1, 9, Some(&[5]), |i| i != missing),
                    expected.map(|priority| (missing, priority))
                );
            }
            assert!(!schedule.memory_pressure(Critical));
            assert_eq!((schedule.warm, schedule.preferred), (1, 2));
            assert!(schedule.retries.contains(&0));
            assert!(schedule.memory_pressure(Normal));
            let next = |queue: &mut ThumbnailSchedule| {
                queue.next(&order, 7..8, 1, 9, Some(&[5]), |i| i >= 6)
            };
            let start = |queue: &mut ThumbnailSchedule, i: usize| {
                assert_eq!(next(queue), Some((i, Preload)));
                queue.started(i, target(i).1, i.to_string(), Preload);
            };
            start(&mut schedule, 5);
            assert!(!schedule.memory_pressure(Normal));
            assert_eq!(next(&mut schedule), None);
            assert_eq!(schedule.select(service, Some(target(8)), &[]), Some(8));
            assert!(schedule.finish(service, 5, true));
            schedule.select(service, None, &[]);
            start(&mut schedule, 0);
            start(&mut schedule, 1);
            assert_eq!(next(&mut schedule), None);
            assert!(schedule.finish(service, 0, true));
            start(&mut schedule, 2);
            start(&mut schedule, 3);
            assert_eq!(next(&mut schedule), None);
            assert!(schedule.finish(service, 1, true));
            assert!(matches!(schedule.warmup, Warmup::Open));
            schedule.clear(service);
        });
    }

    #[test]
    fn filmstrip_holds_only_distant_reads_between_base_and_first_detail() {
        for kind in [AssetKind::Jpeg, AssetKind::Tiff] {
            check_first_detail(kind);
        }
    }

    fn check_first_detail(kind: AssetKind) {
        use PreviewPriority::{Nearby, Preload, Visible};
        let order = [0, 1, 2, 3, 4, 5, 6];
        let held = ThumbnailSchedule::warm_prefix(order.len(), Some(kind), true);
        let mut schedule = ThumbnailSchedule {
            warm: 1,
            preferred: 2,
            retries: BTreeSet::from([0]),
            ..Default::default()
        };
        let matches = Some(&order[2..]);
        for (missing, expected) in [(5, Some(Visible)), (4, Some(Nearby)), (2, None), (0, None)] {
            assert_eq!(
                schedule.next(&order, 5..6, 1, held, matches, |i| i != missing),
                expected.map(|priority| (missing, priority))
            );
        }
        assert_eq!((schedule.warm, schedule.preferred), (1, 2));
        assert!(schedule.retries.contains(&0));
        // The first visible tile, a return to Fit or a different format
        // restores the previous prefix.
        let loaded = order.len();
        assert_eq!(
            ThumbnailSchedule::warm_prefix(loaded, Some(kind), false),
            loaded
        );
        assert_eq!(ThumbnailSchedule::warm_prefix(loaded, None, true), loaded);
        assert_eq!(
            ThumbnailSchedule::warm_prefix(loaded, Some(AssetKind::Heif), true),
            loaded
        );
        for expected in [2, 0, 1] {
            assert_eq!(
                schedule.next(&order, 5..6, 1, loaded, matches, |i| i > 2),
                Some((expected, Preload))
            );
        }
    }

    #[test]
    fn filmstrip_can_keep_warming_under_pressure_without_blocking_selection() {
        with_service(|service| {
            let mut schedule = ThumbnailSchedule::default();
            assert!(!schedule.defer_background(Some(AssetKind::Jpeg), false));
            for i in 0..4 {
                schedule.started(i, target(i).1, i.to_string(), PreviewPriority::Preload);
                assert!(schedule.defer_background(Some(AssetKind::Jpeg), false));
            }
            assert!(!schedule.defer_background(None, false));
            assert!(!schedule.defer_background(Some(AssetKind::Heif), false));
            assert_eq!(schedule.select(service, Some(target(1)), &[]), None);
            assert!(schedule.defer_background(Some(AssetKind::Jpeg), false));
            assert_eq!(schedule.select(service, Some(target(4)), &[]), None);
            assert!(!schedule.defer_background(Some(AssetKind::Jpeg), false));
            assert!(!schedule.finish(service, 0, false));
            let (i, _) = schedule.next(&[1, 2], 0..2, 1, 5, None, |_| false).unwrap();
            assert_eq!(i, 4);
            schedule.started(i, target(i).1, "new".into(), PreviewPriority::Visible);
            for i in [4, 3, 2, 1] {
                assert!(schedule.defer_background(Some(AssetKind::Jpeg), false));
                assert!(schedule.finish(service, i, i != 4));
            }
            assert!(!schedule.defer_background(Some(AssetKind::Jpeg), false));
            schedule.clear(service);
        });
    }

    #[test]
    fn rapid_selection_uses_the_next_slot_before_the_viewport_catches_up() {
        with_service(|service| {
            let visible = [2, 3, 5];
            let mut schedule = ThumbnailSchedule::default();
            for i in [2, 3, 5, 8] {
                schedule.started(i, target(i).1, i.to_string(), PreviewPriority::Visible);
            }
            // Promote an existing observer without cancelling another.
            assert_eq!(schedule.select(service, Some(target(2)), &visible), None);
            assert_eq!(schedule.retiring, None);
            for i in [11, 10] {
                assert_eq!(schedule.select(service, Some(target(i)), &visible), None);
                assert_eq!(schedule.retiring, Some(8));
                assert_eq!(schedule.next(&visible, 0..3, 1, 12, None, |_| false), None);
            }
            assert!(!schedule.finish(service, 8, false));
            assert_eq!(
                schedule.next(&visible, 0..3, 1, 12, None, |_| false),
                Some((10, PreviewPriority::Visible))
            );
            schedule.started(10, target(10).1, "latest".into(), PreviewPriority::Visible);
            assert!(schedule.finish(service, 10, true));
            assert!(schedule.selected.is_none());
            schedule.clear(service);
            assert!(schedule.pending.is_empty());
        });
    }

    #[test]
    fn filtered_warmth_follows_new_matches_before_excluded_photos_without_crossing_holes() {
        let mut schedule = ThumbnailSchedule::default();
        let retained = std::cell::RefCell::new(BTreeSet::new());
        let next = |schedule: &mut ThumbnailSchedule, len, matches: &[usize]| {
            let (index, priority) = schedule
                .next(&[], 0..0, 0, len, Some(matches), |i| {
                    retained.borrow().contains(&i)
                })
                .unwrap();
            assert_eq!(priority, PreviewPriority::Preload);
            assert!(retained.borrow_mut().insert(index));
            index
        };
        assert_eq!(next(&mut schedule, 5, &[3, 9]), 3);
        assert_eq!(next(&mut schedule, 5, &[3, 9]), 0);
        // Replace one match with another behind the preferred cursor.
        schedule.matches_changed(2);
        assert_eq!(next(&mut schedule, 5, &[2, 9]), 2);
        assert_eq!(next(&mut schedule, 10, &[2, 6, 9]), 6);
        assert_eq!(next(&mut schedule, 10, &[2, 6, 9]), 9);
        for i in [1, 4, 5, 7, 8] {
            assert_eq!(next(&mut schedule, 10, &[2, 6, 9]), i);
        }
    }

    #[test]
    fn cancelled_warm_requests_retry_without_rescanning_the_retained_prefix() {
        with_service(|service| {
            let prefix = 100_000;
            let mut schedule = ThumbnailSchedule {
                warm: prefix,
                ..Default::default()
            };
            // Two slow requests are displaced before the next idle slot.
            for i in [8, 1] {
                schedule.started(i, target(i).1, i.to_string(), PreviewPriority::Preload);
                schedule.retiring = Some(i);
                assert!(!schedule.finish(service, i, false));
            }
            let checks = std::cell::Cell::new(0);
            let retained = |i| {
                checks.set(checks.get() + 1);
                i < prefix && !matches!(i, 1 | 8)
            };
            for i in [1, 8] {
                assert_eq!(
                    schedule.next(&[], 0..0, 1, prefix, None, retained),
                    Some((i, PreviewPriority::Preload))
                );
                schedule.started(i, target(i).1, "retry".into(), PreviewPriority::Preload);
                assert!(schedule.finish(service, i, false));
            }
            assert_eq!(schedule.next(&[], 0..0, 1, prefix, None, retained), None);
            assert_eq!(
                schedule.next(&[], 0..0, 1, prefix + 1, None, retained),
                Some((prefix, PreviewPriority::Preload))
            );
            assert_eq!(checks.get(), 3);
        });
    }

    #[test]
    fn returning_to_a_cancelling_thumbnail_reuses_success_or_retries() {
        with_service(|service| {
            for success in [true, false] {
                let mut schedule = ThumbnailSchedule {
                    retiring: Some(6),
                    warm: 7,
                    ..Default::default()
                };
                schedule.started(6, target(6).1, "previous".into(), PreviewPriority::Preload);
                assert_eq!(schedule.select(service, Some(target(6)), &[4]), None);
                assert_eq!(schedule.finish(service, 6, success), success);
                let next = schedule.next(&[4, 6], 0..1, 2, 7, None, |i| i == 6 && success);
                assert_eq!(
                    next,
                    Some((if success { 4 } else { 6 }, PreviewPriority::Visible))
                );
                if !success {
                    schedule.started(6, target(6).1, "selected".into(), PreviewPriority::Visible);
                    assert_eq!(schedule.next(&[], 0..0, 1, 7, None, |_| false), None);
                }
                schedule.clear(service);
            }
        });
    }
}
