//! Window-independent vocabulary and input.toml compiler. Only the desktop hosts
//! have a focused view, a selection and the authority to dispatch a command.
use serde::{Deserialize, Serialize, de::value::StrDeserializer};
mod config;
mod reload;
pub use reload::InputConfigStore;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "contracts", derive(ts_rs::TS))]
pub enum ViewerCommand {
    #[serde(rename = "grid.moveLeft")]
    Left,
    #[serde(rename = "grid.moveRight")]
    Right,
    #[serde(rename = "grid.moveUp")]
    Up,
    #[serde(rename = "grid.moveDown")]
    Down,
    #[serde(rename = "grid.openLoupe")]
    OpenLoupe,
    #[serde(rename = "loupe.previousAsset")]
    Previous,
    #[serde(rename = "loupe.nextAsset")]
    Next,
    #[serde(rename = "loupe.toggleFocusAreas")]
    Focus,
    #[serde(rename = "loupe.cycleZoom")]
    CycleZoom,
    #[serde(rename = "loupe.zoomIn")]
    ZoomIn,
    #[serde(rename = "loupe.zoomOut")]
    ZoomOut,
    #[serde(rename = "loupe.fit")]
    Fit,
    #[serde(rename = "loupe.actual")]
    Actual,
    #[serde(rename = "loupe.showGrid")]
    ShowGrid,
    #[serde(rename = "loupe.toggleNavigator")]
    Navigator,
    #[serde(rename = "marking.rating1")]
    Rating1,
    #[serde(rename = "marking.rating2")]
    Rating2,
    #[serde(rename = "marking.rating3")]
    Rating3,
    #[serde(rename = "marking.rating4")]
    Rating4,
    #[serde(rename = "marking.rating5")]
    Rating5,
    #[serde(rename = "marking.clearRating")]
    ClearRating,
    #[serde(rename = "marking.colorRed")]
    Red,
    #[serde(rename = "marking.colorYellow")]
    Yellow,
    #[serde(rename = "marking.colorGreen")]
    Green,
    #[serde(rename = "marking.colorBlue")]
    Blue,
    #[serde(rename = "marking.accept")]
    Accept,
    #[serde(rename = "marking.reject")]
    Reject,
    #[serde(rename = "marking.clearPick")]
    ClearPick,
    #[serde(rename = "marking.repeatLastTag")]
    RepeatTag,
    #[serde(rename = "ui.toggleSidebar")]
    Sidebar,
    #[serde(rename = "ui.toggleInspector")]
    Inspector,
    #[serde(rename = "ui.toggleMetadata")]
    Metadata,
    #[serde(rename = "ui.toggleSharpening")]
    Sharpen,
    #[serde(rename = "ui.settings")]
    Settings,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "contracts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum InputScope {
    Both,
    Grid,
    Loupe,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "contracts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct InputKey {
    pub key: String,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "contracts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct InputBinding {
    pub input: InputKey,
    pub scope: InputScope,
    pub commands: Vec<ViewerCommand>,
    pub repeat: bool,
}

#[derive(Clone, Default, Debug, Serialize, PartialEq, Eq)]
#[cfg_attr(feature = "contracts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct InputConfig {
    pub path: String,
    pub bindings: Vec<InputBinding>,
    pub issues: Vec<String>,
}

impl InputKey {
    fn parse(text: &str) -> Result<Self, String> {
        let text = text.to_ascii_lowercase();
        let mut parts = text.split('+');
        let key = match parts.next_back().unwrap_or_default() {
            "left" => "arrowleft",
            "right" => "arrowright",
            "up" => "arrowup",
            "down" => "arrowdown",
            "plus" => "+",
            "sharp" => "#",
            k @ ("arrowleft" | "arrowright" | "arrowup" | "arrowdown" | "space" | "home"
            | "end" | "pageup" | "pagedown" | "enter" | "mbtn_mid" | "mbtn_back"
            | "mbtn_forward" | "wheel_up" | "wheel_down" | "wheel_left" | "wheel_right") => k,
            k if k.len() == 1 && k.as_bytes()[0].is_ascii_graphic() => k,
            k if k
                .strip_prefix('f')
                .and_then(|n| n.parse::<u8>().ok())
                .is_some_and(|n| (1..=24).contains(&n)) =>
            {
                k
            }
            _ => return Err(format!("unknown or reserved key '{text}'")),
        };
        let mut input = Self {
            key: key.into(),
            ctrl: false,
            alt: false,
            shift: false,
            meta: false,
        };
        for part in parts {
            let flag = match part {
                "ctrl" => &mut input.ctrl,
                "shift" => &mut input.shift,
                "alt" => &mut input.alt,
                "meta" | "cmd" => &mut input.meta,
                _ => return Err(format!("unknown modifier '{part}'")),
            };
            if *flag {
                return Err(format!("duplicate modifier '{part}'"));
            }
            *flag = true;
        }
        Ok(input)
    }
}

impl ViewerCommand {
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::deserialize(StrDeserializer::<serde::de::value::Error>::new(text))
            .map_err(|_| format!("unknown command '{text}'"))
    }

    fn scope(self) -> InputScope {
        use ViewerCommand::*;
        match self {
            Left | Right | Up | Down | OpenLoupe => InputScope::Grid,
            Previous | Next | Focus | CycleZoom | ZoomIn | ZoomOut | Fit | Actual | ShowGrid
            | Navigator => InputScope::Loupe,
            _ => InputScope::Both,
        }
    }

    fn repeats(self) -> bool {
        use ViewerCommand::*;
        matches!(
            self,
            Left | Right | Up | Down | Previous | Next | ZoomIn | ZoomOut
        )
    }
}

/// Validate the entire sequence before dispatch. A view or selection change may
/// require asynchronous paging, so no later command may target its result.
pub fn validate_commands(
    commands: &[ViewerCommand],
    scope: InputScope,
) -> Result<InputScope, String> {
    validate_at(commands, scope).map_err(|(_, message)| message)
}

fn validate_at(
    commands: &[ViewerCommand],
    mut scope: InputScope,
) -> Result<InputScope, (usize, String)> {
    use ViewerCommand::*;
    if commands.is_empty() {
        return Err((0, "expected at least one command".into()));
    }
    let mut terminal = false;
    // Adjacent edits to different fields are one metadata patch. The tag
    // workflow is separate and cannot share that transaction.
    let mut marks = std::collections::HashSet::new();
    let mut previous_mark = false;
    for (index, &cmd) in commands.iter().enumerate() {
        if terminal {
            return Err((
                index,
                "navigation and opening settings must come last".into(),
            ));
        }
        match (scope, cmd.scope()) {
            (InputScope::Both, required) => scope = required,
            (_, InputScope::Both) => {}
            (current, required) if current != required => {
                return Err((index, "incompatible view".into()));
            }
            _ => {}
        }
        terminal = matches!(
            cmd,
            Left | Right | Up | Down | OpenLoupe | Previous | Next | ShowGrid | Settings
        );
        let field = match cmd {
            Rating1 | Rating2 | Rating3 | Rating4 | Rating5 | ClearRating => Some("rating"),
            Red | Yellow | Green | Blue => Some("color"),
            Accept | Reject | ClearPick => Some("pick"),
            RepeatTag => Some("tag"),
            _ => None,
        };
        if let Some(field) = field {
            if !marks.is_empty() && (!previous_mark || field == "tag" || marks.contains("tag")) {
                return Err((
                    index,
                    "group metadata commands together and bind tag edits separately".into(),
                ));
            }
            if !marks.insert(field) {
                return Err((index, format!("duplicate {field} operation")));
            }
        }
        previous_mark = field.is_some();
    }
    Ok(scope)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ViewerCommand::*;

    #[test]
    fn validate_the_whole_sequence_before_dispatch() {
        for sequence in [
            &[Next, Rating1][..],
            &[Down, OpenLoupe],
            &[Red, RepeatTag],
            &[Rating1, Rating2],
            &[Settings, Sidebar],
            &[Rating1, Sidebar, Accept],
            &[Fit, Left],
            &[],
        ] {
            assert!(
                validate_commands(sequence, InputScope::Both).is_err(),
                "{sequence:?}"
            );
        }
        assert_eq!(
            validate_commands(&[Rating5, Green, Accept, Next], InputScope::Both),
            Ok(InputScope::Loupe)
        );
    }
}
