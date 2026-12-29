//! Prioritize the first missing viewport page without losing the prefix cursor.
use super::{Cursor, Library};
use crate::browsing::grid::Grid;
use crate::workspace::{
    Session,
    slots::{FIRST_PAGE, NEXT_PAGE},
};
use gpui::Context;
use std::ops::Range;

impl Cursor {
    fn prioritize(&mut self, viewport: Range<usize>, session: &Session) {
        let start = self.offset.max(viewport.start);
        if self.revision.is_none() || start < FIRST_PAGE || start >= viewport.end {
            return;
        }
        let page = FIRST_PAGE + (start - FIRST_PAGE) / NEXT_PAGE * NEXT_PAGE;
        if let Some(offset) = (page..viewport.end)
            .step_by(NEXT_PAGE)
            .find(|&i| !session.loaded(i))
        {
            self.offset = offset;
        }
    }

    pub(super) fn resume(mut self, session: &Session, total: usize) -> Option<Self> {
        self.offset = session.prefix();
        (self.offset < total).then_some(self)
    }
}

// Owned by the current grid epoch. A requested slot is never exposed as a
// selection, file target or metadata key until its snapshot page is accepted.
#[derive(Clone, Copy)]
pub(crate) struct PendingStep {
    target: usize,
    extend: bool,
    selection: usize,
    grid: bool,
}

impl Library {
    // Only an unfiltered folder maps grid and filmstrip positions directly to
    // Core offsets. Filtered, grouped and tag grids keep their compact order.
    fn snapshot_order(&self, session: &Session, grid: &Grid, catalog_active: bool) -> bool {
        self.snapshot_revision.is_some()
            && !catalog_active
            && !session.filtered()
            && session.len() == session.visible.len()
            && !session.bursts.enabled
            && grid.folders.is_empty()
            && self.restore.is_none()
            && self.pending_paths.is_empty()
            && grid.migrated.empty()
    }

    pub(super) fn remap_snapshot_viewport(
        &self,
        session: &Session,
        grid: &mut Grid,
        catalog_active: bool,
    ) {
        // Filling the last gap still shifts the loaded positions after it,
        // even though there is no next cursor. Keep the seed until layout.
        if !grid.viewport.is_empty() && self.snapshot_order(session, grid, catalog_active) {
            grid.visible = session.snapshot_range(grid.viewport.clone());
        }
    }
}

impl crate::Viewer {
    fn snapshot_order(&self) -> bool {
        self.library
            .snapshot_order(&self.session, &self.grid, self.catalog.active)
    }

    pub(crate) fn snapshot_grid(&self) -> bool {
        self.library.total > self.session.len()
            && (self.library.next.is_some() || self.library.paging || self.library.failed.is_some())
            && self.snapshot_order()
    }

    fn pending_step(&self) -> Option<PendingStep> {
        self.grid.pending_step.filter(|step| {
            step.selection == self.count
                && step.grid == self.grid.shown
                && self.can_load()
                && self.snapshot_order()
        })
    }

    pub(crate) fn next_folder_page(&mut self) -> Option<Cursor> {
        let prioritize = self.snapshot_grid();
        let mut next = self.library.next.take()?;
        if prioritize {
            let range = self.pending_step().map_or_else(
                || self.grid.viewport.clone(),
                |step| step.target..step.target + 1,
            );
            next.prioritize(range, &self.session);
        }
        Some(next)
    }

    // Repeated keys advance from the most recent intent. The existing page
    // worker reads just the latest missing target after its current request.
    pub(crate) fn step_snapshot(
        &mut self,
        delta: isize,
        extend: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.snapshot_grid() {
            return false;
        }
        let current = self
            .pending_step()
            .map(|s| s.target)
            .or(self.session.selected);
        let target = current.map_or(Some(self.grid.viewport.start), |i| {
            i.checked_add_signed(delta)
        });
        if let Some(target) = target.filter(|&i| i < self.library.total) {
            self.grid.pending_step = Some(PendingStep {
                target,
                extend,
                selection: self.count,
                grid: self.grid.shown,
            });
            self.finish_snapshot_step(cx);
            cx.notify();
        }
        true
    }

    pub(super) fn finish_snapshot_step(&mut self, cx: &mut Context<Self>) {
        let pending = self.pending_step();
        self.grid.pending_step = None;
        let Some(step) = pending else { return };
        if !self.session.loaded(step.target) {
            if self.library.failed.is_none() {
                self.grid.pending_step = Some(step);
            }
            return;
        }
        if Some(step.target) == self.session.selected {
            return;
        }
        self.grid
            .select(&self.session.visible, step.target, step.extend, false);
        self.load(step.target, cx);
        if self.grid.shown {
            self.grid.reveal(step.target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::profile::Profile,
        browsing::library::{Operation, page},
        workspace::Layout,
    };
    use oxy_core::{
        OxyApp,
        contracts::{AssetKind, AssetSort, AssetSummary, PreviewPriority, SortDirection},
    };
    use std::{path::Path, time::Duration};

    fn photos(start: usize, count: usize) -> Vec<AssetSummary> {
        (start..start + count)
            .map(|index| {
                let name = format!("IMG_{index:06}.JPG");
                AssetSummary {
                    id: name.clone(),
                    path: name.clone().into(),
                    name,
                    extension: "jpg".into(),
                    kind: AssetKind::Jpeg,
                    size_bytes: 10,
                    modified_at_ms: 0,
                    has_sidecar: false,
                    rating: None,
                    pick_label: None,
                    color_label: None,
                }
            })
            .collect()
    }

    #[test]
    fn superseded_jump_resumes_at_the_first_gap_until_a_folder_is_accepted() {
        let mut session = Session::default();
        session.insert_page(0, photos(0, FIRST_PAGE));
        let mut library = Library {
            total: 100_000,
            ..Default::default()
        };
        let jump = Cursor {
            session: "session".into(),
            directory: "photos".into(),
            offset: 89_728,
            revision: Some(7),
            sort: AssetSort::Name,
            direction: SortDirection::Descending,
        };
        library.start_page(&Operation::More(jump), &session);
        assert!(library.paging);
        for target in ["one", "two"] {
            library.navigating = Some(target.into());
            library.start_page(
                &Operation::Directory("session".into(), target.into()),
                &session,
            );
            assert!(!library.paging);
            let cursor = library.next.as_ref().unwrap();
            assert_eq!(cursor.offset, FIRST_PAGE);
            assert_eq!(cursor.directory, Path::new("photos"));
            assert_eq!(cursor.revision, Some(7));
            assert_eq!(cursor.direction, SortDirection::Descending);
        }
        // A page that already failed still requires an explicit retry.
        library.failed = library.next.take();
        library.start_page(&Operation::Open("other".into()), &session);
        assert!(library.next.is_none());
        assert_eq!(library.failed.as_ref().unwrap().offset, FIRST_PAGE);
        // Revalidation replaces the snapshot. Do not resurrect its old cursor.
        library.navigating = None;
        library.start_page(
            &Operation::Revalidated("session".into(), "photos".into()),
            &session,
        );
        assert!(library.next.is_none() && library.failed.is_none());
    }

    #[test]
    fn distant_page_keeps_selection_and_metadata_at_absolute_indices() {
        let mut session = Session::default();
        session.insert_page(0, photos(0, FIRST_PAGE));
        let mut page = Cursor {
            session: "session".into(),
            directory: "photos".into(),
            offset: FIRST_PAGE,
            revision: Some(7),
            sort: AssetSort::Name,
            direction: SortDirection::Ascending,
        };
        let viewport = 90_000..90_024;
        page.prioritize(viewport.clone(), &session);
        let start = page.offset;
        assert_eq!(start, 89_728);
        assert_eq!(page.revision, Some(7));
        session.insert_page(start, photos(start, NEXT_PAGE));
        assert_eq!(session.len(), FIRST_PAGE + NEXT_PAGE);
        assert_eq!(session.prefix(), FIRST_PAGE);
        assert!(!session.loaded(FIRST_PAGE));
        let visible = session.snapshot_range(viewport.clone());
        assert_eq!(
            &session.tiles()[visible.clone()],
            viewport.clone().collect::<Vec<_>>()
        );
        let mut grid = Grid {
            shown: true,
            ..Default::default()
        };
        assert_eq!(
            grid.thumbnails
                .next(session.tiles(), visible, 4, session.prefix(), None, |_| {
                    false
                }),
            Some((90_000, PreviewPriority::Visible))
        );
        grid.select(session.tiles(), 90_000, false, false);
        grid.images.insert(90_000, None);
        session.selected = Some(90_000);
        session.marks[90_000].rating = 5;
        session.marks[90_000].tags.push(7);
        let path = Path::new("IMG_090000.JPG");
        assert_eq!(grid.targets(&session), [path.to_owned()]);
        let mut next = page.resume(&session, 100_000).unwrap();
        next.prioritize(viewport, &session);
        assert_eq!(next.offset, FIRST_PAGE);
        session.insert_page(next.offset, photos(next.offset, NEXT_PAGE));
        assert_eq!(session.current(), Some(path));
        assert_eq!(session.index(path), Some(90_000));
        assert_eq!(session.marks[90_000].rating, 5);
        assert!(grid.summary(&session).assigned(7));
        assert!(grid.images.contains_key(&90_000));
        assert_eq!(grid.targets(&session), [path.to_owned()]);
        assert_eq!(session.neighbor(1), Some(90_001));
        session.selected = Some(start);
        assert_eq!(session.neighbor(-1), None);
        assert!(session.detail_neighbors(false, true, 2).is_empty());
        session.filter("g_090000.j".into());
        assert_eq!(session.tiles(), [90_000]);
        session.filter(String::new());
        assert!(session.visible.is_sorted());
        assert_eq!(session.indices().collect::<Vec<_>>(), session.visible);
        next.prioritize(start + NEXT_PAGE - 1..start + NEXT_PAGE + 1, &session);
        assert_eq!(next.offset, start + NEXT_PAGE);
    }

    #[test]
    fn pinned_last_page_does_not_finish_before_the_gap_is_filled() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().canonicalize().unwrap().join("photos");
        std::fs::create_dir(&folder).unwrap();
        let last = FIRST_PAGE + NEXT_PAGE;
        let total = last + 3;
        for i in 0..total {
            std::fs::write(folder.join(format!("IMG_{i:04}.jpg")), []).unwrap();
        }
        let profile = Profile::under(dir.path());
        let (app, _) = OxyApp::open(profile.paths()).unwrap();
        let layout = Layout::default();
        let first = page(&app, Operation::Open(folder), FIRST_PAGE, layout).unwrap();
        let mut session = Session::default();
        session.insert_page(0, first.items);
        let mut cursor = first.next.unwrap();
        cursor.prioritize(last + 1..total, &session);
        assert_eq!(cursor.offset, last);
        let mut changed = layout;
        changed.direction = SortDirection::Descending;
        let tail = page(&app, Operation::More(cursor.clone()), NEXT_PAGE, changed).unwrap();
        assert_eq!(first.snapshot_revision, tail.snapshot_revision);
        assert!(tail.next.is_none());
        assert_eq!(tail.items[1].name, "IMG_0641.jpg");
        session.insert_page(cursor.offset, tail.items);
        let next = cursor.resume(&session, total).unwrap();
        assert_eq!(next.offset, FIRST_PAGE);
        let mut library = Library {
            snapshot_revision: first.snapshot_revision,
            total,
            next: Some(next.clone()),
            ..Default::default()
        };
        let mut views = [true, false].map(|shown| Grid {
            shown,
            tracking_filmstrip: !shown,
            viewport: last..total,
            ..Default::default()
        });
        for grid in &mut views {
            library.remap_snapshot_viewport(&session, grid, false);
            assert_eq!(grid.thumbnail_range(), FIRST_PAGE..FIRST_PAGE + 3);
        }
        let middle = page(&app, Operation::More(next.clone()), NEXT_PAGE, layout).unwrap();
        assert_eq!(middle.next.unwrap().offset, last);
        session.insert_page(next.offset, middle.items);
        library.next = next.resume(&session, total);
        assert!(library.next.is_none());
        assert_eq!(session.prefix(), total);
        assert_eq!(session.visible, (0..total).collect::<Vec<_>>());
        for grid in &mut views {
            library.remap_snapshot_viewport(&session, grid, false);
            let visible = grid.thumbnail_range();
            assert_eq!(visible, last..total);
            assert_eq!(
                grid.thumbnails
                    .next(session.tiles(), visible, 2, session.prefix(), None, |_| {
                        false
                    }),
                Some((last, PreviewPriority::Visible))
            );
        }
        assert!(app.shutdown(Duration::from_secs(4)));
    }
}
