use super::{Form, Picker, display, embedded_only, normalized};
use crate::{
    Viewer,
    inspector::management::{Manage, TagOrder},
    shell::actions::Command,
    ui::{
        components::{
            button, control_focus, form_input, icon, option_menu, row, scrollable_list,
            search_input,
        },
        theme::{BODY, CAPTION, FORM_CONTROL, HEADING},
    },
};
use gpui::{Anchor, App, Context, Div, SharedString, div, prelude::*, px, rems};
use gpui_kit::{
    assets::IconName,
    base::{Checkbox, CheckboxIndicator, CheckboxState},
    component::{
        ActiveTheme, Disableable, Sizable,
        button::{Button, ButtonCustomVariant, ButtonVariants},
        input::Input,
        menu::{DropdownMenu, PopupMenuItem},
        popover::Popover,
        select::Select,
        tag::Tag,
        tooltip::Tooltip,
    },
};
use oxy_core::contracts::CustomTag;

impl Viewer {
    pub(in crate::inspector) fn tag_editor(&self, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let marks = self.grid.summary(&self.session);
        let enabled =
            marks.count > 0 && !self.management.show_saving() && self.session.position().is_some();
        let assigned: Vec<_> = self
            .management
            .tags
            .iter()
            .filter(|t| marks.assigned(t.id) || marks.partial(t.id))
            .collect();
        let mut chips = row().flex_1().flex_wrap().gap(px(4.)).pl(px(3.));
        for tag in &assigned {
            if self.removing_tag(tag.id, None)
                || (marks.count == 1 && self.removing_tag(tag.id, self.session.current()))
            {
                continue;
            }
            chips = chips.child(self.tag_chip(
                &tag.path,
                Some(tag.id),
                marks.partial(tag.id),
                enabled,
                cx,
            ));
        }
        if let Some(Ok(details)) = &self.details {
            for path in embedded_only(
                &assigned,
                &details.embedded_keywords,
                &details.embedded_hierarchical_keywords,
            ) {
                chips = chips.child(self.tag_chip(path, None, false, false, cx));
            }
        }
        let label = self.layout.text("Add tag");
        let open = self.management.picker.is_some();
        let trigger = Button::new("edit-tags")
            .custom(
                ButtonCustomVariant::new(cx)
                    .foreground(theme.muted_foreground)
                    .hover(theme.primary.opacity(0.12))
                    .hover_foreground(theme.primary),
            )
            .xsmall()
            .compact()
            .rounded_full()
            .border_1()
            .border_dashed()
            .border_color(theme.input)
            .bg(theme.group_box)
            .px(px(7.))
            .min_h(px(20.))
            .h_auto()
            .py(px(2.))
            .accessibility_label(label)
            .aria_expanded(open)
            .when(!open, |b| reveal(b, "tag-editor"))
            .child(
                row()
                    .gap(px(4.))
                    .text_size(CAPTION)
                    .line_height(gpui::relative(1.25))
                    .child(icon(IconName::Plus, 10.))
                    .child(label),
            );
        let popover = Popover::new("tag-picker")
            .anchor(Anchor::TopRight)
            .offset(px(3.))
            .open(open)
            .trigger(trigger)
            .p_0()
            .w(px(304.))
            .text_size(BODY)
            .on_open_change(cx.listener(|view, &open, window, cx| {
                if open {
                    view.open_tag_picker(window, cx);
                } else {
                    view.management.picker = None;
                }
                cx.notify();
            }))
            .when_some(self.management.picker.as_ref(), |p, picker| {
                p.child(self.picker_content(picker, cx))
            });
        row()
            .group("tag-editor")
            .items_start()
            .pt(px(2.))
            .min_h(px(24.))
            .child(
                div()
                    .flex_none()
                    .w(rems(2.5))
                    .pt(px(4.))
                    .text_size(CAPTION)
                    .line_height(gpui::relative(1.))
                    .text_color(theme.muted_foreground)
                    .child(self.layout.text("Tags")),
            )
            // Anchor the picker to the panel edge, independent of chip wrapping.
            .child(chips)
            .child(popover)
    }

    fn tag_chip(
        &self,
        path: &str,
        id: Option<i64>,
        mixed: bool,
        enabled: bool,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let label = display(path);
        let title = if id.is_some() {
            label.clone()
        } else {
            format!(
                "{}: {label}",
                self.layout.text("Embedded image tag (read-only)")
            )
        };
        let key = SharedString::from(match id {
            Some(id) => format!("assigned-{id}"),
            None => format!("embedded-{path}"),
        });
        let muted = mixed || id.is_none();
        let chip = Tag::custom(
            theme.group_box,
            if muted {
                theme.muted_foreground
            } else {
                theme.foreground
            },
            if id.is_some() {
                theme.input
            } else {
                theme.border
            },
        )
        .small()
        .rounded_full()
        .text_size(CAPTION)
        .min_h(px(20.))
        .min_w_0()
        .max_w_full()
        .px(px(7.))
        .py(px(2.))
        .when(mixed, Styled::border_dashed)
        .child(div().min_w_0().truncate().child(label.clone()));
        div()
            .id(key.clone())
            .group(key.clone())
            .relative()
            .min_w_0()
            .max_w_full()
            .tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx))
            .child(chip)
            .when_some(id, |d, id| {
                let remove = format!("{} {label}", self.layout.text("Remove tag from this photo"));
                d.child(
                    div()
                        .absolute()
                        .right(px(2.))
                        .top_0()
                        .h_full()
                        .flex()
                        .items_center()
                        .child(
                            button(
                                ("remove-assignment", id as usize),
                                remove,
                                Command::Edit(Manage::RemoveCurrent(id)),
                                enabled,
                            )
                            .map(|b| reveal(b, key))
                            .custom(
                                ButtonCustomVariant::new(cx)
                                    .foreground(theme.muted_foreground)
                                    .hover(theme.secondary_active)
                                    .hover_foreground(theme.danger),
                            )
                            .min_w_0()
                            .size(px(15.))
                            .rounded_full()
                            .bg(theme.secondary)
                            .child(icon(IconName::X, 9.)),
                        ),
                )
            })
    }

    fn tag_form(&self, form: &Form, enabled: bool, cx: &App) -> Div {
        let theme = cx.theme();
        let l = self.layout;
        let mut panel = div()
            .flex()
            .flex_col()
            .justify_center()
            .min_h(px(160.))
            .p_3()
            .gap_2();
        match form {
            Form::Rename(_, input) => {
                panel = panel
                    .child(
                        div()
                            .text_size(HEADING)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(l.text("Rename tag")),
                    )
                    .child(
                        form_input(Input::new(input))
                            .aria_label(l.text("Tag name"))
                            .disabled(!enabled),
                    );
            }
            Form::Move(_, select) => {
                panel = panel
                    .child(
                        div()
                            .text_size(HEADING)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(l.text("Move to…")),
                    )
                    .child(
                        Select::new(select)
                            .small()
                            .h(px(FORM_CONTROL))
                            .text_size(BODY)
                            .px(px(8.))
                            .w_full()
                            .accessibility_label(l.text("Move to…"))
                            .disabled(!enabled),
                    );
            }
        }
        panel
            .when_some(self.management.notice.clone(), |d, msg| {
                d.child(div().text_color(theme.danger).child(msg))
            })
            .child(
                row()
                    .justify_end()
                    .child(
                        button(
                            "cancel-tag",
                            l.text("Cancel"),
                            Command::Edit(Manage::CancelTag),
                            enabled,
                        )
                        .px_2()
                        .child(l.text("Cancel")),
                    )
                    .child(
                        button(
                            "save-tag",
                            l.text("Save"),
                            Command::Edit(Manage::SaveTag),
                            enabled && self.tag_form_write(cx).is_some(),
                        )
                        .primary()
                        .px_2()
                        .child(l.text("Save")),
                    ),
            )
    }

    fn picker_content(&self, picker: &Picker, cx: &Context<Self>) -> Div {
        let theme = cx.theme();
        let l = self.layout;
        let enabled = !self.management.show_saving() && self.grid.target_count(&self.session) > 0;
        if let Some(form) = &picker.form {
            return self.tag_form(form, enabled, cx);
        }
        let focus = self.focus.clone();
        let settings = Button::new("tag-settings")
            .ghost()
            .xsmall()
            .compact()
            .size(px(24.))
            .accessibility_label(l.text("Settings"))
            .tooltip(l.text("Settings"))
            .child(icon(IconName::Settings2, 14.))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, _| {
                let mut menu = option_menu(menu, window).action_context(focus.clone());
                for (order, name) in [
                    (TagOrder::Recent, "Recently used"),
                    (TagOrder::MostUsed, "Most annotated"),
                    (TagOrder::Tree, "Tree + name"),
                ] {
                    menu = menu.menu_with_check(
                        l.text(name),
                        l.tag_order == order,
                        Box::new(Command::Edit(Manage::Order(order))),
                    );
                }
                menu.separator().menu_with_check(
                    l.text("Show person tags"),
                    l.show_person_tags,
                    Box::new(Command::Edit(Manage::ShowPeople)),
                )
            });
        let create = self.can_create_tag();
        let header = row()
            .p(px(8.))
            .gap(px(4.))
            .border_b_1()
            .border_color(theme.border)
            .child(icon(IconName::Search, 14.).text_color(theme.muted_foreground))
            .child(
                div().flex_1().min_w_0().child(
                    search_input(Input::new(&picker.search).small().appearance(false), 24.)
                        .px_0()
                        .text_size(BODY)
                        .aria_label(l.text("Search/Create tags")),
                ),
            )
            .when(create, |h| {
                h.child(
                    button(
                        "create-tag",
                        format!(
                            "{}: {}",
                            l.text("Create and add"),
                            display(&normalized(&self.management.tag_query))
                        ),
                        Command::Edit(Manage::CreateTag),
                        enabled,
                    )
                    .px_1()
                    .child(l.text("New tag")),
                )
            })
            .child(settings)
            .child(
                button(
                    "close-picker",
                    l.text("Cancel"),
                    Command::Edit(Manage::ClosePicker),
                    true,
                )
                .min_w_0()
                .size(px(24.))
                .child(icon(IconName::X, 14.)),
            );
        let mut panel = div().child(header);
        let error = self.management.tag_error.as_ref().or_else(|| {
            if l.show_person_tags {
                None
            } else {
                picker.people.as_ref()?.as_ref().err()
            }
        });
        if let Some(error) = error {
            return panel.child(div().p_2().text_color(theme.danger).child(error.clone()));
        }
        let count = picker.candidates.len();
        if count == 0 {
            let loading =
                !self.management.tags_loaded || !l.show_person_tags && picker.people.is_none();
            return panel.child(
                div()
                    .p_3()
                    .min_h(px(80.))
                    .text_center()
                    .text_color(theme.muted_foreground)
                    .child(l.text(if loading {
                        "Loading…"
                    } else {
                        "No matching tags"
                    }))
                    .when(create && !loading, |d| {
                        d.child(
                            div()
                                .mt_1()
                                .child(l.text("Use / to create hierarchical tags")),
                        )
                    }),
            );
        }
        let viewer = cx.entity().downgrade();
        let list = scrollable_list("tag-options", &picker.scroll, count, move |range, _, cx| {
            let Some(view) = viewer.upgrade() else {
                return vec![];
            };
            let view = view.read(cx);
            let Some(picker) = &view.management.picker else {
                return vec![];
            };
            range
                .filter_map(|ix| {
                    let tag = view.management.tags.get(*picker.candidates.get(ix)?)?;
                    Some(view.candidate(tag, enabled, cx))
                })
                .collect()
        });
        panel = panel.child(
            div()
                .p(px(4.))
                .min_h(px(80.))
                .child(list.w_full().h(px((count.min(8) * 32) as f32))),
        );
        panel
    }

    fn candidate(&self, tag: &CustomTag, enabled: bool, cx: &App) -> Div {
        let l = self.layout;
        let id = tag.id;
        let tree = l.tag_order == TagOrder::Tree && self.management.tag_query.trim().is_empty();
        let path = display(&tag.path);
        let depth = if tree {
            tag.path.matches('|').count()
        } else {
            0
        };
        let name = if tree { tag.name.clone() } else { path.clone() };
        let marks = self.grid.summary(&self.session);
        let theme = cx.theme();
        let state = if marks.assigned(id) {
            CheckboxState::Checked
        } else if marks.partial(id) {
            CheckboxState::Indeterminate
        } else {
            CheckboxState::Unchecked
        };
        // The desktop mixed indicator has a tinted surface and a lime dash.
        let indicator = CheckboxIndicator::new()
            .state(state)
            .disabled(!enabled)
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .size(px(15.))
            .border_1()
            .border_color(theme.input)
            .bg(theme.group_box)
            .rounded(theme.radius_tokens().sm)
            .when(state == CheckboxState::Checked, |d| {
                d.bg(theme.primary)
                    .border_color(theme.primary)
                    .child(icon(IconName::Check, 11.).text_color(theme.primary_foreground))
            })
            .when(state == CheckboxState::Indeterminate, |d| {
                d.bg(theme.primary.opacity(0.12))
                    .border_color(theme.selection)
                    .child(icon(IconName::Minus, 11.).text_color(theme.primary))
            });
        let check = Checkbox::new(("assign", id as usize))
            .state(state)
            .disabled(!enabled)
            .accessibility_label(path.clone())
            .tooltip(move |window, cx| Tooltip::new(path.clone()).build(window, cx))
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.transparent)
            .focus_visible(|s| control_focus(s, theme))
            .when(enabled, |s| {
                s.cursor_pointer().active(|s| s.bg(theme.button_active))
            })
            .when(!enabled, |s| s.opacity(0.5))
            .child(div().flex_none().pl(px(4.)).w(px(24.)).child(indicator))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pl(px(4. + 12. * depth as f32))
                    .text_size(BODY)
                    .font_weight(gpui::FontWeight::NORMAL)
                    .truncate()
                    .child(name),
            )
            .on_change(move |next, _, window, cx| {
                window.dispatch_action(
                    Box::new(Command::Edit(Manage::Tag(
                        id,
                        next == CheckboxState::Checked,
                    ))),
                    cx,
                );
            });
        let focus = self.focus.clone();
        let group = SharedString::from(format!("candidate-{id}"));
        let menu = Button::new(("manage-tag", id as usize))
            .map(|b| reveal(b, group.clone()))
            .ghost()
            .xsmall()
            .compact()
            .size(px(24.))
            .disabled(!enabled)
            .accessibility_label(l.text("Manage tag"))
            .tooltip(l.text("Manage tag"))
            .child(icon(IconName::Ellipsis, 14.))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, window, _| {
                option_menu(menu, window)
                    .action_context(focus.clone())
                    .menu_with_icon(
                        l.text("Rename tag"),
                        IconName::Pencil,
                        Box::new(Command::Edit(Manage::RenameTag(id))),
                    )
                    .menu_with_icon(
                        l.text("Move to…"),
                        IconName::FolderOpen,
                        Box::new(Command::Edit(Manage::MoveTag(id))),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new(l.text("Delete tag"))
                            .icon(IconName::Trash)
                            .danger()
                            .action(Box::new(Command::Edit(Manage::DeleteImpact(id)))),
                    )
            });
        row()
            .group(group)
            .w_full()
            .h(px(32.))
            .gap_0()
            .rounded(cx.theme().radius)
            .hover(|s| s.bg(cx.theme().list_hover))
            .child(check)
            .child(div().w(px(26.)).child(menu))
    }
}

fn reveal(button: Button, group: impl Into<SharedString>) -> Button {
    button
        .opacity(0.)
        .group_hover(group, |s| s.opacity(1.))
        .focus(|s| s.opacity(1.))
}
