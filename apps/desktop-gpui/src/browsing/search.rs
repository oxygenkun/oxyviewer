//! Keep the raw composition string intact. Only a final, whitespace-delimited
//! hash starts a tag search, so camera filenames such as IMG#001 still work.
use crate::{
    Viewer,
    shell::actions::Command,
    ui::components::{button, choice, icon, popup, row},
    ui::theme::*,
    workspace::Columns,
};
use gpui::{App, Context, SharedString, Window, div, prelude::*, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, IndexPath,
    button::ButtonGroup,
    list::{List, ListDelegate, ListItem, ListState},
    scroll::ScrollableElement,
};

pub fn split(text: &str) -> (&str, Option<&str>) {
    if let Some((name, tag)) = text.rsplit_once('#')
        && (name.is_empty() || name.ends_with(char::is_whitespace))
    {
        return (name.trim_end(), Some(tag));
    }
    (text, None)
}

#[derive(Default)]
pub struct Search {
    pub cursor: Option<i64>,
    pub pending_token: Option<i64>,
    matches: Option<gpui::Entity<ListState<Suggestions>>>,
    recent: Vec<i64>,
}

// Keep the composing field focused. The list has no second query editor.
#[derive(Default)]
struct Suggestions {
    items: Vec<(i64, SharedString)>,
    selected: Option<IndexPath>,
}

impl ListDelegate for Suggestions {
    type Item = ListItem;
    fn items_count(&self, _: usize, _: &App) -> usize {
        self.items.len()
    }
    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let (id, path) = self.items.get(ix.row)?;
        Some(
            ListItem::new(("suggestion", *id as usize))
                .h(px(28.))
                .px_2()
                .accessibility_label(path.clone())
                .text_size(BODY)
                .py_0()
                .child(
                    row()
                        .child("#")
                        .child(div().min_w_0().flex_1().truncate().child(path.clone())),
                ),
        )
    }
    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix;
    }
    fn item_accessibility_label(&self, ix: IndexPath, _: &App) -> Option<SharedString> {
        Some(self.items.get(ix.row)?.1.clone())
    }
    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        if let Some((id, _)) = self.selected.and_then(|ix| self.items.get(ix.row)) {
            window.dispatch_action(Box::new(Command::SearchTag(*id)), cx);
        }
    }
}

impl Viewer {
    pub(crate) fn prepare_suggestions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.finding || self.operations.open || self.settings.open {
            self.management.search.matches = None;
            return;
        }
        let ids = self.suggestions();
        if ids.is_empty() {
            self.management.search.matches = None;
            return;
        }
        let search = &mut self.management.search;
        let selection = ids
            .iter()
            .position(|id| Some(*id) == search.cursor)
            .map(IndexPath::new);
        let tags = &self.management.tags;
        let paths: std::collections::HashMap<_, _> =
            tags.iter().map(|tag| (tag.id, tag.path.as_str())).collect();
        let items = ids
            .into_iter()
            .filter_map(|id| Some((id, SharedString::from(paths.get(&id)?.replace('|', " › ")))))
            .collect::<Vec<_>>();
        let list = search.matches.get_or_insert_with(|| {
            cx.new(|cx| ListState::new(Suggestions::default(), window, cx).searchable(false))
        });
        let current = list.read(cx);
        if current.delegate().items != items || current.selected_index() != selection {
            list.update(cx, |state, cx| {
                state.delegate_mut().items = items;
                state.set_selected_index(selection, window, cx);
                state.scroll_to_item(
                    selection.unwrap_or_else(|| IndexPath::new(0)),
                    gpui::ScrollStrategy::Center,
                    window,
                    cx,
                );
            });
        }
    }

    pub fn suggestions(&self) -> Vec<i64> {
        let (file, needle) = split(&self.session.query);
        let tags = &self.management.tags;
        let selected = &self.session.filters.tags;
        if let Some(needle) = needle {
            let needle = needle.trim().to_lowercase();
            tags.iter()
                .filter(|tag| {
                    !self.removing_tag(tag.id, None) && !selected.contains(&tag.id) && {
                        let path = tag.path.to_lowercase();
                        path.contains(&needle) || path.replace('|', " › ").contains(&needle)
                    }
                })
                .map(|tag| tag.id)
                .collect()
        } else if file.is_empty() {
            self.management
                .search
                .recent
                .iter()
                .copied()
                .filter(|id| {
                    !self.removing_tag(*id, None)
                        && !selected.contains(id)
                        && tags.iter().any(|t| t.id == *id)
                })
                .collect()
        } else {
            Vec::new()
        }
    }
    pub(crate) fn search_tag_path(&self, id: i64) -> String {
        self.management
            .tags
            .iter()
            .find(|t| t.id == id)
            .map_or_else(|| format!("#{id}"), |t| t.path.replace('|', " › "))
    }

    pub fn search_tag(&mut self, id: i64) {
        let tags = &mut self.session.filters.tags;
        if tags.contains(&id) {
            tags.retain(|&i| i != id);
            if tags.is_empty() {
                self.session.filters.any = false;
            }
        } else if self.management.tags.iter().any(|tag| tag.id == id) {
            tags.push(id);
            let recent = &mut self.management.search.recent;
            recent.retain(|&i| i != id);
            recent.insert(0, id);
            recent.truncate(6);
        }
        self.grid.shown = true;
        self.input = Default::default();
        self.filter(split(&self.session.query).0.to_owned());
    }
    pub fn search_popup(
        &self,
        cols: Columns,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement + use<> {
        let list = self.management.search.matches.as_ref();
        let count = list.map_or(0, |l| l.read(cx).delegate().items.len());
        let selected = &self.session.filters.tags;
        let path = |id| self.search_tag_path(id);
        let any = self.session.filters.any;
        let width = cols.search_width().max(240.).min(cols.center - 16.);
        let mut panel = popup(cx.theme()).w(px(width)).p_2().text_size(BODY);
        if !selected.is_empty() {
            panel = panel
                .child(
                    row()
                        .child(div().flex_1().child(self.layout.text("Selected tags")))
                        .child(ButtonGroup::new("match-mode").compact().children(
                            [false, true].into_iter().enumerate().map(|(i, v)| {
                                let label = self.layout.text(if v { "Any" } else { "All" });
                                choice(
                                    button(("tag-mode", i), label, Command::TagMode(v), true),
                                    any == v,
                                )
                                .px_2()
                                .child(label)
                            }),
                        )),
                )
                .child(
                    div()
                        .overflow_y_scrollbar()
                        .id("selected-tags")
                        .h_auto()
                        .max_h(px(56.))
                        .children(selected.iter().map(|&id| {
                            button(
                                ("remove-token", id as usize),
                                path(id),
                                Command::SearchTag(id),
                                true,
                            )
                            .toggled(self.management.search.pending_token == Some(id))
                            .when(self.management.search.pending_token == Some(id), |b| {
                                b.bg(cx.theme().list_active)
                            })
                            .w_full()
                            .px_2()
                            .text_color(cx.theme().primary)
                            .child(div().flex_1().min_w_0().truncate().child(path(id)))
                            .child(icon(IconName::X, 13.))
                        })),
                );
        }
        if let Some(error) = &self.management.tag_error {
            return panel.child(
                row()
                    .child(
                        div()
                            .truncate()
                            .flex_1()
                            .child(self.layout.text("Could not load tags")),
                    )
                    .child(
                        button(
                            "retry-search-tags",
                            error.clone(),
                            Command::RetrySearchTags,
                            true,
                        )
                        .px_2()
                        .child(self.layout.text("Retry")),
                    ),
            );
        }
        let matching = split(&self.session.query).1.is_some();
        panel = panel.child(
            div()
                .py_1()
                .px_2()
                .text_color(cx.theme().muted_foreground)
                .child(self.layout.text(match (matching, count == 0) {
                    (true, true) => "No matching tags",
                    (true, false) => "Matching tags",
                    (false, true) => "Type # to search tags",
                    (false, false) => "Recent tags",
                })),
        );
        panel.when_some(list.filter(|_| count > 0), |panel, list| {
            panel.child(
                div()
                    .w_full()
                    .h(px(count.min(5) as f32 * 28.))
                    .child(List::new(list)),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tag_fragment_requires_a_boundary_and_keeps_unicode_names() {
        assert_eq!(split("海岸  #人物"), ("海岸", Some("人物")));
        assert_eq!(split("#"), ("", Some("")));
        assert_eq!(split("IMG#001"), ("IMG#001", None));
        assert_eq!(split("hello #tag#name"), ("hello #tag#name", None));
    }
}
