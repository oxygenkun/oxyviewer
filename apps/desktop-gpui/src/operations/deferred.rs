//! Undo cancels admission. A committed filesystem operation is never replayed.
use super::{Action, Task};
use crate::{
    Viewer,
    inspector::management::{Write, WriteOrigin},
    shell::actions::Command,
    ui::{
        components::{command_button, icon},
        theme::{BODY, CAPTION, STATUS},
    },
};
use gpui::{Animation, AnimationExt, Context, Div, FontWeight, Pixels, Size, div, prelude::*, px};
use gpui_kit::{
    assets::IconName,
    base::{Toast, ToastTransitionStatus},
    component::{ActiveTheme, Theme, scroll::ScrollableElement},
};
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
    fn can_undo(&self, now: Instant) -> bool {
        now < self.deadline
    }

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
    failures: Vec<(usize, String)>,
}

impl PendingWrites {
    fn undo(&mut self, id: usize, now: Instant) -> Option<Removal> {
        let index = self
            .items
            .iter()
            .position(|p| p.id == id && p.can_undo(now))?;
        Some(self.items.remove(index).removal)
    }

    pub(super) fn dismiss_failure(&mut self, id: usize) {
        self.failures.retain(|(failed, _)| *failed != id);
    }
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
                    format!("已移除 {} 张照片", paths.len())
                } else if paths.len() == 1 {
                    "1 photo removed".into()
                } else {
                    format!("{} photos removed", paths.len())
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
                let path = tag.path.replace('|', " › ");
                if self.layout.chinese {
                    format!("已删除标签“{path}”及其子标签")
                } else {
                    format!("Deleted tag “{path}” and its children")
                }
            }
            Removal::Assignment(id, _) => {
                tags.insert(*id);
                let Some(tag) = self.management.tags.iter().find(|t| t.id == *id) else {
                    return;
                };
                let path = tag.path.replace('|', " › ");
                if self.layout.chinese {
                    format!("已从图片移除标签“{path}”")
                } else {
                    format!("Removed tag “{path}” from this photo")
                }
            }
        };
        let queue = &mut self.operations.pending;
        queue.serial += 1;
        let id = queue.serial;
        let request = Pending {
            id,
            deadline: cx.background_executor().now() + WINDOW,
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
            cx.background_executor().timer(WINDOW).await;
            // Hide the action at expiry even when another write delays admission.
            let mut expired = false;
            while let Ok(true) = this.update(cx, |view, cx| {
                let retry = view.commit_removal(id, cx);
                if retry && !expired {
                    expired = true;
                    cx.notify();
                }
                retry
            }) {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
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
            || self.operations.pending.items[i].can_undo(cx.background_executor().now())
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
                self.write_frozen(
                    Write::Delete(tag, impact),
                    Vec::new(),
                    WriteOrigin::Removal(id),
                    cx,
                );
            }
            Removal::Assignment(tag, path) => {
                self.write_frozen(
                    Write::Tag(tag, false),
                    vec![path],
                    WriteOrigin::Removal(id),
                    cx,
                );
            }
        }
        cx.notify();
        false
    }

    pub(super) fn undo_removal(&mut self, id: usize, now: Instant) {
        if let Some(Removal::Photos(paths, _)) = self.operations.pending.undo(id, now) {
            for p in paths {
                self.session.hidden.remove(&p);
            }
            self.session.filter(self.session.query.clone());
        }
        self.refresh_picker();
    }

    pub(crate) fn removal_failed(&mut self, id: usize, message: String) {
        self.operations.pending.failures.push((id, message));
    }

    pub(crate) fn removal_toasts(&self, size: Size<Pixels>, cx: &gpui::App) -> Option<Div> {
        let queue = &self.operations.pending;
        let now = cx.background_executor().now();
        let theme = cx.theme();
        let mut pending = queue.items.iter().filter(|p| p.can_undo(now)).peekable();
        if queue.failures.is_empty() && pending.peek().is_none() {
            return None;
        }
        // Keep each Undo visible without reserving space in the photo viewport.
        let inset = px(10.);
        let stack = div()
            .id("removal-toasts")
            .flex()
            .flex_col()
            .gap(px(8.))
            .max_h((size.height - px(STATUS) - inset * 2.).max(px(0.)))
            .overflow_y_scrollbar()
            .children(
                queue
                    .failures
                    .iter()
                    .map(|(id, message)| self.removal_toast(*id, message, false, theme)),
            )
            .children(pending.map(|p| self.removal_toast(p.id, &p.label, true, theme)));
        Some(
            div()
                .absolute()
                .right(inset)
                .bottom(px(STATUS + 8.))
                .w((size.width - inset * 2.).clamp(px(0.), px(384.)))
                .child(stack),
        )
    }

    fn removal_toast(&self, id: usize, message: &str, pending: bool, theme: &Theme) -> Toast {
        let (glyph, color, label, action) = if pending {
            (
                IconName::Undo2,
                theme.primary,
                self.layout.text("Undo"),
                Action::Undo(id),
            )
        } else {
            (
                IconName::TriangleAlert,
                theme.danger,
                self.layout.text("Cancel"),
                Action::DismissFailure(id),
            )
        };
        Toast::new(("removal", id))
            .transition_status(ToastTransitionStatus::Present)
            .relative()
            .occlude()
            .flex()
            .flex_none()
            .items_center()
            .w_full()
            .gap(px(10.))
            .p(px(10.))
            .pl(px(14.))
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_size(BODY)
            .font_weight(FontWeight::MEDIUM)
            .child(icon(glyph, 16.).text_color(color))
            .child(div().flex_1().min_w_0().child(message.to_owned()))
            .child(
                command_button(
                    ("removal-action", id),
                    label.into(),
                    Command::File(action),
                    true,
                )
                .px_2()
                .child(
                    div()
                        .text_size(CAPTION)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(label),
                ),
            )
            .when(pending, |card| {
                card.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_2()
                        .right_2()
                        .h(px(1.))
                        .bg(color)
                        .with_animation(
                            ("undo-countdown", id),
                            Animation::new(WINDOW).with_max_fps(15.),
                            |line, t| line.opacity(1. - t),
                        ),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_expires_per_request_even_when_submission_is_busy() {
        let now = Instant::now();
        let mut queue = PendingWrites::default();
        for (id, deadline) in [(1, now), (2, now + WINDOW)] {
            queue.items.push(Pending {
                id,
                deadline,
                removal: Removal::Photos(vec![format!("{id}.jpg").into()], true),
                tags: HashSet::new(),
                label: String::new(),
            });
        }
        assert!(queue.undo(1, now).is_none());
        assert!(queue.undo(2, now).is_some());
        assert!(queue.undo(2, now).is_none());
        assert_eq!(queue.items.len(), 1);
        assert_eq!(queue.items[0].id, 1);
    }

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
