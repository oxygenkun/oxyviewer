//! The grid may collapse a run. Loupe, the filmstrip and the source list always
//! keep the full filtered order.
use crate::{Viewer, workspace::Session};
use gpui::{Context, Window};
use oxy_core::contracts::BurstGroup;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(crate) struct Bursts {
    pub enabled: bool,
    busy: bool,
    scanned: usize,
    resume: usize,
    generation: usize,
    members: HashMap<usize, (usize, usize)>,
    expanded: HashSet<usize>,
    tiles: Vec<usize>,
    pub opened_on_click: Option<usize>,
}

impl Bursts {
    pub fn hide_pending(&mut self, hidden: &HashSet<usize>, visible: &[usize]) {
        if !self.enabled {
            return;
        }
        // Reject scans started before the deletion, keeping unrelated groups collapsed.
        self.generation += 1;
        let affected: HashSet<_> = hidden
            .iter()
            .filter_map(|i| self.members.get(i).map(|m| m.0))
            .collect();
        self.members
            .retain(|_, (first, _)| !affected.contains(first));
        self.expanded.retain(|first| !affected.contains(first));
        // Recheck the surviving prefix even if the old scan had finished.
        self.resume = 0;
        self.scanned = self.scanned.min(visible.len().saturating_sub(1));
        self.rebuild(visible);
    }

    pub fn invalidate(&mut self) {
        *self = Self {
            enabled: self.enabled,
            busy: self.busy,
            generation: self.generation + 1,
            ..Self::default()
        };
    }

    pub fn group(&self, index: usize) -> Option<(usize, usize, bool)> {
        let &(first, count) = self.members.get(&index)?;
        Some((first, count, self.expanded.contains(&first)))
    }

    pub(crate) fn rebuild(&mut self, visible: &[usize]) {
        self.tiles.clear();
        if !self.members.is_empty() {
            self.replace_page(visible);
        }
    }

    fn replace_page(&mut self, page: &[usize]) {
        let (Some(first), Some(last)) = (page.first(), page.last()) else {
            return;
        };
        // Filters and earlier collapsed groups give the two lists different
        // offsets. Both still use ordered snapshot indices.
        let start = self.tiles.partition_point(|i| i < first);
        let end = self.tiles.partition_point(|i| i <= last);
        self.tiles.splice(
            start..end,
            page.iter().copied().filter(|i| {
                self.members
                    .get(i)
                    .is_none_or(|(first, _)| first == i || self.expanded.contains(first))
            }),
        );
    }

    pub fn append(&mut self, index: usize) {
        if !self.members.is_empty() {
            self.tiles.push(index);
        }
    }

    pub fn toggle(&mut self, first: usize, visible: &[usize]) -> bool {
        let collapsing = self.expanded.remove(&first);
        if !collapsing {
            self.expanded.insert(first);
        }
        self.rebuild(visible);
        collapsing
    }
}

impl Session {
    pub fn tiles(&self) -> &[usize] {
        if self.bursts.members.is_empty() {
            &self.visible
        } else {
            &self.bursts.tiles
        }
    }

    pub fn tile_position(&self) -> Option<usize> {
        let i = self.selected?;
        let tile = match self.bursts.group(i) {
            Some((first, _, false)) => first,
            _ => i,
        };
        self.tiles().binary_search(&tile).ok()
    }

    fn accept_groups(
        &mut self,
        generation: usize,
        end: usize,
        resume: usize,
        groups: Vec<BurstGroup>,
    ) {
        if self.bursts.generation != generation || !self.bursts.enabled {
            return;
        }
        let start = self.bursts.resume;
        self.bursts.scanned = end;
        self.bursts.resume = resume;
        if start == 0 {
            // A removal can bridge two previously unrelated runs.
            self.bursts.members.clear();
            self.bursts.tiles.clear();
        } else if groups.is_empty() {
            return;
        }
        for group in groups {
            let Some(first) = self.index(&group.representative) else {
                continue;
            };
            let count = group.members.len();
            for path in group.members {
                if let Some(index) = self.index(&path) {
                    self.bursts.members.insert(index, (first, count));
                }
            }
        }
        if !self.bursts.members.is_empty() {
            // Until the first group, tiles() borrows the full visible list.
            // Only the open run and the new page can change on this reply.
            if self.bursts.tiles.is_empty() {
                self.bursts.tiles.extend_from_slice(&self.visible);
            }
            self.bursts.replace_page(&self.visible[start..end]);
        }
    }
}

impl Viewer {
    pub fn schedule_bursts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prefix = self.session.prefix();
        let state = &mut self.session.bursts;
        if !state.enabled
            || state.busy
            || self.catalog.active
            || self
                .session
                .visible
                .get(state.scanned)
                .is_none_or(|&i| i >= prefix)
        {
            return;
        }
        state.busy = true;
        cx.on_next_frame(window, |view, _, cx| {
            // A distant page is not adjacent to the loaded prefix.
            let prefix = view.session.prefix();
            let state = &mut view.session.bursts;
            if !state.enabled || view.catalog.active || view.closing.is_some() {
                state.busy = false;
                return;
            }
            let generation = state.generation;
            let epoch = view.grid.epoch;
            let end = (state.scanned + if state.scanned == 0 { 24 } else { 64 })
                .min(view.session.visible.partition_point(|&i| i < prefix));
            // Revisit only the run that could extend into this page.
            let start = state.resume.min(end);
            let paths: Vec<_> = view.session.visible[start..end]
                .iter()
                .map(|&i| view.session.path(i).to_owned())
                .collect();
            view.run_worker(
                "gpui-bursts",
                move |app| Ok(app.burst_scan.scan_page(&paths)),
                move |view, result, _| {
                    if view.grid.epoch != epoch {
                        return;
                    }
                    view.session.bursts.busy = false;
                    if view.session.bursts.generation != generation {
                        return;
                    }
                    match result {
                        Ok((groups, offset)) => {
                            view.session
                                .accept_groups(generation, end, start + offset, groups);
                        }
                        Err(e) => {
                            view.session.bursts.enabled = false;
                            view.session.bursts.invalidate();
                            view.library.notice = Some(e);
                        }
                    }
                },
                cx,
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_pages_keep_the_filtered_prefix_and_unscanned_tail() {
        let mut s = Session::default();
        for i in 0..12 {
            let ext = if i % 2 == 0 { "jpg" } else { "png" };
            s.push(format!("{i}.{ext}").into(), Default::default());
        }
        s.filter("jpg".into());
        s.bursts.enabled = true;
        let group = |indices: &[usize]| BurstGroup {
            representative: format!("{}.jpg", indices[0]).into(),
            members: indices.iter().map(|i| format!("{i}.jpg").into()).collect(),
            release_mode: None,
        };
        let generation = s.bursts.generation;
        s.accept_groups(generation, 2, 1, vec![]);
        assert!(s.bursts.tiles.is_empty());
        s.accept_groups(generation, 4, 3, vec![group(&[2, 4])]);
        assert_eq!(s.tiles(), [0, 2, 6, 8, 10]);
        s.append(vec!["12.jpg".into()]);
        s.accept_groups(generation, 5, 3, vec![group(&[6, 8])]);
        s.selected = Some(8);
        assert_eq!(s.tile_position(), Some(2));
        assert_eq!(s.neighbor(1), Some(10));
        s.accept_groups(generation, 6, 6, vec![group(&[6, 8, 10])]);
        assert_eq!(s.tiles(), [0, 2, 6, 12]);
        s.hide_pending(&["6.jpg".into()]);
        assert_eq!(s.tiles(), [0, 2, 8, 10, 12]);
        s.accept_groups(s.bursts.generation, 6, 6, vec![]);
        assert_eq!(s.tiles(), s.visible);
        assert!(s.bursts.tiles.is_empty());
    }

    #[test]
    #[ignore = "compare 32 grid updates with 100,000 loaded indices"]
    fn burst_page_cost() {
        use std::time::Instant;
        let visible: Vec<_> = (0..100_000).collect();
        let mut full = Bursts::default();
        let mut paged = Bursts::default();
        for state in [&mut full, &mut paged] {
            state.members.extend([(0, (0, 2)), (1, (0, 2))]);
            state.rebuild(&visible);
        }
        for step in 0..32 {
            let first = 24 + step * 64;
            let page = &visible[first..first + 64];
            for state in [&mut full, &mut paged] {
                state
                    .members
                    .extend([(first, (first, 2)), (first + 1, (first, 2))]);
            }
            let mut measure_full = || {
                let start = Instant::now();
                full.rebuild(&visible);
                start.elapsed()
            };
            let mut measure_page = || {
                let start = Instant::now();
                paged.replace_page(page);
                start.elapsed()
            };
            let (all, part) = if step % 2 == 0 {
                (measure_full(), measure_page())
            } else {
                let part = measure_page();
                (measure_full(), part)
            };
            assert_eq!(paged.tiles, full.tiles);
            println!(
                "burst_page_cost step={step} full_ns={} page_ns={}",
                all.as_nanos(),
                part.as_nanos()
            );
        }
    }

    #[test]
    fn extending_the_last_run_preserves_closed_groups_and_expansion() {
        let mut s = Session::default();
        s.add((0..6).map(|i| format!("{i}.jpg").into()).collect());
        s.bursts.enabled = true;
        let group = |first, count| BurstGroup {
            representative: format!("{first}.jpg").into(),
            members: (first..first + count)
                .map(|i| format!("{i}.jpg").into())
                .collect(),
            release_mode: None,
        };
        s.accept_groups(0, 4, 2, vec![group(0, 2), group(2, 2)]);
        s.bursts.toggle(2, &s.visible);
        s.accept_groups(0, 5, 2, vec![group(2, 3)]);
        assert_eq!(s.tiles(), [0, 2, 3, 4, 5]);
        assert_eq!(s.bursts.group(4), Some((2, 3, true)));
        assert_eq!(s.bursts.group(1), Some((0, 2, false)));
        s.hide_pending(&["2.jpg".into()]);
        assert_eq!(s.bursts.resume, 0);
        s.accept_groups(s.bursts.generation, 5, 5, vec![group(0, 2), group(3, 2)]);
        assert_eq!(s.tiles(), [0, 3, 5]);
        s.filter("5".into());
        assert_eq!(s.bursts.resume, 0);
        assert_eq!(s.tiles(), [5]);
    }

    #[test]
    fn reversing_after_a_burst_rejects_the_old_decode_of_the_same_neighbor() {
        use crate::loupe::warm::Warm;
        use oxy_core::resources::neighbors;
        use std::path::PathBuf;

        #[derive(serde::Deserialize)]
        struct Step {
            current: PathBuf,
            backward: bool,
            expected: Vec<PathBuf>,
        }
        #[derive(serde::Deserialize)]
        struct Trace {
            files: Vec<PathBuf>,
            burst: BurstGroup,
            grid: Vec<PathBuf>,
            steps: [Step; 2],
        }
        let trace: Trace =
            serde_json::from_str(include_str!("../../../../tests/shared/burst-reversal.json"))
                .unwrap();
        let mut s = Session::default();
        s.add(trace.files);
        s.bursts.enabled = true;
        s.accept_groups(0, s.len(), s.len(), vec![trace.burst]);
        assert_eq!(
            s.tiles()
                .iter()
                .map(|&i| s.path(i).to_owned())
                .collect::<Vec<_>>(),
            trace.grid
        );

        let cache = Warm::default();
        let [(old, previous), (new, next)] = trace.steps.map(|step| {
            s.selected = s.index(&step.current);
            let paths: Vec<_> = neighbors::offsets(true, step.backward, neighbors::DEFAULT_COUNT)
                .map_while(|delta| s.neighbor(delta))
                .map(|i| s.path(i).to_owned())
                .collect();
            assert_eq!(paths, step.expected);
            (cache.begin(&paths), paths[0].clone())
        });
        assert_eq!(previous, next);
        assert_eq!(cache.available(old), None);
        let pixels = || {
            crate::loupe::warm::Pixels::Source(oxy_media::NativePixels::Rgba(
                image::RgbaImage::new(1, 1),
            ))
        };
        cache.put(old, previous, b"jpeg", None, pixels());
        assert!(!cache.contains(&next));
        cache.put(new, next.clone(), b"jpeg", None, pixels());
        assert!(cache.take(&next, b"jpeg", None).is_some());
    }

    #[test]
    fn collapsed_tiles_do_not_change_loupe_or_accept_stale_scans() {
        let mut s = Session::default();
        s.add(vec!["a.jpg".into(), "b.jpg".into(), "c.jpg".into()]);
        s.bursts.enabled = true;
        let group = || BurstGroup {
            representative: "a.jpg".into(),
            members: vec!["a.jpg".into(), "b.jpg".into()],
            release_mode: None,
        };
        s.accept_groups(0, 3, 3, vec![group()]);
        s.selected = Some(0);
        assert_eq!(s.tiles(), [0, 2]);
        assert_eq!(s.neighbor(1), Some(1));
        s.append(vec!["d.jpg".into()]);
        assert_eq!(s.tiles(), [0, 2, 3]);
        assert!(!s.bursts.toggle(0, &s.visible));
        assert_eq!(s.tiles(), [0, 1, 2, 3]);
        assert!(s.bursts.toggle(0, &s.visible));
        s.hide_pending(&["d.jpg".into()]);
        assert_eq!(s.tiles(), [0, 2]);
        s.accept_groups(0, 4, 4, Vec::new());
        assert_eq!(s.tiles(), [0, 2]);
        s.filter("b".into());
        s.accept_groups(0, 3, 3, vec![group()]);
        assert_eq!(s.tiles(), [1]);
        assert!(s.bursts.group(1).is_none());
    }
}
