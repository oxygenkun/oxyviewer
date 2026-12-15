//! The inspector displays the selection's tags. Only the chip action targets one photo.
mod presentation;

use super::management::{Manage, TagOrder, Write};
use crate::{Viewer, shell::actions::Command, workspace::Layout};
use gpui::{App, Context, Entity, SharedString, UniformListScrollHandle, Window, prelude::*};
use gpui_kit::component::{
    input::{InputEvent, InputState},
    select::{SelectItem, SelectState},
};
use oxy_core::contracts::CustomTag;
use std::collections::{HashMap, HashSet};

pub(crate) struct Picker {
    pub(crate) search: Entity<InputState>,
    people: Option<Result<HashSet<i64>, String>>,
    candidates: Vec<usize>,
    scroll: UniformListScrollHandle,
    form: Option<Form>,
}

enum Form {
    Rename(i64, Entity<InputState>),
    Move(i64, Entity<SelectState<Vec<Parent>>>),
}

#[derive(Clone)]
struct Parent {
    id: Option<i64>,
    label: SharedString,
}

impl SelectItem for Parent {
    type Value = Option<i64>;
    fn value(&self) -> &Self::Value {
        &self.id
    }
    fn title(&self) -> SharedString {
        self.label.clone()
    }
}

fn display(path: &str) -> String {
    path.replace('|', " › ")
}

fn normalized(query: &str) -> String {
    query
        .split(['/', '|', '\\'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("|")
}

fn can_create(tags: &[CustomTag], path: &str) -> bool {
    let path = path.to_lowercase();
    !path.is_empty()
        && !tags.iter().any(|t| {
            t.path.to_lowercase() == path || !path.contains('|') && t.name.to_lowercase() == path
        })
}

fn person_tags(tags: &[CustomTag], bound: &HashSet<i64>) -> HashSet<i64> {
    let mut children = HashMap::<_, Vec<_>>::new();
    let mut pending = Vec::new();
    for t in tags {
        if bound.contains(&t.id)
            || matches!(t.name.trim().to_lowercase().as_str(), "人物" | "people")
        {
            pending.push(t.id);
        }
        if let Some(parent) = t.parent_id {
            children.entry(parent).or_default().push(t.id);
        }
    }
    let mut ids = HashSet::new();
    while let Some(id) = pending.pop() {
        if ids.insert(id)
            && let Some(more) = children.remove(&id)
        {
            pending.extend(more);
        }
    }
    ids
}

fn embedded_only<'a>(
    tags: &[&CustomTag],
    keywords: &'a [String],
    hierarchy: &'a [String],
) -> Vec<&'a str> {
    let paths: HashSet<_> = tags.iter().map(|t| t.path.to_lowercase()).collect();
    let leaves: HashSet<_> = tags
        .iter()
        .map(|t| t.name.to_lowercase())
        .chain(
            hierarchy
                .iter()
                .filter_map(|s| s.rsplit('|').next())
                .map(str::to_lowercase),
        )
        .collect();
    let mut seen = HashSet::new();
    hierarchy
        .iter()
        .filter(|p| !paths.contains(&p.to_lowercase()))
        .chain(
            keywords
                .iter()
                .filter(|k| !leaves.contains(&k.to_lowercase())),
        )
        .filter(|p| seen.insert(p.to_lowercase()))
        .map(String::as_str)
        .collect()
}

fn candidates(
    tags: &[CustomTag],
    query: &str,
    layout: Layout,
    people: Option<&HashSet<i64>>,
) -> Vec<usize> {
    let hidden = if layout.show_person_tags {
        HashSet::new()
    } else if let Some(bound) = people {
        person_tags(tags, bound)
    } else {
        return vec![];
    };
    let needle = normalized(query).to_lowercase();
    let mut rows: Vec<_> = tags
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            !hidden.contains(&t.id)
                && (needle.is_empty() || t.path.to_lowercase().contains(&needle))
        })
        .map(|(i, _)| i)
        .collect();
    let names = crate::browsing::name_collator(layout.chinese);
    rows.sort_by(|&a, &b| {
        let (a, b) = (&tags[a], &tags[b]);
        match layout.tag_order {
            TagOrder::Recent => b
                .last_used_at
                .unwrap_or_default()
                .cmp(&a.last_used_at.unwrap_or_default()),
            TagOrder::MostUsed => b
                .usage_count
                .unwrap_or_default()
                .cmp(&a.usage_count.unwrap_or_default()),
            TagOrder::Tree => std::cmp::Ordering::Equal,
        }
        .then_with(|| {
            let mut left = a.path.split('|');
            let mut right = b.path.split('|');
            loop {
                match (left.next(), right.next()) {
                    (Some(x), Some(y)) => {
                        let order = names.compare(x, y);
                        if !order.is_eq() {
                            break order;
                        }
                    }
                    (x, y) => break x.is_some().cmp(&y.is_some()).then(a.id.cmp(&b.id)),
                }
            }
        })
    });
    rows
}

impl Viewer {
    pub(super) fn show_tag_hint(&mut self, hint: String, cx: &mut Context<Self>) {
        let timer = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(8))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.management.tag_hint = None;
                cx.notify();
            });
        });
        self.management.tag_hint = Some((hint, timer));
    }

    pub(crate) fn open_tag_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finding = false;
        self.input = None;
        let label = self.layout.text("Search/Create tags");
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(label)
                .default_value(self.management.tag_query.clone())
        });
        cx.subscribe(&search, |view, editor, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(picker) = &mut view.management.picker
                && picker.search == editor
            {
                view.management.tag_query = editor.read(cx).value().to_string();
                picker.scroll = Default::default();
                view.refresh_picker();
                cx.notify();
            }
        })
        .detach();
        self.management.picker = Some(Picker {
            search: search.clone(),
            people: None,
            scroll: Default::default(),
            candidates: Vec::new(),
            form: None,
        });
        self.refresh_picker();
        search.update(cx, |s, cx| s.focus(window, cx));
        self.run_worker(
            "gpui-tag-people",
            |app| {
                Ok(app
                    .person_service
                    .catalog()?
                    .into_iter()
                    .filter_map(|p| p.tag_id)
                    .collect())
            },
            move |view, result, _| {
                if let Some(picker) = &mut view.management.picker
                    && picker.search == search
                {
                    picker.people = Some(result);
                    view.refresh_picker();
                }
            },
            cx,
        );
    }

    pub(crate) fn refresh_picker(&mut self) {
        if let Some(picker) = &self.management.picker {
            let mut rows = candidates(
                &self.management.tags,
                &self.management.tag_query,
                self.layout,
                picker.people.as_ref().and_then(|r| r.as_ref().ok()),
            );
            rows.retain(|&i| !self.removing_tag(self.management.tags[i].id, None));
            if let Some(picker) = &mut self.management.picker {
                picker.candidates = rows;
            }
        }
    }

    pub(super) fn can_create_tag(&self) -> bool {
        self.management.picker.is_some()
            && self.management.tags_loaded
            && self.management.tag_error.is_none()
            && can_create(
                &self.management.tags,
                &normalized(&self.management.tag_query),
            )
    }

    pub(super) fn edit_tag(
        &mut self,
        id: i64,
        moving: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = &mut self.management.picker else {
            return;
        };
        let Some(tag) = self.management.tags.iter().find(|t| t.id == id) else {
            return;
        };
        self.management.notice = None;
        picker.form = Some(if moving {
            let prefix = format!("{}|", tag.path);
            let options: Vec<_> = std::iter::once(Parent {
                id: None,
                label: self.layout.text("Top level").into(),
            })
            .chain(
                self.management
                    .tags
                    .iter()
                    .filter(|t| t.id != id && !t.path.starts_with(&prefix))
                    .map(|t| Parent {
                        id: Some(t.id),
                        label: display(&t.path).into(),
                    }),
            )
            .collect();
            let select = cx.new(|cx| {
                let mut state = SelectState::new(options, None, window, cx);
                state.set_selected_value(&tag.parent_id, window, cx);
                state
            });
            select.update(cx, |s, cx| s.focus(window, cx));
            Form::Move(id, select)
        } else {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(tag.name.clone()));
            cx.subscribe_in(
                &input,
                window,
                |view, editor, event: &InputEvent, window, cx| {
                    let form = view
                        .management
                        .picker
                        .as_ref()
                        .and_then(|p| p.form.as_ref());
                    if !matches!(form, Some(Form::Rename(_, input)) if input == editor) {
                        return;
                    }
                    match event {
                        InputEvent::Change => cx.notify(),
                        InputEvent::PressEnter { .. } if !editor.read(cx).is_composing() => {
                            view.run(&Command::Edit(Manage::SaveTag), window, cx);
                        }
                        _ => {}
                    }
                },
            )
            .detach();
            input.update(cx, |s, cx| {
                s.set_selected_range(0..tag.name.len(), cx);
                s.focus(window, cx);
            });
            Form::Rename(id, input)
        });
    }

    pub(super) fn tag_form_write(&self, cx: &App) -> Option<Write> {
        let form = self.management.picker.as_ref()?.form.as_ref()?;
        let tag = |id| self.management.tags.iter().find(|t| t.id == id);
        match form {
            Form::Rename(id, input) => {
                let name = input.read(cx).value();
                (!name.trim().is_empty()).then_some(Write::Rename(
                    *id,
                    tag(*id)?.parent_id,
                    name.to_string(),
                ))
            }
            Form::Move(id, select) => Some(Write::Rename(
                *id,
                *select.read(cx).selected_value()?,
                tag(*id)?.name.clone(),
            )),
        }
    }

    pub(super) fn cancel_tag_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = &mut self.management.picker {
            picker.form = None;
            self.management.notice = None;
            picker.search.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    pub(super) fn finish_tag_edit(
        &mut self,
        search: &Entity<InputState>,
        creation: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(picker) = &mut self.management.picker
            && picker.search == *search
        {
            picker.form = None;
            if creation {
                self.management.tag_query.clear();
                self.refresh_picker();
            }
            cx.with_window(cx.entity_id(), |window, cx| {
                search.update(cx, |s, cx| {
                    if creation {
                        s.set_value("", window, cx);
                    }
                    s.focus(window, cx);
                });
            });
        }
    }
}

#[cfg(feature = "quality-check")]
impl Picker {
    pub(crate) fn candidate_count(&self) -> usize {
        self.candidates.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(id: i64, parent_id: Option<i64>, path: &str) -> CustomTag {
        CustomTag {
            id,
            parent_id,
            name: path.rsplit('|').next().unwrap().to_owned(),
            path: path.to_owned(),
            sort_order: 0,
            last_used_at: None,
            usage_count: None,
        }
    }

    #[test]
    fn tree_groups_numeric_siblings_and_breaks_usage_ties_by_path() {
        let mut tags = [
            tag(1, None, "Trip 10"),
            tag(2, None, "Trip 2"),
            tag(3, Some(2), "Trip 2|Coast"),
            tag(4, None, "Trip 20"),
        ];
        tags[3].last_used_at = Some(12);
        tags[0].usage_count = Some(8);
        let mut layout = Layout::default();
        let people = HashSet::new();
        let order = |layout| candidates(&tags, "", layout, Some(&people));
        assert_eq!(layout.tag_order, TagOrder::Tree);
        assert_eq!(order(layout), [1, 2, 0, 3]);
        layout.tag_order = TagOrder::Recent;
        assert_eq!(order(layout), [3, 1, 2, 0]);
        layout.tag_order = TagOrder::MostUsed;
        assert_eq!(order(layout), [0, 1, 2, 3]);
        assert_eq!(candidates(&tags, "triP 2 / CO", layout, Some(&people)), [2]);
        for value in [" | / ", "trip 2 \\ coast", "coast"] {
            assert!(!can_create(&tags, &normalized(value)));
        }
        assert!(can_create(&tags, &normalized("Trip 10 / Coast")));
    }

    #[test]
    fn people_stay_hidden_until_mappings_arrive_and_setting_survives_restart() {
        let tags = [
            tag(1, Some(2), "People|A"),
            tag(2, None, "People"),
            tag(3, None, "Travel"),
            tag(4, Some(3), "Travel|Alice"),
            tag(5, Some(4), "Travel|Alice|Work"),
            tag(6, None, "人物"),
        ];
        let bound = HashSet::from([4]);
        let mut layout = Layout::default();
        assert!(candidates(&tags, "", layout, None).is_empty());
        assert_eq!(candidates(&tags, "", layout, Some(&bound)), [2]);
        assert!(candidates(&tags, "Alice", layout, Some(&bound)).is_empty());
        assert!(!can_create(&tags, "alice"));
        layout.show_person_tags = true;
        layout.tag_order = TagOrder::Recent;
        let saved = serde_json::to_string(&layout).unwrap();
        let restored: Layout = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.tag_order, TagOrder::Recent);
        assert_eq!(candidates(&tags, "Alice", restored, None), [3, 4]);
    }

    #[test]
    fn embedded_chips_prefer_full_paths_without_hiding_a_distinct_branch() {
        let coast = tag(1, None, "Travel|Coast");
        let flat = ["COAST", "park", "Night", "night"].map(String::from);
        let tree = ["travel|coast", "Home|Coast", "City|Park"].map(String::from);
        assert_eq!(
            embedded_only(&[&coast], &flat, &tree),
            ["Home|Coast", "City|Park", "Night"]
        );
    }
}
