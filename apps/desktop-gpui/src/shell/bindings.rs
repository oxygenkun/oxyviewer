//! Per-view shortcuts. Global markings conflict with both view-specific scopes.
mod config;
use crate::{
    Viewer,
    inspector::management::Manage,
    settings::Setting,
    shell::actions::Command,
    ui::components::{button, control_focus, form_button, icon, row},
    ui::theme::*,
    workspace::Layout,
};
pub(crate) use config::install;
use gpui::Focusable;
use gpui::{Context, Div, KeyDownEvent, Modifiers, Window, div, prelude::*, px};
use gpui_kit::assets::IconName;
use oxy_core::contracts::ViewerCommand;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq)]
enum Scope {
    Grid,
    Loupe,
    Both,
}
struct Binding(&'static str, Scope, ViewerCommand, &'static str);
use Scope::{Both, Grid, Loupe};
const ACTIONS: &[Binding] = &[
    Binding("Previous photo", Loupe, ViewerCommand::Previous, "left"),
    Binding("Next photo", Loupe, ViewerCommand::Next, "right"),
    Binding("Focus areas", Loupe, ViewerCommand::Focus, "f"),
    Binding("Toggle zoom", Loupe, ViewerCommand::CycleZoom, "space"),
    Binding("Move left", Grid, ViewerCommand::Left, "left"),
    Binding("Move right", Grid, ViewerCommand::Right, "right"),
    Binding("Move up", Grid, ViewerCommand::Up, "up"),
    Binding("Move down", Grid, ViewerCommand::Down, "down"),
    Binding("Open loupe", Grid, ViewerCommand::OpenLoupe, "space"),
    Binding("1 star", Both, ViewerCommand::Rating1, "1"),
    Binding("2 stars", Both, ViewerCommand::Rating2, "2"),
    Binding("3 stars", Both, ViewerCommand::Rating3, "3"),
    Binding("4 stars", Both, ViewerCommand::Rating4, "4"),
    Binding("5 stars", Both, ViewerCommand::Rating5, "5"),
    Binding("Clear rating", Both, ViewerCommand::ClearRating, "0"),
    Binding("Red", Both, ViewerCommand::Red, "6"),
    Binding("Yellow", Both, ViewerCommand::Yellow, "7"),
    Binding("Green", Both, ViewerCommand::Green, "8"),
    Binding("Blue", Both, ViewerCommand::Blue, "9"),
    Binding("Repeat last tag", Both, ViewerCommand::RepeatTag, "ctrl-t"),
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
        match self.key.as_str() {
            "left" => text.push('←'),
            "right" => text.push('→'),
            "up" => text.push('↑'),
            "down" => text.push('↓'),
            "space" => text.push_str("Space"),
            _ => text.push_str(&self.key.to_uppercase()),
        }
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

#[derive(Clone, Debug)]
enum Conflict {
    Reserved(String),
    Duplicate,
    Assigned(String, &'static str),
}

impl Conflict {
    fn message(&self, layout: &Layout) -> String {
        match self {
            Self::Reserved(key) if layout.chinese => format!("{key} 是工作区保留快捷键"),
            Self::Reserved(key) => format!("{key} is a workspace shortcut"),
            Self::Duplicate => layout
                .text("The two keys cannot be the same shortcut")
                .into(),
            Self::Assigned(key, action) if layout.chinese => {
                format!("{key} 与“{}”按键冲突", layout.text(action))
            }
            Self::Assigned(key, action) => format!("{key} is used by {action}"),
        }
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Bindings {
    #[serde(default)]
    custom: BTreeMap<String, Pair>,
    #[serde(skip)]
    pub capture: Option<(usize, usize)>,
    #[serde(skip)]
    notice: Option<(usize, Conflict)>,
}
impl Bindings {
    fn pair(&self, b: &Binding) -> Pair {
        self.custom.get(b.0).cloned().unwrap_or_else(|| defaults(b))
    }
    #[cfg(feature = "quality-check")]
    pub(crate) fn capture_alternate(&mut self, command: Command) {
        let index = ACTIONS
            .iter()
            .position(|b| config::native(b.2, true) == command)
            .unwrap();
        self.toggle_capture(index, 1);
    }

    pub fn toggle_capture(&mut self, action: usize, slot: usize) {
        let target = (action, slot);
        self.capture = (self.capture != Some(target)).then_some(target);
        self.notice = None;
    }

    pub fn leave_panel(&mut self) {
        self.capture = None;
        self.notice = None;
    }

    fn customized(&self, binding: &Binding) -> bool {
        self.custom
            .get(binding.0)
            .is_some_and(|pair| pair != &defaults(binding))
    }

    pub(super) fn guide(&self, grid: bool) -> impl Iterator<Item = (&'static str, String)> + '_ {
        let scope = if grid { Grid } else { Loupe };
        ACTIONS
            .iter()
            .filter(move |b| b.1 == scope || b.1 == Both)
            .map(|b| {
                let keys = self.pair(b);
                let labels = keys.iter().flatten().map(Key::label).collect::<Vec<_>>();
                (
                    b.0,
                    if labels.is_empty() {
                        "—".into()
                    } else {
                        labels.join(" / ")
                    },
                )
            })
    }

    fn assign(&mut self, i: usize, slot: usize, key: Option<Key>) -> Result<(), Conflict> {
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
                return Err(Conflict::Reserved(key.label()));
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
                    return Err(if i == j {
                        Conflict::Duplicate
                    } else {
                        Conflict::Assigned(key.label(), other.0)
                    });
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
            .map(|b| config::native(b.2, grid))
    }
}
impl Viewer {
    pub fn shortcut_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dispatch_binding(Key::from_event(event), event.is_held, window, cx);
    }

    fn dispatch_binding(
        &mut self,
        key: Key,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.video.is_some()
            || self.editing()
            || self.management.picker.is_some()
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
        if window
            .context_stack()
            .iter()
            .any(|context| context.contains("PopupMenu") || context.contains("PopoverContent"))
        {
            return;
        }
        if !self.settings.open
            && self.bindings.capture.is_none()
            && let Some(binding) = config::resolve(&self.input_config, &key, self.grid.shown)
        {
            cx.stop_propagation();
            if !held || binding.repeat {
                let commands = binding.commands.clone();
                self.invoke_commands(&commands, window, cx);
            }
            return;
        }
        // Deletion advances the selection. Ignore auto-repeat so one press only
        // queues the original selection, even when the next photo loads quickly.
        if !self.settings.open
            && ((key.key == "delete" && key.modifiers == Modifiers::none())
                || (key.key == "backspace" && key.modifiers == Modifiers::command()))
        {
            if !held {
                self.run(
                    &Command::File(crate::operations::Action::Delete),
                    window,
                    cx,
                );
            }
            cx.stop_propagation();
            return;
        }
        if held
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
        if let Some((i, k)) = self.bindings.capture.take() {
            let new = (!matches!(key.key.as_str(), "backspace" | "delete")).then_some(key);
            self.bindings.notice = self.bindings.assign(i, k, new).err().map(|e| (i, e));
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
            Command::Edit(Manage::Color(Some(value))) => {
                let next = self.grid.summary(&self.session).toggled_color(value);
                Command::Edit(Manage::Color(next))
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
                            false,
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
                            false,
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
            || self.input_config.bindings.iter().any(config::mouse)
            || self.bindings.custom.values().flatten().flatten().any(|k| {
                k.key.starts_with("wheel_")
                    || matches!(k.key.as_str(), "back" | "forward" | "middle")
            })
    }
    pub fn binding_panel(&self, theme: &gpui_kit::component::Theme) -> Div {
        let keys = &self.bindings;
        let config = &self.input_config;
        let edit = self.layout.text("Edit input.toml");
        div()
            .child(
                row()
                    .flex_wrap()
                    .justify_between()
                    .child(self.layout.text("Key, wheel or mouse button · Delete to clear"))
                    .child(
                        row()
                            .flex_wrap()
                            .child(button(
                                "edit-input-config",
                                edit,
                                Command::Settings(Setting::EditInputConfig),
                                !self.settings.opening_input,
                            ).map(form_button).child(edit))
                            .child(button(
                                "reset-keys",
                                self.layout.text("Reset all keys"),
                                Command::Settings(Setting::ResetKeys),
                                ACTIONS.iter().any(|b| keys.customized(b)),
                            ).map(form_button).child(self.layout.text("Reset all"))),
                    ),
            )
            .when_some(self.settings.input_error.as_ref(), |d, error| {
                let label = self.layout.text("Could not open input.toml");
                d.child(gpui_kit::component::alert::Alert::error(
                    "input-open-error", format!("{label} · {error}"),
                ))
            })
            .when(!config.issues.is_empty(), |d| {
                let hint = if self.layout.chinese {
                    "input.toml 未生效，当前快捷键保持不变。"
                } else {
                    "input.toml was not applied. Current shortcuts are unchanged."
                };
                d.child(gpui_kit::component::alert::Alert::error("input-config-error", hint))
                    .children(config.issues.iter().map(|issue| div().text_color(theme.danger).child(issue.clone())))
            })
            .children(ACTIONS.iter().enumerate().map(|(i, b)| {
                let scope = self.layout.text(match b.1 {
                    Grid => "Grid view",
                    Loupe => "Loupe view",
                    Both => "Both views",
                });
                let action = self.layout.text(b.0);
                let controls = row()
                    .min_h(px(FIELD))
                    .child(div().flex_1().min_w_0().child(action))
                    .children(keys.pair(b).into_iter().enumerate().map(|(slot, k)| {
                        let active = keys.capture == Some((i, slot));
                        button(
                            ("binding", i * 2 + slot),
                            format!(
                                "{scope} · {action} · {} {}",
                                self.layout.text("Slot"),
                                slot + 1
                            ),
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
                            format!("{} · {action}", self.layout.text("Reset shortcut")),
                            Command::Settings(Setting::ResetKey(i)),
                            keys.customized(b),
                        )
                        .child(icon(IconName::RotateCcw, 13.)),
                    );
                div()
                    .when(i == 0 || ACTIONS[i - 1].1 != b.1, |d| {
                        d.child(
                            row()
                                .min_h(px(CONTROL))
                                .text_color(theme.muted_foreground)
                                .child(crate::ui::components::heading(scope)),
                        )
                    })
                    .child(controls)
                    .when_some(
                        keys.notice.as_ref().filter(|(index, _)| *index == i),
                        |d, (_, err)| {
                            d.child(gpui_kit::component::alert::Alert::error(
                                "binding-error",
                                err.message(&self.layout),
                            ))
                        },
                    )
            }))
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(if self.layout.chinese {
                        "首次编辑时会自动创建带说明的模板。文件映射优先于上方设置，保存后自动生效。"
                    } else {
                        "Editing creates a starter file if missing. File bindings override the settings above and reload on save."
                    }),
            )
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(config.path.clone()),
            )
    }
}
pub fn reset(bindings: &mut Bindings, index: usize) {
    bindings.leave_panel();
    let mut copy = bindings.clone();
    let pair = defaults(&ACTIONS[index]);
    copy.custom.insert(ACTIONS[index].0.into(), [None, None]);
    for (slot, key) in pair.into_iter().enumerate() {
        if let Err(e) = copy.assign(index, slot, key) {
            bindings.notice = Some((index, e));
            return;
        }
    }
    bindings.custom.remove(ACTIONS[index].0);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grid_activation_uses_the_same_folder_aware_command_as_enter() {
        let mut bindings = Bindings::default();
        let open = ACTIONS
            .iter()
            .position(|b| b.2 == ViewerCommand::OpenLoupe)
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
    fn capture_cancel_and_conflicts_preserve_the_original_pair() {
        let mut b = Bindings::default();
        b.toggle_capture(0, 0);
        assert_eq!(b.capture, Some((0, 0)));
        b.toggle_capture(0, 0);
        assert_eq!(b.capture, None);
        let left = defaults(&ACTIONS[0])[0].clone().unwrap();
        let duplicate = b.assign(0, 1, Some(left.clone())).unwrap_err();
        assert_eq!(
            duplicate.message(&Layout::default()),
            "两个键位不能使用同一个键"
        );
        let used = b.assign(1, 0, Some(left.clone())).unwrap_err();
        assert!(used.message(&Layout::default()).contains("上一张"));
        let reserved = Key {
            key: "g".into(),
            ..left
        };
        assert!(matches!(
            b.assign(0, 0, Some(reserved)),
            Err(Conflict::Reserved(_))
        ));
        assert!(!b.customized(&ACTIONS[0]));
        b.assign(0, 0, None).unwrap();
        b.assign(1, 1, Some(left)).unwrap();
        b.toggle_capture(0, 0);
        reset(&mut b, 0);
        assert!(b.capture.is_none());
        assert!(matches!(b.notice, Some((0, Conflict::Assigned(..)))));
        assert_eq!(b.pair(&ACTIONS[0]), [None, None]);
        reset(&mut b, 1);
        reset(&mut b, 0);
        assert!(!b.customized(&ACTIONS[0]));
        assert!(b.notice.is_none());
    }

    #[test]
    fn profile_restores_mouse_shortcuts_and_guide_without_transient_state() {
        use crate::app::profile::Profile;
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile::under(dir.path());
        std::fs::create_dir_all(profile.paths().data_dir).unwrap();
        let mut b = Bindings::default();
        let wheel = Key {
            key: "wheel_down".into(),
            modifiers: Modifiers::none(),
        };
        b.assign(0, 1, Some(wheel.clone())).unwrap();
        b.assign(1, 0, None).unwrap();
        b.toggle_capture(0, 0);
        b.notice = Some((1, Conflict::Duplicate));
        profile
            .save(Layout::default(), b, Default::default())
            .unwrap();
        let (_, saved, _) = Profile::under(dir.path()).preferences().unwrap();
        assert!(saved.capture.is_none() && saved.notice.is_none());
        assert_eq!(saved.resolve(&wheel, false), Some(Command::Previous));
        assert_eq!(saved.resolve(&wheel, true), None);
        let guide = saved.guide(false).collect::<BTreeMap<_, _>>();
        assert_eq!(guide["Previous photo"], "← / WHEEL_DOWN");
        assert_eq!(guide["Next photo"], "—");
        assert!(!guide.contains_key("Open loupe"));
        let grid = saved.guide(true).collect::<BTreeMap<_, _>>();
        assert_eq!(grid["Open loupe"], "Space");
        assert!(!grid.contains_key("Previous photo"));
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
