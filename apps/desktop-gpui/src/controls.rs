//! Shared marking controls. The sidebar filters, the inspector edits one photo.
use crate::{
    Viewer,
    actions::Command,
    components::{button, heading, row},
    management::{Field, Filter, Manage},
    theme::*,
};
use gpui::{Div, div, prelude::*, px, rgb, rgba};
use oxy_core::contracts::PickLabel;

const COLORS: [(&str, u32); 5] = [
    ("Red", 0xff6961),
    ("Yellow", 0xffd65a),
    ("Green", 0x5ed691),
    ("Blue", 0x66abff),
    ("Purple", 0xc48afa),
];

impl Viewer {
    pub fn root_controls(&self, i: usize) -> Div {
        let enabled = !self.library.busy && !self.management.saving;
        row()
            .gap_0()
            .when(i > 0, |d| {
                d.child(
                    button(
                        ("up-root", i),
                        "Move up",
                        Command::Edit(Manage::Up(i)),
                        enabled,
                    )
                    .child("↑"),
                )
            })
            .child(
                button(
                    ("remove-root", i),
                    "Remove folder from library",
                    Command::Edit(Manage::Remove(i)),
                    enabled,
                )
                .child("−"),
            )
    }

    fn markings(&self, filter: bool) -> Div {
        let f = &self.session.filters;
        let marks = self.session.selected.map(|i| &self.session.marks[i]);
        let rating = if filter {
            f.minimum
        } else {
            marks.map_or(0, |m| m.rating)
        };
        let pick = if filter {
            f.pick
        } else {
            marks.and_then(|m| m.pick)
        };
        let color = if filter {
            f.color
        } else {
            marks.and_then(|m| m.color.as_deref())
        };
        let enabled = filter
            || (!self.management.saving
                && self.session.position().is_some()
                && self.management.draft.is_none());
        let action =
            |edit, choice| Command::Edit(if filter { Manage::Filter(choice) } else { edit });
        let ratings = row().gap_0().children((0..=5u8).map(|n| {
            let label = match (filter, n) {
                (_, 0) => "Clear rating".to_owned(),
                (true, _) => format!("At least {n} stars"),
                _ => format!("Rate {n} stars"),
            };
            button(
                (if filter { "min" } else { "rate" }, n as usize),
                label,
                action(Manage::Rating(n), Filter::Minimum(n)),
                enabled,
            )
            .min_w(px(20.))
            .flex_1()
            .text_size(px(15.))
            .text_color(rgb(if n > 0 && n <= rating { ACCENT } else { MUTED }))
            .child(if n == 0 {
                "×"
            } else if n <= rating {
                "★"
            } else {
                "☆"
            })
        }));
        let flags = row().gap_0().children(
            [
                (PickLabel::Accepted, "Pick"),
                (PickLabel::Pending, "Hold"),
                (PickLabel::Rejected, "Reject"),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (p, label))| {
                let on = pick == Some(p);
                button(
                    (if filter { "filter-flag" } else { "flag" }, i),
                    format!("{} {label}", if filter { "Filter" } else { "Toggle" }),
                    action(Manage::Pick((!on).then_some(p)), Filter::Pick(p)),
                    enabled,
                )
                .flex_1()
                .text_size(px(11.))
                .when(on, |b| b.bg(rgb(SELECTED)).text_color(rgb(ACCENT)))
                .child(label)
            }),
        );
        let colors =
            row()
                .gap_0()
                .children(COLORS.into_iter().enumerate().map(|(i, (name, swatch))| {
                    let on = color.is_some_and(|v| v.eq_ignore_ascii_case(name));
                    button(
                        (if filter { "filter-label" } else { "label" }, i),
                        format!("{} {name}", if filter { "Filter" } else { "Toggle" }),
                        action(Manage::Color((!on).then_some(name)), Filter::Color(name)),
                        enabled,
                    )
                    .flex_1()
                    .when(on, |b| b.bg(rgb(SELECTED)).border_color(rgb(swatch)))
                    .child(div().rounded_full().size(px(10.)).bg(rgb(swatch)))
                }));
        let tags = div()
            .id(if filter { "filter-tags" } else { "tags" })
            .max_h(px(82.))
            .overflow_y_scroll()
            .children(self.management.tags.iter().enumerate().map(|(i, tag)| {
                let assigned = marks.is_some_and(|m| m.tags.contains(&tag.id));
                let on = if filter {
                    f.tag == Some(tag.id)
                } else {
                    assigned
                };
                button(
                    (if filter { "match" } else { "assign" }, i),
                    tag.path.clone(),
                    action(Manage::Tag(tag.id, !assigned), Filter::Tag(tag.id)),
                    enabled,
                )
                .justify_start()
                .px_1()
                .w_full()
                .when(on, |b| b.text_color(rgb(ACCENT)).bg(rgba(HOVER)))
                .child(if on { "✓" } else { "#" })
                .child(div().flex_1().truncate().child(tag.path.clone()))
            }));
        div().child(ratings).child(flags).child(colors).child(tags)
    }

    pub fn filter_controls(&self) -> Div {
        if self.session.len() == 0 {
            return div();
        }
        let ext = self.session.filters.extension.as_ref();
        let title = if (self.management.reading || self.management.cursor < self.session.len())
            && self.session.filters != Default::default()
        {
            "Filtering…"
        } else {
            "Filters"
        };
        div()
            .py_1()
            .border_y_1()
            .border_color(rgba(LINE))
            .child(
                row()
                    .px_1()
                    .child(heading(title))
                    .child(div().flex_1())
                    .child(
                        button(
                            "ext",
                            "Match selected format",
                            Command::Edit(Manage::Filter(Filter::Extension)),
                            true,
                        )
                        .when(ext.is_some(), |b| b.text_color(rgb(ACCENT)))
                        .child(ext.cloned().unwrap_or_else(|| "Type".into())),
                    )
                    .child(
                        button(
                            "reset",
                            "Clear all filters",
                            Command::Edit(Manage::Filter(Filter::Reset)),
                            self.session.filtered(),
                        )
                        .child("×"),
                    ),
            )
            .child(self.markings(true))
    }

    pub fn management_panel(&self) -> Div {
        let state = &self.management;
        let mut panel = div()
            .py_2()
            .child(
                row()
                    .justify_between()
                    .child(heading("Active photo"))
                    .child(div().text_color(rgb(MUTED)).text_size(px(11.)).child(
                        if state.saving {
                            "Saving…"
                        } else {
                            "Writes XMP"
                        },
                    )),
            )
            .when_some(state.notice.clone(), |d, msg| {
                d.child(div().text_color(rgb(ACCENT)).child(msg))
            });
        if let Some((field, value)) = &state.draft {
            return panel
                .child(heading(if *field == Field::Tag {
                    "New tag"
                } else {
                    "Edit field"
                }))
                .child(
                    div()
                        .bg(rgb(CANVAS))
                        .rounded(px(5.))
                        .p_2()
                        .child(format!("{value}│")),
                )
                .child(
                    row()
                        .justify_end()
                        .child(
                            button(
                                "cancel",
                                "Cancel",
                                Command::Edit(Manage::Cancel),
                                !state.saving,
                            )
                            .px_2()
                            .child("Cancel"),
                        )
                        .child(
                            button("save", "Save", Command::Edit(Manage::Save), !state.saving)
                                .px_2()
                                .text_color(rgb(ACCENT))
                                .child("Save"),
                        ),
                );
        }
        panel = panel.child(self.markings(false));
        if let Some(Ok(details)) = &self.details {
            let enabled = !state.saving && self.session.position().is_some();
            for (i, (field, label)) in [
                (Field::Tag, "+ New tag"),
                (Field::Title, "Title"),
                (Field::Description, "Description"),
                (Field::Creator, "Creator"),
                (Field::Copyright, "Copyright"),
            ]
            .into_iter()
            .enumerate()
            {
                let text = field.text(&details.metadata);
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
                    .child(div().text_color(rgb(MUTED)).child(label))
                    .child(div().flex_1().truncate().child(text.to_string()))
                    .child(if field == Field::Tag { "" } else { "›" }),
                );
            }
        }
        panel
    }
}
