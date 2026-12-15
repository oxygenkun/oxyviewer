//! Undo cancels admission. A committed filesystem operation is never replayed.
use super::{Action, Task};
use crate::{
    Viewer,
    inspector::management::Write,
    shell::actions::Command,
    ui::{
        components::button,
        theme::{CAPTION, STATUS},
    },
};
use gpui::{Context, Div, div, prelude::*};
use oxy_core::contracts::{CustomTag, FileOperation, TagDeleteImpact};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const WINDOW: Duration = Duration::from_secs(3);

pub(crate) enum Removal {
    Photos(Vec<PathBuf>, bool),
    Vocabulary(CustomTag, TagDeleteImpact),
    Assignment(i64, PathBuf),
}
struct Pending {
    id: usize,
    deadline: Instant,
    removal: Removal,
    tags: HashSet<i64>,
    label: String,
}

impl Pending {
    fn conflicts(&self, other: &Self) -> bool {
        if self.tags.is_disjoint(&other.tags) {
            return false;
        }
        match (&self.removal, &other.removal) {
            (Removal::Assignment(_, a), Removal::Assignment(_, b)) => a == b,
            _ => true,
        }
    }
}

#[derive(Default)]
pub(super) struct PendingWrites {
    serial: usize,
    items: Vec<Pending>,
}

impl Viewer {
    pub(crate) fn removing_tag(&self, id: i64, path: Option<&Path>) -> bool {
        self.operations.pending.items.iter().any(|p| {
            p.tags.contains(&id)
                && match &p.removal {
                    Removal::Vocabulary(..) => true,
                    Removal::Assignment(_, assigned) => Some(assigned.as_path()) == path,
                    _ => false,
                }
        })
    }

    pub(crate) fn defer_removal(&mut self, removal: Removal, cx: &mut Context<Self>) {
        let mut tags = HashSet::new();
        let label = match &removal {
            Removal::Photos(paths, _) => {
                if paths.is_empty() || paths.iter().any(|p| self.session.hidden.contains(p)) {
                    return;
                }
                if self.layout.chinese {
                    format!("删除 {} 张照片", paths.len())
                } else {
                    format!("Delete {} photo(s)", paths.len())
                }
            }
            Removal::Vocabulary(tag, _) => {
                let prefix = format!("{}|", tag.path);
                tags.insert(tag.id);
                tags.extend(
                    self.management
                        .tags
                        .iter()
                        .filter(|t| t.path.starts_with(&prefix))
                        .map(|t| t.id),
                );
                tag.path.replace('|', " › ")
            }
            Removal::Assignment(id, _) => {
                tags.insert(*id);
                let Some(tag) = self.management.tags.iter().find(|t| t.id == *id) else {
                    return;
                };
                tag.path.replace('|', " › ")
            }
        };
        let queue = &mut self.operations.pending;
        queue.serial += 1;
        let id = queue.serial;
        let request = Pending {
            id,
            deadline: Instant::now() + WINDOW,
            removal,
            tags,
            label,
        };
        if queue.items.iter().any(|p| p.conflicts(&request)) {
            return;
        }
        if let Removal::Photos(paths, _) = &request.removal {
            self.session.hidden.extend(paths.iter().cloned());
        }
        queue.items.push(request);
        self.refresh_picker();
        if !self.session.hidden.is_empty() {
            let position = self.session.position().unwrap_or_default();
            self.session.filter(self.session.query.clone());
            if self
                .session
                .current()
                .is_some_and(|p| self.session.hidden.contains(p))
            {
                if let Some(&next) = self
                    .session
                    .visible
                    .get(position)
                    .or_else(|| self.session.visible.last())
                {
                    self.grid.select(&self.session.visible, next, false, false);
                    self.load(next, cx);
                } else {
                    self.clear_selection(cx);
                }
            }
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut delay = WINDOW;
            loop {
                cx.background_executor().timer(delay).await;
                if !matches!(
                    this.update(cx, |view, cx| view.commit_removal(id, cx)),
                    Ok(true)
                ) {
                    break;
                }
                delay = Duration::from_millis(80);
            }
        })
        .detach();
    }

    fn commit_removal(&mut self, id: usize, cx: &mut Context<Self>) -> bool {
        if self.closing.is_some() {
            return false;
        }
        let Some(i) = self
            .operations
            .pending
            .items
            .iter()
            .position(|p| p.id == id)
        else {
            return false;
        };
        if self.operations.busy
            || self.management.saving
            || self.operations.pending.items[i].deadline > Instant::now()
        {
            return true;
        }
        match self.operations.pending.items.remove(i).removal {
            Removal::Photos(paths, permanent) => {
                let op = if permanent {
                    FileOperation::DeletePermanently { paths }
                } else {
                    FileOperation::Trash { paths }
                };
                self.submit_operation(Task::Files(op), cx);
            }
            Removal::Vocabulary(tag, impact) => {
                self.write_frozen(Write::Delete(tag, impact), Vec::new(), false, cx);
            }
            Removal::Assignment(tag, path) => {
                self.write_frozen(Write::Tag(tag, false), vec![path], false, cx);
            }
        }
        cx.notify();
        false
    }

    pub(super) fn undo_removal(&mut self, id: usize) {
        let items = &mut self.operations.pending.items;
        if let Some(i) = items
            .iter()
            .position(|p| p.id == id && p.deadline > Instant::now())
            && let Removal::Photos(paths, _) = items.remove(i).removal
        {
            for p in paths {
                self.session.hidden.remove(&p);
            }
            self.session.filter(self.session.query.clone());
        }
        self.refresh_picker();
    }

    pub(crate) fn undo_controls(&self) -> Div {
        div()
            .flex()
            .flex_col()
            .children(self.operations.pending.items.iter().map(|p| {
                // Keep every independent undo target reachable for its full deadline.
                gpui_kit::component::status_bar::StatusBar::new()
                    .h(gpui::px(STATUS))
                    .py_0()
                    .text_size(CAPTION)
                    .child(div().flex_1().truncate().child(p.label.clone()))
                    .right(
                        button(
                            ("undo-removal", p.id),
                            self.layout.text("Undo"),
                            Command::File(Action::Undo(p.id)),
                            p.deadline > Instant::now(),
                        )
                        .px_2()
                        .child(self.layout.text("Undo")),
                    )
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_tag_on_different_photos_has_independent_undo() {
        let assignment = |id, path: &str| Pending {
            id: 1,
            deadline: Instant::now(),
            removal: Removal::Assignment(id, path.into()),
            tags: HashSet::from([id]),
            label: String::new(),
        };
        let a = assignment(8, "a.jpg");
        assert!(a.conflicts(&assignment(8, "a.jpg")));
        assert!(!a.conflicts(&assignment(8, "b.jpg")));
        assert!(!a.conflicts(&assignment(9, "a.jpg")));
    }
}
