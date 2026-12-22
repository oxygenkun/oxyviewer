//! Per-view scheduling over stable photo indices. The host owns the display
//! order and retained images. Only the four outstanding paths are tracked here.
use super::{service::ResourceService, types::SchedulePlacement};
use oxy_media::types::{PreviewPriority, RenderLevel};
use std::{collections::HashMap, ops::Range, path::PathBuf};

/// Request slots shared by the grid and filmstrip, including retiring reads.
pub const THUMBNAIL_SLOTS: usize = 4;
const SCOPE: &str = "selected-thumbnail";

#[derive(Default)]
pub struct ThumbnailSchedule {
    pending: HashMap<usize, (PathBuf, String)>,
    selected: Option<(usize, PathBuf)>,
    retiring: Option<usize>,
    warm: usize,
}

impl ThumbnailSchedule {
    pub fn clear(&mut self, service: &ResourceService) {
        self.release(service);
        for (_, (path, id)) in self.pending.drain() {
            service.cancel_preview(path, RenderLevel::Thumbnail, &id);
        }
        self.retiring = None;
        self.warm = 0;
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
            && let Some((&old, (path, id))) = self
                .pending
                .iter()
                .max_by_key(|(i, _)| (visible.binary_search(i).is_err(), i.abs_diff(index)))
        {
            self.retiring = Some(old);
            service.cancel_preview(path.clone(), RenderLevel::Thumbnail, id);
        }
        None
    }

    pub fn started(&mut self, index: usize, path: PathBuf, id: String) {
        debug_assert!(self.pending.len() < THUMBNAIL_SLOTS && !self.pending.contains_key(&index));
        self.pending.insert(index, (path, id));
    }

    /// A cancellation that lost the race with a successful read can still
    /// populate the view. A displaced failure must remain eligible for retry.
    pub fn finish(&mut self, service: &ResourceService, index: usize, success: bool) -> bool {
        self.pending.remove(&index);
        if self.retiring == Some(index) {
            self.retiring = None;
            if !success {
                self.warm = self.warm.min(index);
                return false;
            }
        }
        if self.selected.as_ref().is_some_and(|(i, _)| *i == index) {
            self.release(service);
        }
        true
    }

    pub fn next(
        &mut self,
        order: &[usize],
        visible: Range<usize>,
        margin: usize,
        len: usize,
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
            && let Some(index) = order[end..(end + margin).min(order.len())]
                .iter()
                .chain(order[start.saturating_sub(margin)..start].iter().rev())
                .copied()
                .find(missing)
        {
            return Some((index, PreviewPriority::Nearby));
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
    fn rapid_selection_uses_the_next_slot_before_the_viewport_catches_up() {
        with_service(|service| {
            let visible = [2, 3, 5];
            let mut schedule = ThumbnailSchedule::default();
            for i in [2, 3, 5, 8] {
                schedule.started(i, target(i).1, i.to_string());
            }
            // Promote an existing observer without cancelling another.
            assert_eq!(schedule.select(service, Some(target(2)), &visible), None);
            assert_eq!(schedule.retiring, None);
            for i in [11, 10] {
                assert_eq!(schedule.select(service, Some(target(i)), &visible), None);
                assert_eq!(schedule.retiring, Some(8));
                assert_eq!(schedule.next(&visible, 0..3, 1, 12, |_| false), None);
            }
            assert!(!schedule.finish(service, 8, false));
            assert_eq!(
                schedule.next(&visible, 0..3, 1, 12, |_| false),
                Some((10, PreviewPriority::Visible))
            );
            schedule.started(10, target(10).1, "latest".into());
            assert!(schedule.finish(service, 10, true));
            assert!(schedule.selected.is_none());
            schedule.clear(service);
            assert!(schedule.pending.is_empty());
        });
    }

    #[test]
    fn cancelled_warm_request_is_retried_even_after_the_cursor_passes_it() {
        with_service(|service| {
            let mut schedule = ThumbnailSchedule {
                retiring: Some(1),
                warm: 3,
                ..Default::default()
            };
            schedule.started(1, target(1).1, "warm".into());
            assert!(!schedule.finish(service, 1, false));
            assert_eq!(
                schedule.next(&[], 0..0, 1, 3, |_| false),
                Some((1, PreviewPriority::Preload))
            );
            schedule.started(1, target(1).1, "retry".into());
            assert!(schedule.finish(service, 1, false));
        });
    }

    #[test]
    fn returning_to_a_cancelling_thumbnail_reuses_success_or_retries() {
        with_service(|service| {
            for success in [true, false] {
                let mut schedule = ThumbnailSchedule {
                    retiring: Some(6),
                    ..Default::default()
                };
                schedule.started(6, target(6).1, "previous".into());
                assert_eq!(schedule.select(service, Some(target(6)), &[4]), None);
                assert_eq!(schedule.finish(service, 6, success), success);
                let next = schedule.next(&[4, 6], 0..1, 2, 7, |i| i == 6 && success);
                assert_eq!(
                    next,
                    Some((if success { 4 } else { 6 }, PreviewPriority::Visible))
                );
                schedule.clear(service);
            }
        });
    }
}
