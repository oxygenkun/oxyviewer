//! Per-view shortcuts. Global markings conflict with both view-specific scopes.
use crate::{
    Viewer,
    inspector::management::Manage,
    settings::Setting,
    shell::actions::Command,
    ui::components::{button, control_focus, form_button, icon, row},
    ui::theme::*,
};
use gpui::Focusable;
use gpui::{Context, Div, KeyDownEvent, Modifiers, Window, div, prelude::*, px};
use gpui_kit::assets::IconName;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq)]
enum Scope {
    Grid,
    Loupe,
    Both,
}
struct Binding(&'static str, Scope, Command, &'static str);
use Scope::{Both, Grid, Loupe};
const ACTIONS: &[Binding] = &[
    Binding("Previous photo", Loupe, Command::Previous, "left"),
    Binding("Next photo", Loupe, Command::Next, "right"),
    Binding("Focus areas", Loupe, Command::Settings(Setting::Focus), "f"),
    Binding("Toggle zoom", Loupe, Command::CycleZoom, "space"),
    Binding("Move left", Grid, Command::Move(-1, false, false), "left"),
    Binding("Move right", Grid, Command::Move(1, false, false), "right"),
    Binding("Move up", Grid, Command::Move(-1, true, false), "up"),
    Binding("Move down", Grid, Command::Move(1, true, false), "down"),
    Binding("Open loupe", Grid, Command::OpenGridItem, "space"),
    Binding("1 star", Both, Command::Edit(Manage::Rating(1)), "1"),
    Binding("2 stars", Both, Command::Edit(Manage::Rating(2)), "2"),
    Binding("3 stars", Both, Command::Edit(Manage::Rating(3)), "3"),
    Binding("4 stars", Both, Command::Edit(Manage::Rating(4)), "4"),
    Binding("5 stars", Both, Command::Edit(Manage::Rating(5)), "5"),
    Binding("Clear rating", Both, Command::Edit(Manage::Rating(0)), "0"),
    Binding("Red", Both, Command::Edit(Manage::Color(Some("Red"))), "6"),
    Binding(
        "Yellow",
        Both,
        Command::Edit(Manage::Color(Some("Yellow"))),
        "7",
    ),
    Binding(
        "Green",
        Both,
        Command::Edit(Manage::Color(Some("Green"))),
        "8",
    ),
    Binding(
        "Blue",
        Both,
        Command::Edit(Manage::Color(Some("Blue"))),
        "9",
    ),
    Binding("Repeat last tag", Both, Command::RepeatTag, "ctrl-t"),
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Key {
    key: String,
    modifiers: Modifiers,
}
impl Key {
    fn label(&self) -> String {
        let m = self.modifiers;
        let mut text = String::new();
        for (on, label) in [
            (m.platform, "⌘"),
            (m.control, "Ctrl+"),
            (m.alt, "Alt+"),
            (m.shift, "Shift+"),
        ] {
            if on {
                text.push_str(label);
            }
        }
        text.push_str(&self.key.to_uppercase());
        text
    }
    fn from_event(event: &KeyDownEvent) -> Self {
        let mut modifiers = event.keystroke.modifiers;
        modifiers.function = false;
        Self {
            key: event.keystroke.key.clone(),
            modifiers,
        }
    }
}
type Pair = [Option<Key>; 2];
fn defaults(b: &Binding) -> Pair {
    let plain = |k: &str| Key {
        key: k.into(),
        modifiers: Modifiers::default(),
    };
    let mut key = plain(b.3);
    if let Some(k) = b.3.strip_prefix("ctrl-") {
        key.key = k.into();
        key.modifiers.control = true;
    }
    [Some(key), (b.3 == "0").then(|| plain("`"))]
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Bindings {
    #[serde(default)]
    custom: BTreeMap<String, Pair>,
    #[serde(skip)]
    pub capture: Option<(usize, usize)>,
    #[serde(skip)]
    pub notice: Option<String>,
}
impl Bindings {
    fn pair(&self, b: &Binding) -> Pair {
        self.custom.get(b.0).cloned().unwrap_or_else(|| defaults(b))
    }
    fn assign(&mut self, i: usize, slot: usize, key: Option<Key>) -> Result<(), String> {
        let b = &ACTIONS[i];
        if let Some(key) = &key {
            let m = key.modifiers;
            let k = key.key.as_str();
            let primary = if cfg!(target_os = "macos") {
                m.platform
            } else {
                m.control
            };
            if (primary
                && matches!(
                    k,
                    "," | "o" | "k" | "f" | "b" | "i" | "0" | "1" | "q" | "w" | "a" | "backspace"
                ))
                || (!m.modified()
                    && matches!(
                        k,
                        "f1" | "f2"
                            | "f5"
                            | "f11"
                            | "escape"
                            | "enter"
                            | "tab"
                            | "="
                            | "-"
                            | "p"
                            | "x"
                            | "u"
                            | "g"
                            | "e"
                    ))
                || (m.shift && matches!(k, "left" | "right" | "down" | "up" | "tab"))
            {
                return Err(format!("{} is a workspace shortcut", key.label()));
            }
            for (j, other) in ACTIONS.iter().enumerate() {
                if b.1 != Both && other.1 != Both && b.1 != other.1 {
                    continue;
                }
                if self
                    .pair(other)
                    .iter()
                    .enumerate()
                    .any(|(k, s)| (i != j || k != slot) && s.as_ref() == Some(key))
                {
                    return Err(format!("{} is used by {}", key.label(), other.0));
                }
            }
        }
        self.custom.entry(b.0.into()).or_insert_with(|| defaults(b))[slot] = key;
        Ok(())
    }
    fn resolve(&self, key: &Key, grid: bool) -> Option<Command> {
        let scope = if grid { Grid } else { Loupe };
        ACTIONS
            .iter()
            .find(|b| {
                (b.1 == scope || b.1 == Both) && self.pair(b).iter().flatten().any(|k| k == key)
            })
            .map(|b| b.2)
    }
}
impl Viewer {
    pub fn shortcut_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing()
            || self
                .catalog
                .input
                .as_ref()
                .is_some_and(|i| i.focus_handle(cx).is_focused(window))
            || self.folder_input_focused(window, cx)
            || self.operations.open
            || self.picking
        {
            return;
        }
        let key = Key::from_event(event);
        // Deletion advances the selection. Ignore auto-repeat so one press only
        // queues the original selection, even when the next photo loads quickly.
        if !self.settings.open
            && self.management.picker.is_none()
            && ((key.key == "delete" && key.modifiers == Modifiers::none())
                || (key.key == "backspace" && key.modifiers == Modifiers::command()))
        {
            if !event.is_held {
                self.run(
                    &Command::File(crate::operations::Action::Delete),
                    window,
                    cx,
                );
            }
            cx.stop_propagation();
            return;
        }
        if event.is_held
            && (self.bindings.capture.is_some()
                || matches!(
                    self.bindings.resolve(&key, self.grid.shown),
                    Some(
                        Command::Edit(_)
                            | Command::OpenGridItem
                            | Command::RepeatTag
                            | Command::CycleZoom
                            | Command::Settings(Setting::Focus)
                    )
                ))
        {
            return;
        }
        self.dispatch_binding(key, window, cx);
    }

    fn dispatch_binding(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing()
            || self
                .catalog
                .input
                .as_ref()
                .is_some_and(|i| i.focus_handle(cx).is_focused(window))
            || self.folder_input_focused(window, cx)
            || self.operations.open
            || self.picking
        {
            return;
        }
        if let Some((i, k)) = self.bindings.capture.take() {
            let new = (!matches!(key.key.as_str(), "backspace" | "delete")).then_some(key);
            self.bindings.notice = self.bindings.assign(i, k, new).err();
            cx.stop_propagation();
            cx.notify();
        } else if !self.settings.open
            && let Some(cmd) = self.bindings.resolve(&key, self.grid.shown)
        {
            self.invoke_binding(cmd, window, cx);
            cx.stop_propagation();
        }
    }

    fn invoke_binding(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) {
        let cmd = match cmd {
            Command::Edit(Manage::Color(Some(value)))
                if self
                    .session
                    .selected
                    .is_some_and(|i| self.session.marks[i].color.as_deref() == Some(value)) =>
            {
                Command::Edit(Manage::Color(None))
            }
            _ => cmd,
        };
        self.run(&cmd, window, cx);
    }
    pub fn mouse_bindings(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.entity().downgrade();
        gpui::canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                let wheel = entity.clone();
                window.on_mouse_event(move |event: &gpui::ScrollEvent, phase, window, cx| {
                    if !phase.capture() {
                        return;
                    }
                    let delta = event.delta.pixel_delta(px(20.));
                    let x = f32::from(delta.x);
                    let y = f32::from(delta.y);
                    if x == 0. && y == 0. {
                        return;
                    }
                    let key = if x.abs() > y.abs() {
                        if x > 0. { "wheel_left" } else { "wheel_right" }
                    } else if y > 0. {
                        "wheel_up"
                    } else {
                        "wheel_down"
                    };
                    let _ = wheel.update(cx, |view, cx| {
                        view.dispatch_binding(
                            Key {
                                key: key.into(),
                                modifiers: event.modifiers,
                            },
                            window,
                            cx,
                        );
                    });
                });
                window.on_mouse_event(move |event: &gpui::MouseDownEvent, phase, window, cx| {
                    if !phase.capture() {
                        return;
                    }
                    use gpui::{MouseButton, NavigationDirection};
                    let key = match event.button {
                        MouseButton::Middle => "middle",
                        MouseButton::Navigate(NavigationDirection::Back) => "back",
                        MouseButton::Navigate(NavigationDirection::Forward) => "forward",
                        _ => return,
                    };
                    let _ = entity.update(cx, |view, cx| {
                        view.dispatch_binding(
                            Key {
                                key: key.into(),
                                modifiers: event.modifiers,
                            },
                            window,
                            cx,
                        );
                    });
                });
            },
        )
        .absolute()
        .inset_0()
    }
    pub fn has_mouse_binding(&self) -> bool {
        self.bindings.capture.is_some()
            || self.bindings.custom.values().flatten().flatten().any(|k| {
                k.key.starts_with("wheel_")
                    || matches!(k.key.as_str(), "back" | "forward" | "middle")
            })
    }
    pub fn binding_panel(&self, theme: &gpui_kit::component::Theme) -> Div {
        let keys = &self.bindings;
        div()
            .child(
                row()
                    .justify_between()
                    .child(
                        self.layout
                            .text("Key, wheel or mouse button · Delete to clear"),
                    )
                    .child(
                        button(
                            "reset-keys",
                            self.layout.text("Reset all keys"),
                            Command::Settings(Setting::ResetKeys),
                            true,
                        )
                        .map(form_button)
                        .child(self.layout.text("Reset all")),
                    ),
            )
            .when_some(keys.notice.clone(), |d, e| {
                d.child(gpui_kit::component::alert::Alert::error("binding-error", e))
            })
            .children(ACTIONS.iter().enumerate().map(|(i, b)| {
                row()
                    .min_h(px(FIELD))
                    .child(div().flex_1().min_w_0().child(self.layout.text(b.0)))
                    .children(keys.pair(b).into_iter().enumerate().map(|(slot, k)| {
                        let active = keys.capture == Some((i, slot));
                        button(
                            ("binding", i * 2 + slot),
                            b.0,
                            Command::Settings(Setting::Capture(i, slot)),
                            true,
                        )
                        .map(form_button)
                        .w(px(105.))
                        .when(active, |b| {
                            control_focus(b, theme).bg(theme.selection_fill())
                        })
                        .map(|b| match (active, k) {
                            (true, _) => b.child(
                                div()
                                    .text_color(theme.primary)
                                    .child(self.layout.text("Press key…")),
                            ),
                            (false, Some(key)) => b.child(
                                crate::ui::components::keycap(key.label()).appearance(false),
                            ),
                            _ => b.child("—"),
                        })
                    }))
                    .child(
                        button(
                            ("reset-key", i),
                            self.layout.text("Reset shortcut"),
                            Command::Settings(Setting::ResetKey(i)),
                            true,
                        )
                        .child(icon(IconName::RotateCcw, 13.)),
                    )
            }))
    }
}
pub fn reset(bindings: &mut Bindings, index: usize) {
    let mut copy = bindings.clone();
    let pair = defaults(&ACTIONS[index]);
    copy.custom.insert(ACTIONS[index].0.into(), [None, None]);
    for (slot, key) in pair.into_iter().enumerate() {
        if let Err(e) = copy.assign(index, slot, key) {
            bindings.notice = Some(e);
            return;
        }
    }
    bindings.custom.remove(ACTIONS[index].0);
    bindings.notice = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grid_activation_uses_the_same_folder_aware_command_as_enter() {
        let mut bindings = Bindings::default();
        let open = ACTIONS
            .iter()
            .position(|b| b.2 == Command::OpenGridItem)
            .unwrap();
        let space = defaults(&ACTIONS[open])[0].clone().unwrap();
        assert_eq!(space.key, "space");
        assert_eq!(bindings.resolve(&space, true), Some(Command::OpenGridItem));
        assert_eq!(bindings.resolve(&space, false), Some(Command::CycleZoom));
        let mut button = space;
        button.key = "middle".into();
        bindings.assign(open, 1, Some(button.clone())).unwrap();
        assert_eq!(bindings.resolve(&button, true), Some(Command::OpenGridItem));
        assert_eq!(bindings.resolve(&button, false), None);
    }

    #[test]
    fn scopes_conflict_only_when_active_together() {
        let mut b = Bindings::default();
        let left = defaults(&ACTIONS[0])[0].clone().unwrap();
        assert_eq!(b.resolve(&left, false), Some(Command::Previous));
        assert_eq!(
            b.resolve(&left, true),
            Some(Command::Move(-1, false, false))
        );
        assert!(b.assign(9, 1, Some(left.clone())).is_err());
        b.assign(0, 0, None).unwrap();
        let saved: Bindings = serde_json::from_str(&serde_json::to_string(&b).unwrap()).unwrap();
        assert_eq!(saved.resolve(&left, false), None);
        assert!(saved.resolve(&left, true).is_some());
    }
}
