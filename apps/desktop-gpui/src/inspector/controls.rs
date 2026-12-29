//! Shared marking controls. The filter bar narrows the session, the inspector edits visible selections.
use crate::{
    Viewer,
    inspector::management::{Field, Filter, Manage},
    shell::actions::Command,
    ui::components::{button, heading, icon, row},
    ui::theme::*,
};
use gpui::{Div, div, prelude::*, px, rgb};
use gpui_kit::assets::IconName;
use gpui_kit::base::ToggleGroup;
use gpui_kit::component::{
    Sizable, Theme,
    button::{ButtonVariant, ButtonVariants},
    checkbox::Checkbox,
    scroll::ScrollableElement,
};
use oxy_core::contracts::{PickLabel, TagPresence};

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
            || (!self.management.show_saving()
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
        let group = |id, label, filter_label| {
            ToggleGroup::new((id, usize::from(filter)))
                .aria_label(self.layout.text(if filter { filter_label } else { label }))
                .flex()
                .items_center()
                .min_w_0()
        };
        let flags = group("flags", "Flag", "Filter by flag");
        let flags = flags.gap(space().xxs).children(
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
        let colors = group("colors", "Color label", "Filter by color label")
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
                    action(
                        Manage::Color(marks.toggled_color(name)),
                        Filter::Color(name),
                    ),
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
                .when(!self.catalog.active, |r| {
                    let (glyph, label) = match f.tag_presence {
                        TagPresence::All => {
                            (IconName::Tag, "Any tag status · Click to show tagged items")
                        }
                        TagPresence::Tagged => {
                            (IconName::Tags, "Tagged only · Click to show untagged items")
                        }
                        TagPresence::Untagged => (
                            IconName::TagX,
                            "Untagged only · Click to clear the tag filter",
                        ),
                    };
                    let active = f.tag_presence != TagPresence::All;
                    r.child(
                        button(
                            "tag-presence-filter",
                            self.layout.text(label),
                            Command::Edit(Manage::Filter(Filter::CycleTagPresence)),
                            true,
                        )
                        .toggled(active)
                        .when(active, |b| b.text_color(theme.primary))
                        .child(icon(glyph, 15.)),
                    )
                })
                .child(ratings)
                .child(colors)
                .child(flags);
        }
        let line = |label, control: gpui::AnyElement| {
            row()
                .min_h(px(26.))
                .child(
                    div()
                        .w(gpui::rems(2.5))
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
                    .child(
                        button(
                            "clear-color",
                            self.layout.text("Clear color label"),
                            Command::Edit(Manage::Color(None)),
                            enabled && marks.has_color,
                        )
                        .min_w(px(18.))
                        .size(px(18.))
                        .child(icon(IconName::X, 11.)),
                    )
                    .into_any_element(),
            ))
            .child(line("Flag", flags.into_any_element()))
    }

    fn tag_filters(&self, theme: &Theme) -> impl IntoElement + use<> {
        div()
            .overflow_y_scrollbar()
            .id("filter-tags")
            .h_auto()
            .max_h(px(82.))
            .children(
                self.management
                    .tags
                    .iter()
                    .filter(|tag| !self.removing_tag(tag.id, None))
                    .map(|tag| {
                        let id = tag.id;
                        let path = tag.path.replace('|', " › ");
                        row().child(
                            Checkbox::new(("match", id as usize))
                                .small()
                                .checked(self.session.filters.tags.contains(&id))
                                .accessibility_label(path.clone())
                                .tooltip(path.clone())
                                .flex_1()
                                .min_w_0()
                                .py(space().xs)
                                .rounded(theme.radius)
                                .hover(|s| s.bg(theme.list_hover))
                                .child(div().min_w_0().text_size(BODY).truncate().child(path))
                                .on_change(move |_, window, cx| {
                                    window.dispatch_action(
                                        Box::new(Command::Edit(Manage::Filter(Filter::Tag(id)))),
                                        cx,
                                    );
                                }),
                        )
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
                    .when(!self.catalog.active, |row| {
                        row.child(
                            button(
                                "video-filter",
                                self.layout.text("Videos only"),
                                Command::Edit(Manage::Filter(Filter::Videos)),
                                true,
                            )
                            .when(self.session.filters.videos_only, |b| {
                                b.text_color(theme.primary)
                            })
                            .child(self.layout.text("Video")),
                        )
                    })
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
            .child(self.tag_filters(theme))
    }

    pub fn management_panel(&self, cx: &gpui::Context<Self>) -> Div {
        use gpui_kit::component::ActiveTheme;
        let theme = cx.theme();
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
                            .child(if state.show_saving() {
                                self.layout.text("Saving…")
                            } else {
                                self.layout.text("Writes XMP")
                            }),
                    ),
            )
            .when_some(state.notice.clone(), |d, msg| {
                d.child(div().text_color(theme.primary).child(msg))
            });
        if state.draft.is_some() {
            return panel
                .child(heading(self.layout.text("Edit field")))
                .child(div().py_2().child(self.field()))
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
        panel = panel
            .child(self.markings(false, theme))
            .child(self.tag_editor(cx))
            .when_some(state.tag_hint.as_ref(), |d, (hint, _)| {
                d.child(
                    div()
                        .text_size(CAPTION)
                        .text_color(theme.muted_foreground)
                        .child(hint.clone()),
                )
            });
        if let Some(Ok(details)) = &self.details {
            let enabled = !state.show_saving() && self.session.position().is_some();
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
                (Field::Title, self.layout.text("Title")),
                (Field::Description, self.layout.text("Description")),
                (Field::Creator, self.layout.text("Creator")),
                (Field::Copyright, self.layout.text("Copyright")),
            ]
            .into_iter()
            .enumerate()
            {
                let text = if selected > 1 {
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
                .child(icon(IconName::ChevronRight, 13.).text_color(theme.muted_foreground));
                fields = fields.child(action);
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
