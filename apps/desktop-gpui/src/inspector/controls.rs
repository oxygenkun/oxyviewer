//! Shared marking controls. The filter bar narrows the session, the inspector edits visible selections.
use crate::{
    Viewer,
    inspector::management::{Field, Filter, Manage, TagOrder},
    shell::actions::Command,
    ui::components::{button, heading, icon, row},
    ui::theme::*,
};
use gpui::{Div, div, prelude::*, px, rgb};
use gpui_kit::assets::IconName;
use gpui_kit::base::ToggleGroup;
use gpui_kit::component::{
    Disableable, Selectable, Sizable, Theme,
    button::ButtonGroup,
    checkbox::Checkbox,
    radio::{Radio, RadioGroup},
    scroll::ScrollableElement,
};
use oxy_core::contracts::PickLabel;

impl Viewer {
    pub(crate) fn markings(&self, filter: bool, theme: &Theme) -> Div {
        let f = &self.session.filters;
        let marks = self.grid.summary(&self.session);
        let rating = if filter {
            f.minimum
        } else {
            marks.rating.unwrap_or_default()
        };
        let enabled = filter
            || (!self.management.saving
                && marks.count > 0
                && self.session.position().is_some()
                && self.management.draft.is_none());
        let action =
            |edit, choice| Command::Edit(if filter { Manage::Filter(choice) } else { edit });
        let ratings = row().gap_0().w(px(100.)).child(
            gpui_kit::component::rating::Rating::new((
                if filter { "minimum-stars" } else { "stars" },
                usize::from(rating),
            ))
            .value(usize::from(rating))
            .color(rgb(RATING))
            .with_size(px(13.))
            .disabled(!enabled)
            .flex_1()
            .justify_between()
            .on_click(move |&value, window, cx| {
                let n = clicked_rating(rating, value as u8);
                let op = if filter {
                    Manage::Filter(Filter::Minimum(n))
                } else {
                    Manage::Rating(n)
                };
                window.dispatch_action(Box::new(Command::Edit(op)), cx);
            }),
        );
        let group = |id, label| {
            ToggleGroup::new((id, usize::from(filter)))
                .aria_label(self.layout.text(label))
                .flex()
                .items_center()
                .min_w_0()
        };
        let flags = group("flags", "Flag").gap(px(2.)).children(
            [
                (PickLabel::Accepted, "Pick", "✓", COLORS[2].1),
                (PickLabel::Pending, "Hold", "−", COLORS[1].1),
                (PickLabel::Rejected, "Reject", "×", COLORS[0].1),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (p, label, mark, color))| {
                let on = if filter {
                    f.picks.contains(&p)
                } else {
                    marks.pick == Some(p)
                };
                button(
                    (if filter { "filter-flag" } else { "flag" }, i),
                    self.layout.text(label),
                    action(Manage::Pick((!on).then_some(p)), Filter::Pick(p)),
                    enabled,
                )
                .min_w(px(21.))
                .w(px(21.))
                .h(px(24.))
                .toggled(on)
                .child(
                    row()
                        .justify_center()
                        .w(px(14.))
                        .h(px(11.))
                        .rounded(theme.radius_tokens().sm)
                        .border_1()
                        .text_size(BADGE)
                        .line_height(px(10.))
                        .text_color(if on {
                            rgb(color).into()
                        } else {
                            theme.muted_foreground
                        })
                        .border_color(if on {
                            rgb(color).into()
                        } else {
                            theme.muted_foreground
                        })
                        .child(mark),
                )
            }),
        );
        let colors = group("colors", "Color")
            .gap_0()
            .children(COLORS.into_iter().enumerate().map(|(i, (name, swatch))| {
                let on = if filter {
                    f.colors.contains(&name)
                } else {
                    marks.colored(name)
                };
                button(
                    (if filter { "filter-label" } else { "label" }, i),
                    self.layout.text(name),
                    action(Manage::Color((!on).then_some(name)), Filter::Color(name)),
                    enabled,
                )
                .min_w(px(20.))
                .size(px(20.))
                .toggled(on)
                .child(
                    row()
                        .justify_center()
                        .rounded_full()
                        .size(px(15.))
                        .border_1()
                        .border_color(if on { theme.foreground } else { theme.border })
                        .child(div().size(px(11.)).rounded_full().bg(rgb(swatch))),
                )
            }));
        if filter {
            return row()
                .flex_none()
                .gap(px(10.))
                .child(ratings)
                .child(colors)
                .child(flags);
        }
        let line = |label, control: gpui::AnyElement| {
            row()
                .min_h(px(26.))
                .child(
                    div()
                        .w(gpui::rems(3.5))
                        .text_size(CAPTION)
                        .text_color(theme.muted_foreground)
                        .child(self.layout.text(label)),
                )
                .child(control)
        };
        div()
            .when(marks.mixed, |d| {
                d.child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(self.layout.text("Mixed values")),
                )
            })
            .child(line("Rating", ratings.into_any_element()))
            .child(line("Color", colors.into_any_element()))
            .child(line("Flag", flags.into_any_element()))
            .child(
                ButtonGroup::new("tag-order").compact().children(
                    [
                        (TagOrder::Recent, "Recent"),
                        (TagOrder::MostUsed, "Most used"),
                        (TagOrder::Tree, "Tree"),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(i, (order, key))| {
                        let label = self.layout.text(key);
                        button(
                            ("tag-order", i),
                            label,
                            Command::Edit(Manage::Order(order)),
                            true,
                        )
                        .px_1()
                        .selected(self.layout.tag_order == order)
                        .toggled(self.layout.tag_order == order)
                        .child(label)
                    }),
                ),
            )
            .child(self.tag_list(false, enabled))
    }

    fn tag_list(&self, filter: bool, enabled: bool) -> impl IntoElement + use<> {
        let marks = self.grid.summary(&self.session);
        let f = &self.session.filters;
        let mut tags: Vec<_> = self.management.tags.iter().collect();
        if !filter {
            tags.sort_by(|a, b| match self.layout.tag_order {
                TagOrder::Recent => b.last_used_at.cmp(&a.last_used_at),
                TagOrder::MostUsed => b.usage_count.cmp(&a.usage_count),
                TagOrder::Tree => a.path.cmp(&b.path),
            });
        }
        div()
            .overflow_y_scrollbar()
            .id(if filter { "filter-tags" } else { "tags" })
            .h_auto()
            .max_h(px(82.))
            .children(
                tags.into_iter()
                    .filter(|tag| {
                        !self.removing_tag(
                            tag.id,
                            if filter { None } else { self.session.current() },
                        )
                    })
                    .map(|tag| {
                        let id = tag.id;
                        let on = if filter {
                            f.tags.contains(&id)
                        } else {
                            marks.assigned(id)
                        };
                        let i = id as usize;
                        let toggle = Checkbox::new((if filter { "match" } else { "assign" }, i))
                            .small()
                            .checked(on)
                            .indeterminate(!filter && marks.partial(id))
                            .accessibility_label(tag.path.clone())
                            .tooltip(tag.path.clone())
                            .disabled(!enabled)
                            .flex_1()
                            .min_w_0()
                            .py_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .child(tag.path.replace('|', " › ")),
                            )
                            .on_change(move |&next, window, cx| {
                                let edit = if filter {
                                    Manage::Filter(Filter::Tag(id))
                                } else {
                                    Manage::Tag(id, next)
                                };
                                window.dispatch_action(Box::new(Command::Edit(edit)), cx);
                            });
                        row().gap_0().child(toggle).when(!filter, |r| {
                            r.child(
                                button(
                                    ("child-tag", i),
                                    self.layout.text("New child tag"),
                                    Command::Edit(Manage::Edit(Field::Child(tag.id))),
                                    enabled,
                                )
                                .child(icon(IconName::Plus, 13.)),
                            )
                            .child(
                                button(
                                    ("rename-tag", i),
                                    self.layout.text("Rename tag"),
                                    Command::Edit(Manage::Edit(Field::Rename(
                                        tag.id,
                                        tag.parent_id,
                                    ))),
                                    enabled,
                                )
                                .child(icon(IconName::Pencil, 13.)),
                            )
                            .child(
                                button(
                                    ("delete-tag", i),
                                    self.layout.text("Review tag deletion"),
                                    Command::Edit(Manage::DeleteImpact(tag.id)),
                                    enabled,
                                )
                                .child(icon(IconName::Minus, 13.)),
                            )
                        })
                    }),
            )
    }

    pub fn filter_controls(&self, theme: &Theme) -> Div {
        if self.session.len() == 0 {
            return div();
        }
        let ext = self.session.filters.extension.as_ref();
        let title = if (self.management.reading || self.management.cursor < self.session.len())
            && self.session.filters != Default::default()
        {
            self.layout.text("Filtering…")
        } else {
            self.layout.text("Filters")
        };
        div()
            .py_1()
            .border_y_1()
            .border_color(theme.border)
            .child(
                row()
                    .px_1()
                    .child(heading(title))
                    .child(div().flex_1())
                    .child(
                        button(
                            "ext",
                            self.layout.text("Match selected format"),
                            Command::Edit(Manage::Filter(Filter::Extension)),
                            true,
                        )
                        .when(ext.is_some(), |b| b.text_color(theme.primary))
                        .child(
                            ext.cloned()
                                .unwrap_or_else(|| self.layout.text("Type").into()),
                        ),
                    )
                    .child(
                        button(
                            "reset",
                            self.layout.text("Clear all filters"),
                            Command::Edit(Manage::Filter(Filter::Reset)),
                            self.session.filtered(),
                        )
                        .child(icon(IconName::X, 13.)),
                    ),
            )
            .child(self.tag_list(true, true))
    }

    pub fn management_panel(&self, theme: &Theme) -> Div {
        let state = &self.management;
        let selected = self.grid.target_count(&self.session);
        let mut panel = div()
            .py_2()
            .child(
                row()
                    .justify_between()
                    .child(if selected == 1 {
                        heading(self.layout.text("Marking"))
                    } else {
                        div().child(self.layout.selected(selected))
                    })
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .text_size(CAPTION)
                            .child(if state.saving {
                                self.layout.text("Saving…")
                            } else {
                                self.layout.text("Writes XMP")
                            }),
                    ),
            )
            .when_some(state.notice.clone(), |d, msg| {
                d.child(div().text_color(theme.primary).child(msg))
            });
        if let Some((tag, impact)) = &state.deletion {
            let message = if self.layout.chinese {
                format!(
                    "删除“{}”及子标签？将从 {} 张照片移除 {} 个标签，3 秒内可撤销。",
                    tag.path, impact.asset_count, impact.tag_count
                )
            } else {
                format!(
                    "Delete “{}” and its children? This removes {} tag(s) from {} photos. You have 3 seconds to undo.",
                    tag.path, impact.tag_count, impact.asset_count
                )
            };
            return panel.child(div().py_2().child(message)).child(
                row()
                    .justify_end()
                    .child(
                        button(
                            "keep-tags",
                            self.layout.text("Cancel"),
                            Command::Edit(Manage::Cancel),
                            true,
                        )
                        .px_2()
                        .child(self.layout.text("Cancel")),
                    )
                    .child(
                        button(
                            "delete-tags",
                            self.layout.text("Delete tags"),
                            Command::Edit(Manage::ConfirmDelete),
                            true,
                        )
                        .px_2()
                        .text_color(theme.danger)
                        .child(self.layout.text("Delete tags")),
                    ),
            );
        }
        if let Some((field, _)) = &state.draft {
            let needle = state.draft.as_ref().unwrap().1.trim().to_lowercase();
            return panel
                .child(heading(match field {
                    Field::Tag => self.layout.text("New tag"),
                    Field::Child(_) => self.layout.text("New child tag"),
                    Field::Rename(..) => self.layout.text("Rename tag"),
                    _ => self.layout.text("Edit field"),
                }))
                .child(div().py_2().child(self.field()))
                .when(*field == Field::Tag && !needle.is_empty(), |d| {
                    d.children(
                        state
                            .tags
                            .iter()
                            .filter(|t| {
                                t.path.to_lowercase().contains(&needle)
                                    && !self.removing_tag(t.id, self.session.current())
                            })
                            .take(6)
                            .enumerate()
                            .map(|(i, tag)| {
                                button(
                                    ("tag-candidate", i),
                                    tag.path.clone(),
                                    Command::Edit(Manage::AssignCandidate(tag.id)),
                                    !state.saving,
                                )
                                .w_full()
                                .justify_start()
                                .child(div().truncate().child(tag.path.replace('|', " › ")))
                            }),
                    )
                })
                .when(matches!(field, Field::Tag | Field::Child(_)), |d| {
                    d.child(
                        div()
                            .py_1()
                            .text_color(theme.muted_foreground)
                            .child(self.layout.text("Use / for levels. Save assigns the tag.")),
                    )
                })
                .when_some(
                    if let Field::Rename(id, parent) = field {
                        Some((*id, *parent))
                    } else {
                        None
                    },
                    |d, (id, parent)| {
                        let prefix = state
                            .tags
                            .iter()
                            .find(|t| t.id == id)
                            .map(|t| format!("{}|", t.path));
                        let options =
                            std::iter::once((None, self.layout.text("Top level").to_owned()))
                                .chain(
                                    state
                                        .tags
                                        .iter()
                                        .filter(|t| {
                                            t.id != id
                                                && !prefix
                                                    .as_ref()
                                                    .is_some_and(|p| t.path.starts_with(p))
                                        })
                                        .map(|t| (Some(t.id), t.path.replace('|', " › "))),
                                );
                        let options: Vec<_> = options.collect();
                        let ids: Vec<_> = options.iter().map(|(id, _)| *id).collect();
                        let radios = RadioGroup::vertical("move-tag")
                            .selected_index(ids.iter().position(|id| *id == parent))
                            .disabled(state.saving)
                            .children(options.into_iter().map(|(id, label)| {
                                Radio::new(format!("tag-parent-{id:?}"))
                                    .accessibility_label(label.clone())
                                    .tooltip(label.clone())
                                    .child(div().flex_1().truncate().child(label))
                            }))
                            .on_change(move |&i, window, cx| {
                                if let Some(&id) = ids.get(i) {
                                    window.dispatch_action(
                                        Box::new(Command::Edit(Manage::Parent(id))),
                                        cx,
                                    );
                                }
                            });
                        d.child(heading(self.layout.text("Move under"))).child(
                            div()
                                .overflow_y_scrollbar()
                                .id("tag-parents")
                                .h_auto()
                                .max_h(px(108.))
                                .child(radios),
                        )
                    },
                )
                .child(
                    row()
                        .justify_end()
                        .child(
                            button(
                                "cancel",
                                self.layout.text("Cancel"),
                                Command::Edit(Manage::Cancel),
                                !state.saving,
                            )
                            .px_2()
                            .child(self.layout.text("Cancel")),
                        )
                        .child(
                            button(
                                "save",
                                self.layout.text("Save"),
                                Command::Edit(Manage::Save),
                                !state.saving,
                            )
                            .px_2()
                            .text_color(theme.primary)
                            .child(self.layout.text("Save")),
                        ),
                );
        }
        panel = panel.child(self.markings(false, theme));
        if let Some(Ok(details)) = &self.details {
            if selected == 1 {
                let keywords: std::collections::BTreeSet<_> = details
                    .embedded_keywords
                    .iter()
                    .chain(&details.embedded_hierarchical_keywords)
                    .cloned()
                    .collect();
                if !keywords.is_empty() {
                    panel = panel
                        .child(heading(self.layout.text("Embedded keywords")))
                        .child(
                            div()
                                .text_size(CAPTION)
                                .text_color(theme.muted_foreground)
                                .child(keywords.into_iter().collect::<Vec<_>>().join(" · ")),
                        );
                }
            }
            let enabled = !state.saving && self.session.position().is_some();
            for (i, (field, label)) in [
                (Field::Tag, self.layout.text("+ New tag")),
                (Field::Title, self.layout.text("Title")),
                (Field::Description, self.layout.text("Description")),
                (Field::Creator, self.layout.text("Creator")),
                (Field::Copyright, self.layout.text("Copyright")),
            ]
            .into_iter()
            .enumerate()
            {
                let text = if selected > 1 && field != Field::Tag {
                    self.layout.text("Edit selected photos")
                } else {
                    field.text(&details.metadata)
                };
                panel = panel.child(
                    button(
                        ("field", i),
                        label,
                        Command::Edit(Manage::Edit(field)),
                        enabled,
                    )
                    .w_full()
                    .justify_start()
                    .px_1()
                    .child(div().text_color(theme.muted_foreground).child(label))
                    .child(div().flex_1().min_w_0().truncate().child(text.to_string()))
                    .when(field != Field::Tag, |b| {
                        b.child(
                            icon(IconName::ChevronRight, 13.).text_color(theme.muted_foreground),
                        )
                    }),
                );
            }
        }
        panel
    }
}

// Kit emits one less than the clicked index for a filled star. Desktop
// toggles the current value off and otherwise uses the clicked index.
fn clicked_rating(current: u8, kit_value: u8) -> u8 {
    if kit_value >= current {
        kit_value
    } else if kit_value + 1 == current {
        0
    } else {
        kit_value + 1
    }
}

#[cfg(test)]
mod tests {
    use super::clicked_rating;
    #[test]
    fn stars_set_the_clicked_value_or_clear_the_current_one() {
        for current in 0..=5 {
            for star in 1..=5 {
                let emitted = if star <= current { star - 1 } else { star };
                assert_eq!(
                    clicked_rating(current, emitted),
                    if star == current { 0 } else { star }
                );
            }
        }
    }
}
