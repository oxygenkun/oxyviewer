//! The inspector and shortcuts must make the same decision about a batch.
//! Reuse counts on frames where only thumbnails or loupe tiles have changed.
use crate::{browsing::grid::Grid, workspace::Session};
use oxy_core::contracts::PickLabel;
use std::{cell::Ref, collections::HashMap};

#[derive(Default)]
pub struct Summary {
    key: Option<(usize, bool, Option<usize>, usize)>,
    pub count: usize,
    pub rating: Option<u8>,
    pub pick: Option<PickLabel>,
    color: Option<String>,
    pub mixed: bool,
    tags: HashMap<i64, usize>,
}
impl Summary {
    pub fn colored(&self, name: &str) -> bool {
        self.color
            .as_ref()
            .is_some_and(|c| c.eq_ignore_ascii_case(name))
    }
    pub fn assigned(&self, id: i64) -> bool {
        self.count > 0 && self.tags.get(&id) == Some(&self.count)
    }
    pub fn partial(&self, id: i64) -> bool {
        self.tags.contains_key(&id) && !self.assigned(id)
    }
}

impl Grid {
    pub fn summary(&self, session: &Session) -> Ref<'_, Summary> {
        let key = Some((
            session.revision,
            self.shown,
            session.selected,
            self.selected.len(),
        ));
        if self.summary.borrow().key != key {
            let mut result = Summary {
                key,
                ..Default::default()
            };
            let mut add = |i: usize| {
                if self.shown && session.filtered() && session.visible.binary_search(&i).is_err() {
                    return;
                }
                let mark = &session.marks[i];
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
                    if result.color != mark.color {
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
