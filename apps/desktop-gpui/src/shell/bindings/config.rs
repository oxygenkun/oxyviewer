//! Adapt the shared, validated vocabulary to the same actions as the menus.
use super::{Command, Key, Manage, Setting};
use crate::workspace::Panel;
use gpui::{
    App, KeyBinding, KeyBindingContextPredicate, KeyBindingMetaIndex, Keystroke, Modifiers,
    NoAction,
};
use oxy_core::contracts::{
    InputBinding, InputConfig, InputKey, InputScope, PickLabel, ViewerCommand,
};

pub(super) fn native(command: ViewerCommand, grid: bool) -> Command {
    use ViewerCommand::*;
    match command {
        Left => Command::Move(-1, false, false),
        Right => Command::Move(1, false, false),
        Up => Command::Move(-1, true, false),
        Down => Command::Move(1, true, false),
        OpenLoupe => Command::OpenGridItem,
        Previous => Command::Previous,
        Next => Command::Next,
        CycleZoom => Command::CycleZoom,
        Focus => Command::Settings(Setting::Focus),
        ZoomIn => Command::Step(1),
        ZoomOut => Command::Step(-1),
        Fit => Command::Fit,
        Actual => Command::Actual,
        ShowGrid => Command::Grid,
        Navigator => Command::Settings(Setting::Navigator),
        ClearRating => Command::Edit(Manage::Rating(0)),
        Rating1 => Command::Edit(Manage::Rating(1)),
        Rating2 => Command::Edit(Manage::Rating(2)),
        Rating3 => Command::Edit(Manage::Rating(3)),
        Rating4 => Command::Edit(Manage::Rating(4)),
        Rating5 => Command::Edit(Manage::Rating(5)),
        Red => Command::Edit(Manage::Color(Some("Red"))),
        Yellow => Command::Edit(Manage::Color(Some("Yellow"))),
        Green => Command::Edit(Manage::Color(Some("Green"))),
        Blue => Command::Edit(Manage::Color(Some("Blue"))),
        Accept => Command::Edit(Manage::Pick(Some(PickLabel::Accepted))),
        Reject => Command::Edit(Manage::Pick(Some(PickLabel::Rejected))),
        ClearPick => Command::Edit(Manage::Pick(None)),
        RepeatTag => Command::RepeatTag,
        Sidebar => Command::Toggle(Panel::Sidebar),
        Inspector => Command::Toggle(Panel::Inspector),
        Settings => Command::Settings(Setting::Toggle),
        Metadata => Command::Settings(if grid { Setting::Grid } else { Setting::Loupe }),
        Sharpen => Command::Settings(Setting::Sharpen),
    }
}

fn name(key: &InputKey) -> &str {
    match key.key.as_str() {
        "arrowleft" => "left",
        "arrowright" => "right",
        "arrowup" => "up",
        "arrowdown" => "down",
        "mbtn_mid" => "middle",
        "mbtn_back" => "back",
        "mbtn_forward" => "forward",
        k => k,
    }
}

fn modifiers(key: &InputKey) -> Modifiers {
    Modifiers {
        control: key.ctrl,
        platform: key.meta,
        alt: key.alt,
        shift: key.shift,
        ..Default::default()
    }
}

pub(super) fn resolve<'a>(
    config: &'a InputConfig,
    key: &Key,
    grid: bool,
) -> Option<&'a InputBinding> {
    let scope = if grid {
        InputScope::Grid
    } else {
        InputScope::Loupe
    };
    config.bindings.iter().rev().find(|binding| {
        (binding.scope == InputScope::Both || binding.scope == scope)
            && name(&binding.input) == key.key
            && modifiers(&binding.input) == key.modifiers
    })
}

pub(super) fn mouse(binding: &InputBinding) -> bool {
    binding.input.key.starts_with("mbtn_") || binding.input.key.starts_with("wheel_")
}

// GPUI resolves keymap actions before on_key_down. Only shadow them inside
// the configured photo view so the normal listener still sees is_held.
pub(crate) fn install(config: &InputConfig, cx: &mut App) {
    // GPUI exposes whole-keymap replacement only. Keep all Kit, menu and
    // application bindings in their original order and remove just our layer.
    // Index 0 is user precedence, required to shadow untagged native actions.
    const FILE: KeyBindingMetaIndex = KeyBindingMetaIndex(0);
    let is_file =
        |key: &KeyBinding| key.meta() == Some(FILE) && key.action().as_any().is::<NoAction>();
    let keymap = cx.key_bindings();
    let keep = {
        let keymap = keymap.borrow();
        keymap.bindings().any(is_file).then(|| {
            keymap
                .bindings()
                .filter(|key| !is_file(key))
                .cloned()
                .collect::<Vec<_>>()
        })
    };
    let overrides = config
        .bindings
        .iter()
        .filter(|b| !mouse(b))
        .filter_map(|b| {
            let context = match b.scope {
                InputScope::Both => "Viewer",
                InputScope::Grid => "Viewer && GridView",
                InputScope::Loupe => "Viewer && PhotoLoupe",
            };
            let key = Keystroke {
                key: name(&b.input).into(),
                modifiers: modifiers(&b.input),
                key_char: None,
            };
            KeyBinding::load(
                &key.unparse(cx.platform_info().os),
                Box::new(NoAction),
                Some(KeyBindingContextPredicate::parse(context).unwrap().into()),
                false,
                None,
                cx,
            )
            .ok()
            .map(|key| key.with_meta(FILE))
        })
        .collect::<Vec<_>>();
    if let Some(bindings) = keep {
        cx.clear_key_bindings();
        cx.bind_keys(bindings.into_iter().chain(overrides));
    } else if !overrides.is_empty() {
        cx.bind_keys(overrides);
    }
}

impl crate::Viewer {
    pub(crate) fn refresh_input_config(&mut self, cx: &mut App) {
        let next = self.services.core.input_config.snapshot();
        if !std::sync::Arc::ptr_eq(&next, &self.input_config) {
            if self.input_config.bindings != next.bindings {
                install(&next, cx);
            }
            self.input_config = next;
        }
    }

    pub(crate) fn invoke_commands(
        &mut self,
        commands: &[ViewerCommand],
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        use crate::inspector::management::{Write, WriteOrigin};
        use oxy_core::contracts::{AssetKind, MetadataPatch};

        let grid = self.grid.shown;
        let mut actions = commands.iter().map(|&cmd| native(cmd, grid)).peekable();
        while let Some(action) = actions.next() {
            if !matches!(action, Command::Edit(_) | Command::RepeatTag) {
                self.invoke_binding(action, window, cx);
                continue;
            }
            if self.management.saving
                || self.operations.busy
                || self.smoke
                || self.probe.is_some()
                || grid && self.grid.focused_folder.is_some()
            {
                return;
            }
            let targets = self.grid.targets(&self.session);
            if targets.is_empty()
                || targets
                    .iter()
                    .any(|p| AssetKind::from_path(p) == Some(AssetKind::Video))
            {
                return;
            }
            if action == Command::RepeatTag {
                self.invoke_binding(action, window, cx);
                continue;
            }
            // One frozen target set and one write even for rating + color + pick.
            let mut patch = MetadataPatch::default();
            let mut current = action;
            loop {
                match current {
                    Command::Edit(Manage::Rating(n)) => patch.rating = Some((n != 0).then_some(n)),
                    Command::Edit(Manage::Color(Some(name))) => {
                        patch.color_label = Some(
                            self.grid
                                .summary(&self.session)
                                .toggled_color(name)
                                .map(str::to_owned),
                        );
                    }
                    Command::Edit(Manage::Pick(pick)) => patch.pick_label = Some(pick),
                    _ => return,
                }
                let Some(next) = actions.next_if(|cmd| matches!(cmd, Command::Edit(_))) else {
                    break;
                };
                current = next;
            }
            self.write_frozen(Write::Metadata(patch), targets, WriteOrigin::Direct, cx);
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_bindings_override_global_regardless_of_table_order() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("input.toml"),
            r#"[grid]
"Ctrl+MBTN_FORWARD" = false
[global]
"Ctrl+MBTN_FORWARD" = "ui.toggleInspector"
[loupe]
LEFT = "loupe.zoomOut"
"#,
        )
        .unwrap();
        let config = InputConfig::load(root.path());
        let key = Key {
            key: "forward".into(),
            modifiers: Modifiers {
                control: true,
                ..Default::default()
            },
        };
        assert!(resolve(&config, &key, true).unwrap().commands.is_empty());
        let loupe = resolve(&config, &key, false).unwrap();
        assert!(mouse(loupe));
        assert_eq!(
            native(loupe.commands[0], false),
            Command::Toggle(Panel::Inspector)
        );
        let left = Key {
            key: "left".into(),
            modifiers: Modifiers::none(),
        };
        assert!(resolve(&config, &left, true).is_none());
        assert_eq!(
            resolve(&config, &left, false).unwrap().commands,
            [ViewerCommand::ZoomOut]
        );
    }
}
