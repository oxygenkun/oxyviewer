//! The menu, keyboard and clickable controls use the same commands.
use crate::{Viewer, management::Manage, workspace::Panel};
use gpui::{
    Action, App, ClipboardItem, Context, KeyBinding, KeyDownEvent, Menu, MenuItem, ScrollStrategy,
    Window,
};
use oxy_core::contracts::PickLabel;

#[derive(Action, Clone, Copy, Debug, PartialEq)]
#[action(no_json)]
pub enum Command {
    Edit(Manage),
    Open,
    AddFolder,
    Tree(usize, bool),
    Grid,
    Loupe,
    Size(isize),
    Move(isize, bool, bool),
    All,
    OpenRoot(usize),
    More,
    Previous,
    Next,
    Select(usize),
    Toggle(Panel),
    Zoom,
    Step(i32),
    Fit,
    Actual,
    Find,
    ClearFind,
    Shortcuts,
    CopyPath,
    FullScreen,
    Escape,
    Tab,
    BackTab,
    Close,
    Quit,
}

#[cfg(target_os = "macos")]
pub const MOD: &str = "⌘";
#[cfg(not(target_os = "macos"))]
pub const MOD: &str = "Ctrl+";

pub fn install(cx: &mut App) {
    use Command::*;
    let key = |mac, other| {
        if cfg!(target_os = "macos") {
            mac
        } else {
            other
        }
    };
    cx.bind_keys([
        KeyBinding::new(key("cmd-o", "ctrl-o"), Open, None),
        KeyBinding::new(key("cmd-shift-o", "ctrl-shift-o"), AddFolder, None),
        KeyBinding::new(key("cmd-f", "ctrl-f"), Find, None),
        KeyBinding::new(key("cmd-b", "ctrl-b"), Toggle(Panel::Sidebar), None),
        KeyBinding::new(key("cmd-i", "ctrl-i"), Toggle(Panel::Inspector), None),
        KeyBinding::new(key("cmd-0", "ctrl-0"), Fit, None),
        KeyBinding::new(key("cmd-1", "ctrl-1"), Actual, None),
        KeyBinding::new(key("cmd-w", "ctrl-w"), Close, None),
        KeyBinding::new(key("cmd-q", "ctrl-q"), Quit, None),
        KeyBinding::new("f11", FullScreen, None),
        KeyBinding::new("escape", Escape, None),
        KeyBinding::new("tab", Tab, None),
        KeyBinding::new("shift-tab", BackTab, None),
        KeyBinding::new("=", Step(1), Some("Viewer")),
        KeyBinding::new("-", Step(-1), Some("Viewer")),
        KeyBinding::new("0", Edit(Manage::Rating(0)), Some("Viewer")),
        KeyBinding::new("1", Edit(Manage::Rating(1)), Some("Viewer")),
        KeyBinding::new("2", Edit(Manage::Rating(2)), Some("Viewer")),
        KeyBinding::new("3", Edit(Manage::Rating(3)), Some("Viewer")),
        KeyBinding::new("4", Edit(Manage::Rating(4)), Some("Viewer")),
        KeyBinding::new("5", Edit(Manage::Rating(5)), Some("Viewer")),
        KeyBinding::new(
            "p",
            Edit(Manage::Pick(Some(PickLabel::Accepted))),
            Some("Viewer"),
        ),
        KeyBinding::new(
            "x",
            Edit(Manage::Pick(Some(PickLabel::Rejected))),
            Some("Viewer"),
        ),
        KeyBinding::new("u", Edit(Manage::Pick(None)), Some("Viewer")),
        KeyBinding::new("g", Grid, Some("Viewer")),
        KeyBinding::new("enter", Loupe, Some("Viewer")),
        KeyBinding::new("e", Loupe, Some("Viewer")),
        KeyBinding::new(key("cmd-a", "ctrl-a"), All, Some("Viewer")),
        KeyBinding::new("left", Move(-1, false, false), Some("Viewer")),
        KeyBinding::new("right", Move(1, false, false), Some("Viewer")),
        KeyBinding::new("up", Move(-1, true, false), Some("Viewer")),
        KeyBinding::new("down", Move(1, true, false), Some("Viewer")),
        KeyBinding::new("shift-left", Move(-1, false, true), Some("Viewer")),
        KeyBinding::new("shift-right", Move(1, false, true), Some("Viewer")),
        KeyBinding::new("shift-up", Move(-1, true, true), Some("Viewer")),
        KeyBinding::new("shift-down", Move(1, true, true), Some("Viewer")),
        KeyBinding::new("space", Zoom, Some("Viewer")),
        KeyBinding::new("f1", Shortcuts, None),
    ]);
    cx.set_menus([
        Menu::new("OxyViewer").items([MenuItem::action("Quit OxyViewer", Quit)]),
        Menu::new("File").items([
            MenuItem::action("Open photos…", Open),
            MenuItem::action("Add library folder…", AddFolder),
            MenuItem::action("Find in session", Find),
            MenuItem::action("Close window", Close),
        ]),
        Menu::new("View").items([
            MenuItem::action("Toggle sidebar", Toggle(Panel::Sidebar)),
            MenuItem::action("Toggle inspector", Toggle(Panel::Inspector)),
            MenuItem::separator(),
            MenuItem::action("Fit to window", Fit),
            MenuItem::action("Actual pixels", Actual),
            MenuItem::action("Toggle full screen", FullScreen),
        ]),
        Menu::new("Help").items([MenuItem::action("Keyboard shortcuts", Shortcuts)]),
    ]);
}

impl Viewer {
    pub fn can_load(&self) -> bool {
        !self.smoke && !self.picking
    }

    pub fn run(&mut self, cmd: &Command, window: &mut Window, cx: &mut Context<Self>) {
        use Command::*;
        if self.management.draft.is_some()
            && !matches!(
                *cmd,
                Escape | Edit(Manage::Cancel | Manage::Save) | Quit | Close
            )
        {
            return;
        }
        match *cmd {
            Escape if self.management.draft.is_some() => self.management.draft = None,
            Edit(op) => self.manage(op, window, cx),
            Close => {
                window.remove_window();
                return;
            }
            Quit => {
                cx.quit();
                return;
            }
            Tab | BackTab => {
                self.finding = false;
                if *cmd == Tab {
                    window.focus_next(cx);
                } else {
                    window.focus_prev(cx);
                }
                cx.notify();
                return;
            }
            FullScreen => window.toggle_fullscreen(),
            Open if self.can_load() => self.open(false, cx),
            AddFolder if self.can_load() && !self.library.busy => self.open(true, cx),
            OpenRoot(index) if self.can_load() => {
                if let Some(root) = self.library.roots.get(index) {
                    self.browse(crate::library::Operation::Open(root.clone()), cx);
                }
            }
            More if self.can_load() => {
                if let Some(cursor) = self.library.next.clone() {
                    self.browse(crate::library::Operation::More(cursor), cx);
                }
            }
            Tree(i, expand) if self.can_load() => {
                if let Some((_, path, expanded, _)) = self.library.nodes.get(i)
                    && let Some(id) = self.library.session.clone()
                {
                    if expand {
                        self.tree(Some((path.clone(), !*expanded)), cx);
                    } else {
                        self.browse(crate::library::Operation::Directory(id, path.clone()), cx);
                    }
                }
            }
            Grid => {
                self.grid.shown = true;
                if let Some(pos) = self.session.position() {
                    self.grid.reveal(pos);
                }
            }
            Loupe if self.session.selected.is_some() => self.grid.shown = false,
            Size(delta) => self.grid.size = self.grid.size.saturating_add_signed(delta).min(3),
            All if self.grid.shown => {
                self.grid.selected = self.session.visible.iter().copied().collect();
            }
            Move(step, vertical, extend) if self.can_load() => {
                let delta = if vertical && self.grid.shown {
                    step * self.grid.columns.max(1) as isize
                } else {
                    step
                };
                if let Some(index) = self.session.neighbor(delta) {
                    self.grid
                        .select(&self.session.visible, index, extend, false);
                    self.load(index, cx);
                    if let Some(pos) = self.session.position() {
                        self.grid.reveal(pos);
                    }
                }
            }
            Previous | Next if self.can_load() => {
                if let Some(index) = self.session.neighbor(if *cmd == Previous { -1 } else { 1 }) {
                    self.grid.select(&self.session.visible, index, false, false);
                    self.load(index, cx);
                }
            }
            Select(index) if self.can_load() => {
                self.grid.select(&self.session.visible, index, false, false);
                self.load(index, cx);
                if let Some(pos) = self.session.position() {
                    self.grid.reveal(pos);
                }
            }
            Step(step) if !self.grid.shown => self.zoom_by(1.25_f32.powi(step)),
            Zoom if self.grid.shown => self.grid.shown = false,
            Zoom | Fit | Actual if self.photo.is_some() => {
                self.loupe.reset();
                self.zoom = *cmd == Actual || (*cmd == Zoom && !self.zoom);
            }
            Toggle(Panel::Sidebar) => self.layout.sidebar = !self.layout.sidebar,
            Toggle(Panel::Inspector) => self.layout.inspector = !self.layout.inspector,
            Find => {
                self.layout.sidebar = true;
                self.finding = true;
                window.focus(&self.focus, cx);
                cx.notify();
                return;
            }
            ClearFind => self.filter(String::new()),
            Escape if self.finding || !self.session.query.is_empty() => self.filter(String::new()),
            Escape if self.shortcuts => self.shortcuts = false,
            Escape if !self.zoom && self.session.len() > 0 => self.grid.shown = true,
            Escape => self.zoom = false,
            Shortcuts => {
                self.shortcuts = !self.layout.sidebar || !self.shortcuts;
                self.layout.sidebar = true;
            }
            CopyPath => {
                if let Some(path) = self.session.current() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        path.to_string_lossy().into_owned(),
                    ));
                }
            }
            _ => return,
        }
        self.finding = false;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn filter(&mut self, text: String) {
        self.session.filter(text);
        self.grid.reveal(0);
        if self.session.query.is_empty()
            && let Some(row) = self.session.position()
        {
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        } else if !self.session.visible.is_empty() {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }

    /// Incremental name matching, restricted to paths the user already chose.
    pub fn type_filter(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.finding && self.management.draft.is_none() {
            return;
        }
        let key = &event.keystroke;
        let mut text = self
            .management
            .draft
            .as_ref()
            .map_or_else(|| self.session.query.clone(), |(_, t)| t.clone());
        match key.key.as_str() {
            "enter" if self.management.draft.is_some() => {
                self.run(&Command::Edit(Manage::Save), window, cx);
                return;
            }
            "enter" => {
                if let Some(&index) = self.session.visible.first() {
                    self.run(&Command::Select(index), window, cx);
                }
                return;
            }
            "backspace" => {
                text.pop();
            }
            "v" if key.modifiers.secondary(cx) => {
                if let Some(value) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    text.push_str(value.trim());
                }
            }
            _ if key.modifiers.control || key.modifiers.platform => return,
            "space" => text.push(' '),
            _ => {
                let Some(value) = &key.key_char else { return };
                if value.chars().any(char::is_control) {
                    return;
                }
                text.push_str(value);
            }
        }
        if let Some((_, value)) = &mut self.management.draft {
            *value = text;
        } else {
            self.filter(text);
        }
        cx.stop_propagation();
        cx.notify();
    }
}
