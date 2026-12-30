//! The inspector and shortcuts must make the same decision about a batch.
//! Reuse counts on frames where only thumbnails or loupe tiles have changed.
use crate::{browsing::grid::Grid, workspace::Session};
use oxy_core::contracts::PickLabel;
use std::{cell::Ref, collections::HashMap};

#[cfg(test)]
thread_local! {
    static FILTERED_COUNT_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

type SelectionKey = (usize, bool, Option<usize>, usize);

#[derive(Default)]
pub struct Summary {
    key: Option<SelectionKey>,
    count_only: bool,
    pub count: usize,
    pub rating: Option<u8>,
    pub pick: Option<PickLabel>,
    color: Option<String>,
    pub has_color: bool,
    pub mixed: bool,
    tags: HashMap<i64, usize>,
}
impl Summary {
    pub fn colored(&self, name: &str) -> bool {
        self.color
            .as_ref()
            .is_some_and(|c| c.eq_ignore_ascii_case(name))
    }
    pub fn toggled_color(&self, name: &'static str) -> Option<&'static str> {
        (!self.colored(name)).then_some(name)
    }
    pub fn assigned(&self, id: i64) -> bool {
        self.count > 0 && self.tags.get(&id) == Some(&self.count)
    }
    pub fn partial(&self, id: i64) -> bool {
        self.tags.contains_key(&id) && !self.assigned(id)
    }
}

impl Grid {
    fn selection_key(&self, session: &Session) -> SelectionKey {
        (
            session.revision,
            self.shown,
            session.selected,
            self.selected.len(),
        )
    }

    pub fn target_count(&self, session: &Session) -> usize {
        if !self.shown {
            return usize::from(session.current().is_some());
        }
        if !session.filtered() {
            return self.selected.len();
        }
        let key = Some(self.selection_key(session));
        {
            let cached = self.summary.borrow();
            if cached.key == key {
                return cached.count;
            }
        }
        // The status bar can be the only reader. Keep the count in the
        // existing selection cache without collecting the inspector's tags.
        #[cfg(test)]
        FILTERED_COUNT_SCANS.set(FILTERED_COUNT_SCANS.get() + 1);
        let count = self
            .selected
            .iter()
            .filter(|i| session.visible.binary_search(i).is_ok())
            .count();
        // A caller can still hold the previous summary across a filter edit.
        if let Ok(mut cached) = self.summary.try_borrow_mut() {
            *cached = Summary {
                key,
                count,
                count_only: true,
                ..Default::default()
            };
        }
        count
    }

    pub fn summary(&self, session: &Session) -> Ref<'_, Summary> {
        let key = Some(self.selection_key(session));
        let needs_marks = {
            let cached = self.summary.borrow();
            cached.key != key || cached.count_only
        };
        if needs_marks {
            let mut result = Summary {
                key,
                ..Default::default()
            };
            let filtered = self.shown && session.filtered();
            let mut add = |i: usize| {
                if filtered && session.visible.binary_search(&i).is_err() {
                    return;
                }
                let mark = &session.marks[i];
                result.has_color |= mark.color.as_ref().is_some_and(|c| !c.is_empty());
                if result.count == 0 {
                    result.rating = Some(mark.rating);
                    result.pick = mark.pick;
                    result.color.clone_from(&mark.color);
                } else {
                    if result.rating != Some(mark.rating) {
                        result.rating = None;
                        result.mixed = true;
                    }
                    if result.pick != mark.pick {
                        result.pick = None;
                        result.mixed = true;
                    }
                    let same_color = match &mark.color {
                        Some(name) => result.colored(name),
                        None => result.color.is_none(),
                    };
                    if !same_color {
                        result.color = None;
                        result.mixed = true;
                    }
                }
                result.count += 1;
                for &tag in &mark.tags {
                    *result.tags.entry(tag).or_default() += 1;
                }
            };
            if self.shown {
                self.selected.iter().copied().for_each(add);
            } else if let Some(i) = session.selected {
                add(i);
            }
            self.summary.replace(result);
        }
        self.summary.borrow()
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtered_target_count_reuses_the_selection_without_reading_marks() {
        let mut s = Session::default();
        s.selected = s.add(vec!["a.jpg".into(), "b.png".into(), "c.jpg".into()]);
        let mut grid = Grid {
            shown: true,
            ..Default::default()
        };
        grid.select(&s.visible, 0, false, false);
        grid.select(&s.visible, 2, true, false);
        s.marks[0].tags.push(5);
        FILTERED_COUNT_SCANS.set(0);
        assert_eq!(grid.target_count(&s), 3);
        s.filter("jpg".into());
        for _ in 0..8 {
            assert_eq!(grid.target_count(&s), 2);
        }
        // A status-only frame needs no tag aggregation. When the inspector
        // opens, its complete summary also supplies the next status count.
        assert!(!grid.summary.borrow().partial(5));
        let marks = grid.summary(&s);
        assert!(marks.partial(5));
        assert_eq!(grid.target_count(&s), 2);
        assert_eq!(FILTERED_COUNT_SCANS.get(), 1);

        s.filters.minimum = 3;
        s.filter("jpg".into());
        assert_eq!(grid.target_count(&s), 0);
        drop(marks);
        grid.shown = false;
        assert_eq!(grid.target_count(&s), 1);
        grid.shown = true;
        assert_eq!(grid.target_count(&s), 0);
        s.marks[2].rating = 5;
        s.refresh_match(2);
        assert_eq!(grid.target_count(&s), 1);
        s.filters.minimum = 0;
        s.filter(String::new());
        assert_eq!(grid.target_count(&s), 3);
        grid.select(&s.visible, 1, false, false);
        s.filter("jpg".into());
        assert_eq!(grid.target_count(&s), 0);
        grid.select(&s.visible, 0, false, false);
        assert_eq!(grid.target_count(&s), 1);
    }

    #[test]
    #[ignore = "local filtered grid count timing with 100,000 selected paths"]
    fn filtered_target_count_on_a_large_grid() {
        use std::{hint::black_box, time::Instant};
        let mut s = Session::default();
        let mut grid = Grid {
            shown: true,
            ..Default::default()
        };
        for i in 0..100_000 {
            let ext = if i % 2 == 0 { "jpg" } else { "png" };
            s.push(format!("{i}.{ext}").into(), Default::default());
        }
        grid.select(&s.visible, 0, false, false);
        grid.select(&s.visible, 99_999, true, false);
        s.filter("jpg".into());
        FILTERED_COUNT_SCANS.set(0);
        let start = Instant::now();
        assert_eq!(grid.target_count(&s), 50_000);
        let first = start.elapsed();
        let start = Instant::now();
        for _ in 0..32 {
            assert_eq!(black_box(&grid).target_count(black_box(&s)), 50_000);
        }
        let repeated = start.elapsed();
        let scans = FILTERED_COUNT_SCANS.get();
        println!("filtered_count first={first:?} next_32={repeated:?} scans={scans}");
    }

    #[test]
    fn color_toggle_and_clear_follow_visible_labels_including_custom_xmp_values() {
        let mut s = Session::default();
        s.selected = s.add(vec!["a.jpg".into(), "b.png".into()]);
        let mut grid = Grid {
            shown: true,
            ..Default::default()
        };
        grid.select(&s.visible, 0, false, false);
        grid.select(&s.visible, 1, true, false);
        assert!(!grid.summary(&s).has_color);
        s.marks[0].color = Some("red".into());
        s.marks[1].color = Some("Red".into());
        s.refresh_match(0);
        assert!(!grid.summary(&s).mixed);
        assert_eq!(grid.summary(&s).toggled_color("Red"), None);
        assert_eq!(grid.summary(&s).toggled_color("Blue"), Some("Blue"));
        s.marks[1].color = Some("Custom".into());
        s.refresh_match(1);
        assert!(grid.summary(&s).mixed);
        assert!(grid.summary(&s).has_color);
        assert_eq!(grid.summary(&s).toggled_color("Red"), Some("Red"));
        s.filter("png".into());
        assert!(grid.summary(&s).has_color);
        s.marks[1].color = None;
        s.refresh_match(1);
        assert!(!grid.summary(&s).has_color);
    }

    #[test]
    fn mixed_batch_only_removes_unanimous_marks_and_ignores_hidden_items() {
        let mut s = Session::default();
        s.selected = s.add(vec!["a.jpg".into(), "b.jpg".into(), "c.png".into()]);
        let mut grid = Grid {
            shown: true,
            ..Default::default()
        };
        grid.select(&s.visible, 0, false, false);
        grid.select(&s.visible, 2, true, false);
        s.marks[0].tags = vec![1, 2];
        s.marks[1].tags = vec![1];
        s.marks[0].color = Some("Red".into());
        s.marks[0].rating = 4;
        assert!(grid.summary(&s).mixed);
        assert!(grid.summary(&s).partial(1));
        s.filter("jpg".into());
        assert!(grid.summary(&s).assigned(1));
        assert!(grid.summary(&s).partial(2));
        assert!(!grid.summary(&s).colored("red"));
        s.marks[1].tags.push(2);
        s.refresh_match(1);
        assert!(grid.summary(&s).assigned(2));
        grid.shown = false;
        assert!(grid.summary(&s).colored("red"));
        assert_eq!(grid.summary(&s).rating, Some(4));
    }
}
