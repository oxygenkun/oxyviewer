//! Compile TOML into a flat, validated snapshot shared by both desktop hosts.
use super::{InputBinding, InputConfig, InputKey, InputScope, ViewerCommand, validate_at};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read},
    path::Path,
};
use toml_edit::{Document, Item, Table, Value};

type Actions<'a> = HashMap<&'a str, Vec<ViewerCommand>>;

// None is a missing file. Keep read failures distinct from an intentional removal.
pub(super) type Source = Result<Option<String>, String>;

pub(super) fn read(path: &Path) -> Source {
    const MAX_BYTES: u64 = 256 * 1024;
    let mut bytes = Vec::new();
    let result = std::fs::metadata(path).and_then(|metadata| {
        if !metadata.is_file() {
            return Err(io::Error::other("expected a regular file"));
        }
        File::open(path)?
            .take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
    });
    match result {
        Ok(n) if n as u64 > MAX_BYTES => Err("input.toml exceeds 256 KiB".into()),
        Ok(_) => String::from_utf8(bytes).map(Some).map_err(|error| {
            let offset = error.utf8_error().valid_up_to();
            let valid = &error.as_bytes()[..offset];
            let line = 1 + valid.iter().filter(|&&b| b == b'\n').count();
            let column = 1 + String::from_utf8_lossy(valid)
                .rsplit('\n')
                .next()
                .unwrap_or_default()
                .chars()
                .count();
            format!("input.toml:{line}:{column}: invalid UTF-8")
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("input.toml: {e}")),
    }
}

type Problem = (Option<usize>, String);

impl InputConfig {
    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("input.toml");
        Self::candidate(&path, &read(&path))
    }

    pub(super) fn candidate(path: &Path, source: &Source) -> Self {
        let mut config = Self {
            path: path.display().to_string(),
            ..Self::default()
        };
        match source {
            Ok(Some(text)) => config.compile(text),
            Ok(None) => {}
            Err(e) => config.issues.push(e.clone()),
        }
        if !config.issues.is_empty() {
            config.bindings.clear();
        }
        config
    }

    fn compile(&mut self, text: &str) {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let newlines: Vec<_> = text.match_indices('\n').map(|(i, _)| i).collect();
        let location = |offset: usize| {
            let offset = text.floor_char_boundary(offset);
            let rows = newlines.partition_point(|i| *i < offset);
            let start = if rows == 0 { 0 } else { newlines[rows - 1] + 1 };
            let column = 1 + text[start..offset].chars().count();
            format!("input.toml:{}:{column}", rows + 1)
        };
        let doc = match Document::parse(text) {
            Ok(doc) => doc,
            Err(e) => {
                let at = location(e.span().map_or(0, |s| s.start));
                self.issues.push(format!("{at}: {}", e.message()));
                return;
            }
        };
        let mut report = |table: &Table, key: &str, (offset, error): Problem| {
            let start = offset
                .or_else(|| {
                    table
                        .key(key)
                        .and_then(toml_edit::Key::span)
                        .map(|s| s.start)
                })
                .unwrap_or(0);
            self.issues
                .push(format!("{}: {key}: {error}", location(start)));
        };
        let root = doc.as_table();
        for (name, item) in root {
            if !matches!(name, "actions" | "global" | "grid" | "loupe") {
                report(
                    root,
                    name,
                    (
                        None,
                        "expected [actions], [global], [grid] or [loupe]".into(),
                    ),
                );
            } else if !item.is_table() {
                report(root, name, (None, "expected a table".into()));
            }
        }
        // Resolve names first. Action definitions contain only built-ins, so
        // references cannot form cycles or depend on declaration order.
        let mut actions = Actions::new();
        if let Some(table) = root.get("actions").and_then(Item::as_table) {
            for (name, item) in table {
                if name.is_empty() || name.trim() != name || name.contains('.') {
                    report(table, name, (None, "invalid action name".into()));
                    continue;
                }
                match sequence(item, None, InputScope::Both) {
                    Ok((_, commands)) => {
                        actions.insert(name, commands);
                    }
                    Err(e) => report(table, name, e),
                }
            }
        }
        // Both hosts search from the end. More specific bindings win even
        // when [global] appears last in the document.
        for (section, scope) in [
            ("global", InputScope::Both),
            ("grid", InputScope::Grid),
            ("loupe", InputScope::Loupe),
        ] {
            let Some(table) = root.get(section).and_then(Item::as_table) else {
                continue;
            };
            for (key, item) in table {
                match binding(key, item, scope, &actions) {
                    Ok(binding) => self.bindings.push(binding),
                    Err(e) => report(table, key, e),
                }
            }
        }
    }
}

fn binding(
    key: &str,
    item: &Item,
    scope: InputScope,
    actions: &Actions<'_>,
) -> Result<InputBinding, Problem> {
    let input = InputKey::parse(key).map_err(|e| (None, e))?;
    let (scope, commands) = if item.as_bool() == Some(false) {
        (scope, Vec::new())
    } else {
        sequence(item, Some(actions), scope)?
    };
    let repeat = matches!(commands.as_slice(), [cmd] if cmd.repeats());
    Ok(InputBinding {
        input,
        scope,
        commands,
        repeat,
    })
}

fn sequence(
    item: &Item,
    actions: Option<&Actions<'_>>,
    scope: InputScope,
) -> Result<(InputScope, Vec<ViewerCommand>), Problem> {
    let mut commands = Vec::new();
    let mut positions = Vec::new();
    let mut append = |value: &Value| -> Result<(), Problem> {
        let at = value.span().map(|span| span.start);
        let name = value
            .as_str()
            .ok_or_else(|| (at, "expected a command string".into()))?;
        if let Some(action) = name.strip_prefix("actions.") {
            let actions = actions.ok_or_else(|| {
                (
                    at,
                    "action definitions may only contain built-in commands".into(),
                )
            })?;
            commands.extend_from_slice(
                actions
                    .get(action)
                    .ok_or_else(|| (at, format!("unknown action '{action}'")))?,
            );
        } else {
            commands.push(ViewerCommand::parse(name).map_err(|e| (at, e))?);
        }
        if commands.len() > 32 {
            return Err((at, "at most 32 commands after expansion".into()));
        }
        positions.resize(commands.len(), at);
        Ok(())
    };
    if let Some(array) = item.as_array() {
        for value in array {
            append(value)?;
        }
    } else if let Some(value) = item.as_value() {
        append(value)?;
    } else {
        return Err((None, "expected a command string or array".into()));
    }
    let scope = validate_at(&commands, scope).map_err(|(index, message)| {
        let offset = positions
            .get(index)
            .copied()
            .flatten()
            .or_else(|| item.span().map(|span| span.start));
        (offset, message)
    })?;
    Ok((scope, commands))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ViewerCommand::*;

    fn compile(text: &str) -> InputConfig {
        InputConfig::candidate(Path::new("input.toml"), &Ok(Some(text.to_owned())))
    }

    #[test]
    fn loading_is_read_only_and_isolated_by_profile() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("input.toml");
        let missing = InputConfig::load(root.path());
        assert_eq!(missing.path, file.display().to_string());
        assert!(missing.issues.is_empty() && missing.bindings.is_empty() && !file.exists());
        let text = "\u{feff}[global]\r\n\"Ctrl+Shift+LEFT\" = 'loupe.previousAsset' # 上一张\r\n\
            WHEEL_UP = false\r\n[grid]\r\nMBTN_MID = 'grid.openLoupe'";
        std::fs::write(&file, text).unwrap();
        let config = InputConfig::load(root.path());
        assert!(config.issues.is_empty(), "{:?}", config.issues);
        assert_eq!(config.bindings.len(), 3);
        let first = &config.bindings[0];
        assert_eq!(first.scope, InputScope::Loupe);
        assert!(first.input.ctrl && first.input.shift && first.repeat);
        assert_eq!(first.input.key, "arrowleft");
        assert_eq!(config.bindings[1].scope, InputScope::Both);
        assert!(config.bindings[1].commands.is_empty());
        assert_eq!(config.bindings[2].input.key, "mbtn_mid");
        assert_eq!(std::fs::read_to_string(file).unwrap(), text);
    }

    #[test]
    fn shipped_example_reuses_an_action_on_keyboard_and_mouse() {
        let config = compile(include_str!("../../../../docs/examples/input.toml"));
        assert!(config.issues.is_empty(), "{:?}", config.issues);
        let lookup = |scope, key| {
            config
                .bindings
                .iter()
                .find(|b| b.scope == scope && b.input.key == key)
                .unwrap()
        };
        assert_eq!(
            lookup(InputScope::Grid, "v").commands,
            [Rating5, Green, Accept]
        );
        for key in ["v", "mbtn_forward"] {
            let batch = lookup(InputScope::Loupe, key);
            assert!(!batch.repeat);
            assert_eq!(batch.commands, [Rating5, Green, Accept, Next]);
        }
        assert!(lookup(InputScope::Loupe, "space").commands.is_empty());
    }

    #[test]
    fn actions_can_be_declared_later_and_are_validated_in_context() {
        let config = compile(
            r#"[loupe]
a = ["actions.pick", "marking.rating1"]
b = ["actions.next", "ui.toggleInspector"]
c = "actions.missing"
d = "actions.next"
[grid]
e = "actions.next"
[actions]
pick = "marking.rating5"
next = "loupe.nextAsset"
loop = "actions.loop"
"#,
        );
        assert!(config.bindings.is_empty());
        let valid = compile("[loupe]\nd = 'actions.next'\n[actions]\nnext = 'loupe.nextAsset'");
        assert_eq!(valid.bindings[0].commands, [Next]);
        assert!(valid.bindings[0].repeat);
        assert_eq!(config.issues.len(), 5);
        for line in [2, 3, 4, 7, 11] {
            assert!(
                config
                    .issues
                    .iter()
                    .any(|i| i.starts_with(&format!("input.toml:{line}:"))),
                "{:?}",
                config.issues
            );
        }
    }

    #[test]
    fn report_all_invalid_entries_and_reject_the_entire_file() {
        let config = compile(
            r#"[grid]
a = ["ui.toggleSidebar", "invalid"]
b = ["ui.toggleSidebar", false]
c = true
d = []
e = "ui.toggleSidebar; ui.toggleInspector"
"Ctrl+Ctrl+a" = "ui.settings"
"Cmd+Meta+a" = "ui.settings"
Delete = "ui.settings"
MBTN_LEFT = false
[typo]
x = "marking.rating5"
[loupe]
f = "loupe.fit"
"#,
        );
        assert!(config.bindings.is_empty());
        assert_eq!(config.issues.len(), 10);
    }

    #[test]
    fn command_limit_applies_after_expansion() {
        let commands = "\"ui.toggleMetadata\",".repeat(16);
        let prefix = format!("[actions]\nx = [{commands}]\n[global]\n");
        let valid = compile(&format!("{prefix}a = ['actions.x','actions.x']"));
        assert_eq!(valid.bindings[0].commands.len(), 32);
        let invalid = compile(&format!(
            "{prefix}b = ['actions.x','actions.x','actions.x']"
        ));
        assert!(invalid.bindings.is_empty());
        assert_eq!(invalid.issues.len(), 1);
    }

    #[test]
    fn invalid_toml_rejects_the_document_and_reports_the_line() {
        let config = compile("[grid]\na = 'ui.settings'\na = false");
        assert!(config.bindings.is_empty());
        assert!(
            config.issues[0].contains("input.toml:3:"),
            "{:?}",
            config.issues
        );
    }

    #[test]
    fn bad_file_does_not_replace_preferences_or_abort_startup() {
        let root = tempfile::tempdir().unwrap();
        for bytes in [vec![0xff], vec![b'a'; 256 * 1024 + 1]] {
            std::fs::write(root.path().join("input.toml"), &bytes).unwrap();
            let config = InputConfig::load(root.path());
            assert!(config.bindings.is_empty());
            assert_eq!(config.issues.len(), 1);
        }
    }
}
