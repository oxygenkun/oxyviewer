//! Only the active mode owns resources. Restore inactive selections by path as pages arrive.
use crate::{Viewer, workspace::Filters};
use gpui::Context;
use oxy_core::contracts::{AssetSort, SortDirection};
use std::{collections::HashSet, path::PathBuf};

pub struct Saved {
    pub(super) visible_count: usize,
    pub(super) directory: Option<(PathBuf, PathBuf)>,
    sort: AssetSort,
    direction: SortDirection,
    filters: Filters,
    query: String,
    grid: bool,
    focus: Option<PathBuf>,
    selected: HashSet<PathBuf>,
    loose: Vec<PathBuf>,
}
impl Saved {
    pub fn capture(v: &Viewer) -> Self {
        Self {
            visible_count: v.session.visible.len(),
            directory: v.library.root.clone().zip(v.library.directory.clone()),
            sort: v.layout.sort,
            direction: v.layout.direction,
            filters: v.session.filters.clone(),
            query: v.session.query.clone(),
            grid: v.grid.shown,
            focus: v.session.current().map(ToOwned::to_owned),
            selected: v
                .grid
                .selected
                .iter()
                .map(|&i| v.session.path(i).to_owned())
                .collect(),
            loose: if !v.catalog.active && v.library.directory.is_none() {
                v.session
                    .indices()
                    .filter(|&i| !v.session.retired(i))
                    .map(|i| v.session.path(i).to_owned())
                    .collect()
            } else {
                Vec::new()
            },
        }
    }
    pub fn restore_sort(&self, l: &mut crate::workspace::Layout) {
        l.sort = self.sort;
        l.direction = self.direction;
    }
    pub fn install(self, v: &mut Viewer) {
        v.layout.sort = self.sort;
        v.layout.direction = self.direction;
        v.session.filters = self.filters;
        v.session.filter(self.query);
        v.grid.shown = self.grid;
        v.library.restore = self.focus;
        v.library.pending_paths = self.selected;
        if !self.loose.is_empty() {
            v.session.append(self.loose);
        }
    }
}
impl Viewer {
    pub(super) fn restore_paths(&mut self, start: usize, finished: bool, cx: &mut Context<Self>) {
        if !self.library.pending_paths.is_empty() {
            for i in start..self.session.prefix() {
                if self.library.pending_paths.remove(self.session.path(i))
                    && self.grid.selected.insert(i)
                {
                    self.grid.order.push(i);
                }
            }
            self.grid.summary.take();
        }
        if let Some(i) = self
            .library
            .restore
            .as_ref()
            .and_then(|p| self.session.index(p))
            && !self.session.hidden.contains(self.session.path(i))
        {
            self.library.restore = None;
            if self.grid.selected.insert(i) {
                self.grid.order.push(i);
            }
            self.grid.anchor = Some(i);
            self.load(i, cx);
            if let Some(pos) = self.session.tile_position() {
                self.grid.reveal(pos);
            }
        }
        if finished {
            self.library.pending_paths.clear();
            self.library.restore = None;
        }
    }
}
