//! Present a committed, depth-first snapshot to Kit. Rows are resolved by id
//! because collapsing a subtree changes the visible indices before Core replies.
use crate::Viewer;
use gpui::{Context, Entity, Focusable, SharedString, Window, div, prelude::*};
use gpui_kit::{
    base::{Tree, TreeEvent, TreeItem, TreeState},
    component::{ActiveTheme, scroll::ScrollableElement},
};
use std::collections::HashMap;

pub(crate) struct Outline<T> {
    state: Entity<TreeState>,
    pub rows: HashMap<SharedString, T>,
    pub dirty: bool,
}

pub(super) fn hierarchy(items: impl IntoIterator<Item = (usize, TreeItem)>) -> Vec<TreeItem> {
    let mut roots = Vec::new();
    let mut stack: Vec<(usize, TreeItem)> = Vec::new();
    let finish = |stack: &mut Vec<(usize, TreeItem)>, roots: &mut Vec<TreeItem>| {
        let (_, item) = stack.pop().unwrap();
        if let Some((_, parent)) = stack.last_mut() {
            parent.children.push(item);
        } else {
            roots.push(item);
        }
    };
    for (depth, item) in items {
        while stack.last().is_some_and(|(d, _)| *d >= depth) {
            finish(&mut stack, &mut roots);
        }
        stack.push((depth, item));
    }
    while !stack.is_empty() {
        finish(&mut stack, &mut roots);
    }
    roots
}

impl<T: 'static> Outline<T> {
    pub fn new(
        window: &mut Window,
        cx: &mut Context<Viewer>,
        toggle: fn(&mut Viewer, &SharedString, bool, &mut Window, &mut Context<Viewer>),
    ) -> Self {
        let state = cx.new(|cx| TreeState::new(cx));
        cx.subscribe_in(
            &state,
            window,
            move |view, _, event: &TreeEvent, window, cx| {
                let (TreeEvent::Expanded(id) | TreeEvent::Collapsed(id)) = event;
                toggle(
                    view,
                    id,
                    matches!(event, TreeEvent::Expanded(_)),
                    window,
                    cx,
                );
                cx.notify();
            },
        )
        .detach();
        Self {
            state,
            rows: HashMap::new(),
            dirty: true,
        }
    }
    pub fn replace(
        &mut self,
        entries: impl IntoIterator<Item = (usize, TreeItem, T)>,
        cx: &mut Context<Viewer>,
    ) {
        self.rows.clear();
        let items = hierarchy(entries.into_iter().map(|(depth, item, row)| {
            self.rows.insert(item.id.clone(), row);
            (depth, item)
        }));
        self.state.update(cx, |state, cx| {
            let selected = state.selected_item().map(|i| i.id.clone());
            state.set_items(items, cx);
            state.set_selected_index(selected.as_ref().and_then(|id| state.index_of(id)), cx);
        });
        self.dirty = false;
    }
    pub fn scroll(&self, cx: &gpui::App) -> gpui::UniformListScrollHandle {
        self.state.read(cx).scroll_handle().clone()
    }

    pub fn element(
        &self,
        cx: &Context<Viewer>,
        render: impl Fn(
            &mut Viewer,
            &SharedString,
            &mut Window,
            &mut Context<Viewer>,
        ) -> gpui::AnyElement
        + 'static,
    ) -> gpui::Div {
        let viewer = cx.weak_entity();
        let focus = self.state.read(cx).focus_handle(cx);
        let tree = Tree::new(&self.state)
            .size_full()
            .list_style(gpui::StyleRefinement::default().size_full())
            .item(move |_, entry, status, window, cx| {
                let id = entry.item().id.clone();
                let content = viewer.update(cx, |v, cx| render(v, &id, window, cx)).ok();
                // Nested commands (open, expand, remove) are independent.
                // Keep their click from also toggling the parent tree row.
                div()
                    .id(id)
                    .relative()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .children(content)
                    // Keyboard navigation can move ahead of the open folder or tag.
                    .when(status.is_selected() && focus.is_focused(window), |d| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(cx.theme().radius)
                                .border_1()
                                .border_color(cx.theme().ring),
                        )
                    })
                    .into_any_element()
            });
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(tree)
            .vertical_scrollbar(&self.scroll(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_sibling_order_and_independent_roots() {
        let roots = hierarchy(
            [(0, "a"), (1, "b"), (2, "c"), (1, "d"), (0, "e")]
                .map(|(d, k)| (d, TreeItem::new(k, k))),
        );
        assert_eq!(roots.len(), 2);
        assert_eq!(roots[0].children[0].children[0].id, "c");
        assert_eq!(roots[0].children[1].id, "d");
        assert_eq!(roots[1].id, "e");
    }
}
