//! GPUI Kit owns native composition, selection, context menus and undo.
//! A field only publishes changes while its original editor is still active.
use crate::{Viewer, inspector::management::Manage, operations::Action, shell::actions::Command};
use gpui::{Context, Entity, Window, prelude::*};
use gpui_kit::component::{
    Sizable,
    input::{Input, InputEvent, InputState},
};

pub type Editor = Option<Entity<InputState>>;

impl Viewer {
    pub fn editing(&self) -> bool {
        self.finding
            || self.management.draft.is_some()
            || self.operations.rename.is_some()
            || self.operations.zoom.is_some()
    }
    pub fn field(&self) -> Input {
        let label = if self.finding {
            "Filename or #tag"
        } else if self.operations.zoom.is_some() {
            "Zoom percentage"
        } else if self.operations.rename.is_some() {
            "File name including extension"
        } else {
            "Edit field"
        };
        Input::new(self.input.as_ref().expect("editor created with its field"))
            .small()
            .aria_label(self.layout.text(label))
            .when(!self.finding, crate::ui::components::form_input)
            .disabled(self.management.saving && !self.finding)
    }
    pub fn focus_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = if let Some(s) = &self.operations.zoom {
            s
        } else if let Some((_, s)) = &self.operations.rename {
            s
        } else if let Some((_, s)) = &self.management.draft {
            s
        } else {
            &self.session.query
        };
        let placeholder = if self.finding {
            self.layout.text("Filename or #tag")
        } else {
            ""
        };
        let state = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .default_value(value.clone())
        });
        cx.subscribe_in(
            &state,
            window,
            |view, editor, event: &InputEvent, window, cx| {
                if view.input.as_ref() != Some(editor) || !view.editing() {
                    return;
                }
                match event {
                    InputEvent::Change => {
                        let value = editor.read(cx).value().to_string();
                        if let Some(s) = &mut view.operations.zoom {
                            *s = value;
                        } else if let Some((_, s)) = &mut view.operations.rename {
                            *s = value;
                        } else if let Some((_, s)) = &mut view.management.draft {
                            *s = value;
                        } else if view.finding && !editor.read(cx).is_composing() {
                            view.filter(value);
                        }
                        cx.notify();
                    }
                    InputEvent::PressEnter { .. } if !editor.read(cx).is_composing() => {
                        let command = if view.operations.zoom.is_some() {
                            Command::File(Action::SetZoom)
                        } else if view.operations.rename.is_some() {
                            Command::File(Action::SaveName)
                        } else if view.management.draft.is_some() {
                            Command::Edit(Manage::Save)
                        } else if let Some(id) = view.management.search.cursor
                            && view.suggestions().contains(&id)
                        {
                            Command::SearchTag(id)
                        } else {
                            return;
                        };
                        view.run(&command, window, cx);
                    }
                    _ => {}
                }
            },
        )
        .detach();
        state.update(cx, |s, cx| {
            if self.operations.zoom.is_some() {
                s.set_selected_range(0..value.len(), cx);
            } else if self.operations.rename.is_some() {
                let end = value.rfind('.').filter(|&i| i > 0).unwrap_or(value.len());
                s.set_selected_range(0..end, cx);
            } else {
                s.set_selected_range(value.len()..value.len(), cx);
            }
            s.focus(window, cx);
        });
        self.input = Some(state);
    }
    pub fn search_key(&mut self, step: isize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.finding
            || self
                .input
                .as_ref()
                .is_none_or(|v| v.read(cx).is_composing())
        {
            return;
        }
        if step == 0 {
            if self.session.query.is_empty()
                && let Some(&id) = self.session.filters.tags.last()
            {
                if self.management.search.pending_token == Some(id) {
                    self.run(&Command::SearchTag(id), window, cx);
                } else {
                    self.management.search.pending_token = Some(id);
                    self.management.search.cursor = None;
                    cx.notify();
                }
                cx.stop_propagation();
            }
            return;
        }
        let suggestions = self.suggestions();
        let n = suggestions.len();
        if n > 0 {
            let search = &mut self.management.search;
            let current = suggestions.iter().position(|id| Some(*id) == search.cursor);
            let next = current.map_or(if step > 0 { 0 } else { n - 1 }, |i| {
                (i as isize + step).rem_euclid(n as isize) as usize
            });
            search.cursor = Some(suggestions[next]);
            search.pending_token = None;
            cx.notify();
            cx.stop_propagation();
        }
    }
}
