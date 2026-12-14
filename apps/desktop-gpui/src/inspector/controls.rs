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
    button::{ButtonGroup, ButtonVariant, ButtonVariants},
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
        let ratings = Stars {
            filter,
            rating,
            enabled,
            chinese: self.layout.chinese,
        };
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
                        .when(on, |d| d.bg(gpui::Hsla::from(rgb(color)).opacity(0.35)))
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
                .with_variant(ButtonVariant::Text)
                .toggled(on)
                .child(
                    row()
                        .justify_center()
                        .rounded_full()
                        .size(px(15.))
                        .border_1()
                        .border_color(if on {
                            theme.foreground
                        } else {
                            theme.transparent
                        })
                        .when(!on && enabled, |d| {
                            d.hover(|s| s.border_color(theme.muted_foreground))
                        })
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
            .child(line(
                "Color",
                colors
                    .when(
                        COLORS.iter().any(|(name, _)| marks.colored(name)),
                        |group| {
                            group.child(
                                button(
                                    "clear-color",
                                    self.layout.text("Clear color label"),
                                    Command::Edit(Manage::Color(None)),
                                    enabled,
                                )
                                .min_w(px(18.))
                                .size(px(18.))
                                .child(icon(IconName::X, 11.)),
                            )
                        },
                    )
                    .into_any_element(),
            ))
            .child(line("Flag", flags.into_any_element()))
            .child({
                let open = self.management.tags_open;
                let assigned = self
                    .management
                    .tags
                    .iter()
                    .filter(|tag| {
                        marks.assigned(tag.id) && !self.removing_tag(tag.id, self.session.current())
                    })
                    .map(|tag| tag.path.replace('|', " › "))
                    .collect::<Vec<_>>()
                    .join(" · ");
                let label = self.layout.text("Edit tags");
                let trigger = button(
                    "edit-tags",
                    label,
                    Command::Edit(Manage::ToggleTags),
                    enabled,
                )
                .w_full()
                .justify_start()
                .toggled(open)
                .child(
                    div()
                        .w(gpui::rems(3.5))
                        .text_color(theme.muted_foreground)
                        .text_size(CAPTION)
                        .child(self.layout.text("Tags")),
                )
                .child(div().flex_1().min_w_0().truncate().child(assigned))
                .child(icon(
                    if open {
                        IconName::ChevronUp
                    } else {
                        IconName::Plus
                    },
                    13.,
                ));
                gpui_kit::component::collapsible::Collapsible::new()
                    .open(open)
                    .child(trigger)
                    .when(open, |section| {
                        section.content(
                            div()
                                .child(
                                    ButtonGroup::new("tag-order").compact().children(
                                        [
                                            (TagOrder::Recent, "Recent"),
                                            (TagOrder::MostUsed, "Most used"),
                                            (TagOrder::Tree, "Tree"),
                                        ]
                                        .into_iter()
                                        .enumerate()
                                        .map(
                                            |(i, (order, key))| {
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
                                            },
                                        ),
                                    ),
                                )
                                .child(self.tag_list(false, enabled)),
                        )
                    })
            })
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
            if selected == 1
                && details.asset.has_sidecar
                && matches!(
                    details.asset.kind,
                    oxy_core::contracts::AssetKind::Jpeg | oxy_core::contracts::AssetKind::Heif
                )
            {
                let label = self.layout.text("Write metadata into originals…");
                panel = panel.child(
                    button(
                        "sync-embedded",
                        label,
                        Command::File(crate::operations::Action::Sync),
                        enabled && !self.operations.busy,
                    )
                    .w_full()
                    .child(label),
                );
            }
            let label = self.layout.text("Edit metadata");
            let mut fields = div();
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
                if field == Field::Tag && !state.tags_open {
                    continue;
                }
                let text = if selected > 1 && field != Field::Tag {
                    self.layout.text("Edit selected photos")
                } else {
                    field.text(&details.metadata)
                };
                let action = button(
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
                    b.child(icon(IconName::ChevronRight, 13.).text_color(theme.muted_foreground))
                });
                if field == Field::Tag {
                    panel = panel.child(action);
                } else {
                    fields = fields.child(action);
                }
            }
            panel = panel.child(
                gpui_kit::component::collapsible::Collapsible::new()
                    .open(state.fields_open)
                    .child(
                        button(
                            "edit-metadata",
                            label,
                            Command::Edit(Manage::ToggleFields),
                            enabled,
                        )
                        .justify_start()
                        .w_full()
                        .child(
                            div()
                                .flex_1()
                                .text_size(CAPTION)
                                .text_color(theme.muted_foreground)
                                .child(label),
                        )
                        .child(icon(
                            if state.fields_open {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            },
                            13.,
                        )),
                    )
                    .content(fields),
            );
        }
        panel
    }
}

// Kit Rating keeps filled stars above the hovered value. Use Kit toggle buttons
// so a lower preview can temporarily replace the committed value as on desktop.
#[derive(IntoElement)]
struct Stars {
    filter: bool,
    rating: u8,
    enabled: bool,
    chinese: bool,
}

impl gpui::RenderOnce for Stars {
    fn render(self, window: &mut gpui::Window, cx: &mut gpui::App) -> impl IntoElement {
        let id = if self.filter {
            "minimum-stars"
        } else {
            "stars"
        };
        let hover = window.use_keyed_state(id, cx, |_, _| None::<u8>);
        let preview = hover
            .read(cx)
            .filter(|_| self.enabled)
            .unwrap_or(self.rating);
        ToggleGroup::new(id)
            .aria_label(match (self.chinese, self.filter) {
                (true, true) => "按评分筛选",
                (true, false) => "星级",
                (false, true) => "Filter by rating",
                (false, false) => "Rating",
            })
            .flex()
            .w(px(100.))
            .gap_0()
            .children((1..=5u8).map(|star| {
                let hover = hover.clone();
                let next = clicked_rating(self.rating, star);
                let action = if self.filter {
                    Manage::Filter(Filter::Minimum(next))
                } else {
                    Manage::Rating(next)
                };
                let title = if self.filter {
                    format!("{star}★+")
                } else {
                    format!("{star}★")
                };
                // Kit's managed tooltip owns the button's hover listener.
                // Observe the same bounds on its parent for the temporary fill.
                div()
                    .id((
                        if self.filter {
                            "filter-preview"
                        } else {
                            "rating-preview"
                        },
                        usize::from(star),
                    ))
                    .on_hover(move |inside, _, cx| {
                        hover.update(cx, |value, cx| {
                            if self.enabled && (*inside || *value == Some(star)) {
                                *value = inside.then_some(star);
                                cx.notify();
                            }
                        });
                    })
                    .child(
                        button(
                            (id, usize::from(star)),
                            title,
                            Command::Edit(action),
                            self.enabled,
                        )
                        .with_variant(ButtonVariant::Text)
                        .min_w(px(20.))
                        .size(px(20.))
                        .toggled(star <= self.rating)
                        .child(if star <= preview {
                            icon(IconName::StarFill, 13.).text_color(rgb(RATING))
                        } else {
                            icon(IconName::Star, 13.)
                        }),
                    )
            }))
    }
}

fn clicked_rating(current: u8, star: u8) -> u8 {
    if star == current { 0 } else { star }
}

#[cfg(test)]
mod tests {
    use super::clicked_rating;
    #[test]
    fn stars_set_the_clicked_value_or_clear_the_current_one() {
        for current in 0..=5 {
            for star in 1..=5 {
                assert_eq!(
                    clicked_rating(current, star),
                    if star == current { 0 } else { star }
                );
            }
        }
    }
}
