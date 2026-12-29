//! The menu, keyboard and clickable controls use the same commands.
use crate::{Viewer, inspector::management::Manage, loupe::video::Player, workspace::Panel};
use gpui::{Action, App, Context, KeyBinding, Menu, MenuItem, ScrollStrategy, Window};
use oxy_core::contracts::PickLabel;

#[derive(Action, Clone, Copy, Debug, PartialEq)]
#[action(no_json)]
pub enum Command {
    #[cfg(any(debug_assertions, feature = "quality-check"))]
    Queues(crate::diagnostics::dashboard::Control),
    Folder(crate::browsing::directory::Folder),
    Edit(Manage),
    Catalog(crate::browsing::catalog::Browse),
    File(crate::operations::Action),
    Settings(crate::settings::Setting),
    Guide(crate::shell::guidance::Guide),
    OpenVideo,
    ToggleVideo,
    MuteVideo,
    Open,
    AddFolder,
    RetryImports,
    DismissImports,
    ImportDetails,
    Tree(usize, bool),
    Grid,
    Loupe,
    OpenGridItem,
    Size(isize),
    Portrait(bool),
    GroupBursts,
    Burst(usize),
    Move(isize, bool, bool),
    All,
    OpenRoot(usize),
    Parked(usize, usize, bool),
    RetryRoot(usize),
    RelinkRoot(usize),
    More,
    Previous,
    Next,
    Select(usize),
    Toggle(Panel),
    CycleZoom,
    Zoom,
    Step(i32),
    Fit,
    Actual,
    Find,
    ClearFind,
    RetrySearchTags,
    SearchTag(i64),
    TagMode(bool),
    Shortcuts,
    Filters,
    RepeatTag,
    FullScreen,
    Escape,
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
    #[cfg(any(debug_assertions, feature = "quality-check"))]
    cx.bind_keys([KeyBinding::new(
        "ctrl-shift-d",
        Queues(crate::diagnostics::dashboard::Control::Toggle),
        None,
    )]);
    cx.bind_keys([
        KeyBinding::new(
            key("cmd-,", "ctrl-,"),
            Settings(crate::settings::Setting::Toggle),
            None,
        ),
        KeyBinding::new(
            "f5",
            File(crate::operations::Action::Refresh),
            Some("Viewer"),
        ),
        KeyBinding::new(
            "f2",
            File(crate::operations::Action::Rename),
            Some("Viewer"),
        ),
        KeyBinding::new("g", Grid, Some("VideoLoupe")),
        KeyBinding::new("m", MuteVideo, Some("VideoLoupe")),
        KeyBinding::new("space", ToggleVideo, Some("VideoLoupe")),
        KeyBinding::new("left", Previous, Some("VideoLoupe")),
        KeyBinding::new("right", Next, Some("VideoLoupe")),
        KeyBinding::new(key("cmd-o", "ctrl-o"), Open, None),
        KeyBinding::new(key("cmd-shift-o", "ctrl-shift-o"), AddFolder, None),
        KeyBinding::new(key("cmd-f", "ctrl-f"), Find, Some("Viewer")),
        KeyBinding::new(key("cmd-k", "ctrl-k"), Find, Some("Viewer")),
        KeyBinding::new(key("cmd-b", "ctrl-b"), Toggle(Panel::Sidebar), None),
        KeyBinding::new(key("cmd-i", "ctrl-i"), Toggle(Panel::Inspector), None),
        KeyBinding::new(key("cmd-0", "ctrl-0"), Fit, None),
        KeyBinding::new(key("cmd-1", "ctrl-1"), Actual, None),
        KeyBinding::new(key("cmd-w", "ctrl-w"), Close, None),
        KeyBinding::new(key("cmd-q", "ctrl-q"), Quit, None),
        KeyBinding::new("f11", FullScreen, None),
        // Let Kit dismiss the active menu without changing selection or view.
        KeyBinding::new("escape", Escape, Some("!PopupMenu && !PopoverContent")),
        KeyBinding::new("=", Step(1), Some("Viewer")),
        KeyBinding::new("-", Step(-1), Some("Viewer")),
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
        KeyBinding::new("enter", OpenGridItem, Some("Viewer")),
        KeyBinding::new("e", Loupe, Some("Viewer")),
        KeyBinding::new(key("cmd-a", "ctrl-a"), All, Some("Viewer")),
        KeyBinding::new("shift-left", Move(-1, false, true), Some("Viewer")),
        KeyBinding::new("shift-right", Move(1, false, true), Some("Viewer")),
        KeyBinding::new("shift-up", Move(-1, true, true), Some("Viewer")),
        KeyBinding::new("shift-down", Move(1, true, true), Some("Viewer")),
        KeyBinding::new("f1", Shortcuts, None),
    ]);
}
pub fn menus(cx: &mut App, layout: crate::workspace::Layout) {
    use Command::*;
    cx.set_menus([
        Menu::new(layout.text("OxyViewer")).items([
            MenuItem::action(
                layout.text("Settings…"),
                Settings(crate::settings::Setting::Toggle),
            ),
            MenuItem::action(layout.text("Quit OxyViewer"), Quit),
        ]),
        Menu::new(layout.text("File")).items([
            MenuItem::action(layout.text("Open photos…"), Open),
            MenuItem::action(layout.text("Open video…"), OpenVideo),
            MenuItem::action(layout.text("Add library folder…"), AddFolder),
            MenuItem::action(layout.text("Find in session"), Find),
            MenuItem::action(
                layout.text("Photo actions…"),
                File(crate::operations::Action::Menu),
            ),
            MenuItem::action(
                layout.text("Refresh folder"),
                File(crate::operations::Action::Refresh),
            ),
            MenuItem::action(layout.text("Close window"), Close),
        ]),
        Menu::new(layout.text("View")).items([
            MenuItem::action(layout.text("Toggle sidebar"), Toggle(Panel::Sidebar)),
            MenuItem::action(layout.text("Toggle inspector"), Toggle(Panel::Inspector)),
            MenuItem::separator(),
            MenuItem::action(layout.text("Fit to window"), Fit),
            MenuItem::action(layout.text("Actual pixels"), Actual),
            MenuItem::action(layout.text("Toggle full screen"), FullScreen),
        ]),
        Menu::new(layout.text("Help")).items([MenuItem::action(
            layout.text("Keyboard shortcuts"),
            Shortcuts,
        )]),
    ]);
}

// Native playback draws above the workspace. Leave it before changing results
// or opening an overlay. Keep unrelated edits out of the player key context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VideoRoute {
    Player,
    Workspace,
    Leave,
}

fn video_route(cmd: Command, gallery: bool) -> VideoRoute {
    use Command::*;
    if !gallery {
        return VideoRoute::Player;
    }
    match cmd {
        Toggle(_)
        | Filters
        | Shortcuts
        | More
        | ImportDetails
        | DismissImports
        | File(crate::operations::Action::StopSync) => VideoRoute::Workspace,
        Open
        | OpenVideo
        | AddFolder
        | Tree(..)
        | OpenRoot(_)
        | RetryRoot(_)
        | RelinkRoot(_)
        | Parked(..)
        | Folder(_)
        | Catalog(_)
        | Find
        | ClearFind
        | SearchTag(_)
        | Settings(_)
        | Edit(Manage::Filter(_))
        | File(crate::operations::Action::Refresh)
        | RetryImports => VideoRoute::Leave,
        _ => VideoRoute::Player,
    }
}

impl Viewer {
    pub fn can_load(&self) -> bool {
        self.closing.is_none()
            && !self.smoke
            && !self.picking
            && !self.operations.open
            && !self.settings.open
            && self.management.draft.is_none()
    }

    fn open_loupe(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.grid.loupe_target(&self.session) else {
            return;
        };
        if self.session.selected != Some(index) {
            self.grid.select(self.session.tiles(), index, false, false);
            self.load(index, cx);
        }
        self.grid.shown = false;
        if let Some(request) = self.grid.deferred_preview.take() {
            self.request_preview(request, cx);
        }
    }

    fn leave_video(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.video = None;
        if self.gallery_video {
            self.gallery_video = false;
            self.grid.shown = true;
            if let Some(pos) = self.grid_position() {
                self.grid.reveal(pos);
            }
            if let Some(index) = self.session.selected {
                self.load(index, cx);
            }
        } else if std::mem::take(&mut self.loupe.deferred_details) {
            self.preload_neighbor_details();
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn run(&mut self, cmd: &Command, window: &mut Window, cx: &mut Context<Self>) {
        use Command::*;
        if !matches!(cmd, Move(..) | Previous | Next) {
            self.grid.pending_step = None;
        }
        let route = video_route(*cmd, self.gallery_video);
        if self.gallery_video && route == VideoRoute::Leave {
            self.leave_video(window, cx);
        }
        if let Some(video) = &self.video
            && route == VideoRoute::Player
        {
            match cmd {
                Previous | Next | Select(_) if self.gallery_video => {
                    let delta = if *cmd == Previous { -1 } else { 1 };
                    let next = match cmd {
                        Select(i) => self.session.visible.contains(i).then_some(*i),
                        _ if self.step_snapshot(delta, false, cx) => {
                            window.focus(&self.focus, cx);
                            return;
                        }
                        _ => self.session.neighbor(delta),
                    };
                    if let Some(index) = next
                        && Some(index) != self.session.selected
                    {
                        self.grid.select(&self.session.visible, index, false, false);
                        self.load(index, cx);
                        window.focus(&self.focus, cx);
                    }
                }
                Escape if video.update(cx, |player, cx| player.close_panel(window, cx)) => {}
                Escape | Grid => self.leave_video(window, cx),
                MuteVideo => video.update(cx, Player::toggle_mute),
                ToggleVideo => video.update(cx, Player::toggle),
                Close | Quit => {
                    self.video = None;
                    self.close_window(window, cx);
                }
                FullScreen => window.toggle_fullscreen(),
                _ => return,
            }
            return;
        }
        if self.closing.is_some() {
            return;
        }
        #[cfg(any(debug_assertions, feature = "quality-check"))]
        if self.dashboard.open || matches!(cmd, Queues(_)) {
            use crate::diagnostics::dashboard::Control;
            match *cmd {
                Queues(action) if self.dashboard.open || self.can_load() && !self.editing() => {
                    self.queues(action, cx);
                }
                Escape => self.queues(Control::Toggle, cx),
                Close | Quit => self.close_window(window, cx),
                _ => return,
            }
            self.settings.open = self.dashboard.open;
            window.focus(
                if self.dashboard.open {
                    &self.modal_focus
                } else {
                    &self.focus
                },
                cx,
            );
            return;
        }
        if *cmd == Escape && self.bindings.capture.take().is_some() {
            cx.notify();
            return;
        }
        if self.settings.open || self.operations.open {
            match *cmd {
                Escape if self.settings.open => {
                    self.setting(crate::settings::Setting::Toggle, window, cx);
                }
                Escape => self.file_action(crate::operations::Action::Close, window, cx),
                Settings(_) if self.settings.open => {}
                File(crate::operations::Action::Recover(_)) if self.settings.open => {}
                File(_) if self.operations.open => {}
                Close | Quit => {}
                _ => return,
            }
            if *cmd == Escape {
                window.focus(&self.focus, cx);
                cx.notify();
                return;
            }
        }
        // A pending removal can still be withdrawn while editing a tag or searching.
        use crate::operations::Action::{DismissFailure, Undo};
        if let File(op @ (Undo(_) | DismissFailure(_))) = *cmd {
            self.file_action(op, window, cx);
            if !self.editing() && self.management.picker.is_none() {
                window.focus(&self.focus, cx);
            }
            cx.notify();
            return;
        }
        if self.management.picker.is_some() {
            match *cmd {
                Escape => {
                    self.management.picker = None;
                    cx.notify();
                    return;
                }
                Edit(op) if !self.operations.busy && !self.picking => {
                    self.manage(op, window, cx);
                    cx.notify();
                    return;
                }
                Close | Quit => {}
                _ => return,
            }
        }
        if self.management.draft.is_some()
            && !matches!(
                *cmd,
                Escape | Edit(Manage::Cancel | Manage::Save) | Quit | Close
            )
        {
            return;
        }
        match *cmd {
            OpenVideo => self.choose_video(cx),
            ToggleVideo | MuteVideo => {}
            RetryImports => self.retry_imports(cx),
            DismissImports => self.imports.dismiss(),
            ImportDetails => self.imports.expanded = !self.imports.expanded,
            Folder(op) => {
                self.finding = false;
                self.input = None;
                self.folder_command(op, window, cx);
                if self.folder_search.input.is_some() {
                    cx.notify();
                    return;
                }
            }
            Escape if self.folder_search.input.is_some() => self.folder_search.close(),
            Guide(step) => self.layout.guide = step,
            Escape if self.management.draft.is_some() => self.management.draft = None,
            Edit(op) if !self.operations.busy && !self.picking => self.manage(op, window, cx),
            Catalog(op) => {
                self.folder_search.close();
                self.catalog_action(op, cx);
            }
            RepeatTag if !self.operations.busy => {
                if let Some(id) = self.management.last_tag {
                    let on = !self.grid.summary(&self.session).assigned(id);
                    self.manage(Manage::Tag(id, on), window, cx);
                }
            }
            File(op) => self.file_action(op, window, cx),
            Settings(op) => self.setting(op, window, cx),
            Close | Quit => {
                self.close_window(window, cx);
                return;
            }
            FullScreen => window.toggle_fullscreen(),
            Open if self.can_load() => self.open(false, cx),
            AddFolder if self.can_load() && !self.library.busy => self.open(true, cx),
            Parked(i, node, expand) if self.can_load() => self.parked_folder(i, node, expand, cx),
            RetryRoot(i) if self.can_load() => self.retry_root(i, cx),
            RelinkRoot(i) if self.can_load() => {
                self.settings.page = crate::settings::Section::Library;
                self.setting(crate::settings::Setting::Toggle, window, cx);
                self.setting(crate::settings::Setting::Relink(i), window, cx);
            }
            OpenRoot(index) if self.can_load() => {
                if let Some(root) = self.library.roots.get(index) {
                    self.browse(crate::browsing::library::Operation::Open(root.clone()), cx);
                }
            }
            More if self.can_load() && !self.library.busy => {
                if let Some(cursor) = self
                    .library
                    .failed
                    .take()
                    .or_else(|| self.library.next.take())
                {
                    self.library.notice = None;
                    self.browse(crate::browsing::library::Operation::More(cursor), cx);
                }
            }
            Tree(i, expand) if self.can_load() => {
                if let Some((_, path, expanded, _)) = self.library.nodes.get(i)
                    && let Some(id) = self.library.session.clone()
                {
                    if expand {
                        self.tree(Some((path.clone(), !*expanded)), cx);
                    } else {
                        self.browse(
                            crate::browsing::library::Operation::Directory(id, path.clone()),
                            cx,
                        );
                    }
                }
            }
            Filters => self.show_filters = !self.show_filters,
            Grid => {
                self.grid.shown = true;
                if let Some(pos) = self.grid_position() {
                    self.grid.reveal(pos);
                }
            }
            OpenGridItem
                if self.grid.shown
                    && self.catalog.active
                    && (self.grid.focused_folder.is_some()
                        || self.session.selected.is_none() && !self.grid.folders.is_empty()) =>
            {
                self.catalog_action(
                    crate::browsing::catalog::Browse::Folder(self.grid.focused_folder.unwrap_or(0)),
                    cx,
                );
            }
            Loupe | Zoom | OpenGridItem if self.grid.shown => self.open_loupe(cx),
            GroupBursts if !self.catalog.active => {
                self.session.bursts.enabled = !self.session.bursts.enabled;
                self.session.bursts.invalidate();
            }
            Burst(first) if self.grid.shown && self.session.bursts.group(first).is_some() => {
                if self.session.bursts.toggle(first, &self.session.visible) {
                    self.grid.select(self.session.tiles(), first, false, false);
                    self.load(first, cx);
                    if let Some(pos) = self.grid_position() {
                        self.grid.reveal(pos);
                    }
                }
            }
            Portrait(value) => {
                self.layout.portrait = value;
                if let Some(root) = &self.library.root
                    && self.library.roots.contains(root)
                {
                    self.history.portrait.insert(root.clone(), value);
                }
            }
            Size(delta) => {
                self.grid.size = self.grid.size.saturating_add_signed(delta).min(3);
                self.layout.thumb_size = self.grid.size;
            }
            All if self.grid.shown => {
                self.grid.summary.take();
                self.grid.migrated = Default::default();
                self.grid.order = self.session.tiles().to_vec();
                self.grid.selected = self.grid.order.iter().copied().collect();
                if self.grid_position().is_none()
                    && let Some(&i) = self.grid.order.first()
                {
                    self.load(i, cx);
                }
                self.grid.anchor = self.session.selected;
            }
            Move(step, vertical, extend) if self.can_load() => {
                let delta = if vertical && self.grid.shown {
                    step * self.grid.columns.max(1) as isize
                } else {
                    step
                };
                if self.step_snapshot(delta, extend, cx) {
                    window.focus(&self.focus, cx);
                    return;
                }
                let folders = self.grid.folders.len();
                let current = self
                    .grid
                    .focused_folder
                    .or_else(|| self.grid_position().map(|pos| folders + pos));
                let Some(slot) = current.map_or(Some(0), |pos| pos.checked_add_signed(delta))
                else {
                    return;
                };
                let tiles = self.session.tiles();
                if slot < folders {
                    self.catalog_action(crate::browsing::catalog::Browse::FocusFolder(slot), cx);
                    self.grid.reveal_slot(slot);
                } else if let Some(index) = self.grid_photo(slot - folders) {
                    self.grid.select(tiles, index, extend, false);
                    self.load(index, cx);
                    if let Some(pos) = self.grid_position() {
                        self.grid.reveal(pos);
                    }
                }
            }
            Previous | Next if self.can_load() => {
                let delta = if *cmd == Previous { -1 } else { 1 };
                if !self.step_snapshot(delta, false, cx)
                    && let Some(index) = self.session.neighbor(delta)
                {
                    self.grid.select(&self.session.visible, index, false, false);
                    self.load(index, cx);
                }
            }
            Select(index) if self.can_load() => {
                self.grid.select(&self.session.visible, index, false, false);
                // Repeating a filmstrip selection can collapse a multi-selection
                // without discarding the active preview, zoom or Full receiver.
                if self.session.selected != Some(index)
                    || self.grid.shown
                    || self.grid.deferred_preview.is_some()
                    || self.library.restore.is_some()
                    || self.error.is_some()
                    || self.loupe.error.is_some()
                    || self.loupe.base_error.is_some()
                    || matches!(self.details, Some(Err(_)))
                {
                    self.load(index, cx);
                } else if let Some(row) = self.session.position() {
                    self.scroll.scroll_to_item(row, ScrollStrategy::Center);
                }
                if let Some(pos) = self.grid_position() {
                    self.grid.reveal(pos);
                }
            }
            Step(step) if !self.grid.shown => self.zoom_by(1.25_f32.powi(step)),
            CycleZoom if self.can_zoom() => self.loupe.pending_cycles += 1,
            Zoom | Fit | Actual if self.can_zoom() => {
                let actual = *cmd == Actual || (*cmd == Zoom && !self.zoom);
                if actual {
                    self.loupe.set_actual(self.zoom);
                } else {
                    self.loupe.reset();
                }
                self.zoom = actual;
            }
            Toggle(Panel::Sidebar) => self.layout.sidebar = !self.layout.sidebar,
            Toggle(Panel::Inspector) => self.layout.inspector = !self.layout.inspector,
            Find => {
                self.folder_search.close();
                self.finding = true;
                self.focus_editor(window, cx);
                cx.notify();
                return;
            }
            RetrySearchTags if self.finding => {
                self.management.retry_tags();
                self.focus_editor(window, cx);
                cx.notify();
                return;
            }
            SearchTag(id) if !self.finding && self.session.filters.tags.contains(&id) => {
                self.search_tag(id);
                self.finding = true;
                self.focus_editor(window, cx);
                cx.notify();
                return;
            }
            SearchTag(_) | TagMode(_) if self.finding => {
                if let SearchTag(id) = *cmd {
                    self.search_tag(id);
                }
                if let TagMode(any) = *cmd {
                    self.session.filters.any = any;
                    self.filter(self.session.query.clone());
                }
                self.focus_editor(window, cx);
                cx.notify();
                return;
            }
            ClearFind => {
                self.session.filters.tags.clear();
                self.session.filters.any = false;
                self.filter(String::new());
                self.finding = true;
                self.focus_editor(window, cx);
                cx.notify();
                return;
            }
            Escape if self.finding => {
                self.filter(
                    crate::browsing::search::split(&self.session.query)
                        .0
                        .to_owned(),
                );
            }
            Escape if !self.session.query.is_empty() => self.filter(String::new()),
            Escape if self.shortcuts => self.shortcuts = false,
            Escape if !self.zoom && self.loupe.pending_cycles == 0 && self.session.len() > 0 => {
                self.grid.shown = true;
            }
            Escape => {
                self.loupe.reset();
                self.zoom = false;
            }
            Shortcuts => {
                self.shortcuts = !self.layout.sidebar || !self.shortcuts;
                self.layout.sidebar = true;
            }
            _ => return,
        }
        self.finding = false;
        if self.editing() {
            if matches!(
                cmd,
                Edit(Manage::Edit(_))
                    | File(crate::operations::Action::Rename | crate::operations::Action::EditZoom)
            ) || self.input.is_none()
            {
                self.focus_editor(window, cx);
            } else if let Some(input) = &self.input {
                input.update(cx, |s, cx| s.focus(window, cx));
            }
        } else {
            self.input = None;
            if self.operations.open || self.settings.open {
                if !self.modal_focus.contains_focused(window, cx) {
                    window.focus(&self.modal_focus, cx);
                }
            } else if !matches!(
                cmd,
                Tree(_, true)
                    | Parked(_, _, true)
                    | Catalog(crate::browsing::catalog::Browse::Expand(_))
                    | Settings(
                        crate::settings::Setting::AutoHide
                            | crate::settings::Setting::Navigator
                            | crate::settings::Setting::Corner(_)
                    )
            ) {
                // Keep focus in Kit trees and the loupe popover for the next key.
                window.focus(&self.focus, cx);
            }
        }
        cx.notify();
    }

    pub fn filter(&mut self, text: String) {
        self.grid.pending_step = None;
        self.management.search.cursor = None;
        self.management.search.pending_token = None;
        self.session.filter(text);
        self.catalog.dirty = self.catalog.active;
        self.grid.reveal(0);
        if self.session.query.is_empty()
            && let Some(row) = self.session.position()
        {
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        } else if !self.session.visible.is_empty() {
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{inspector::management::Filter, operations::Action as FileAction};

    #[test]
    fn gallery_video_keeps_panel_controls_but_isolates_photo_commands() {
        use Command::*;
        for command in [Toggle(Panel::Inspector), Toggle(Panel::Sidebar), Filters] {
            assert_eq!(video_route(command, true), VideoRoute::Workspace);
            assert_eq!(video_route(command, false), VideoRoute::Player);
        }
        for command in [Find, Tree(0, false), Edit(Manage::Filter(Filter::Videos))] {
            assert_eq!(video_route(command, true), VideoRoute::Leave);
        }
        for command in [
            ToggleVideo,
            Next,
            Grid,
            Edit(Manage::Rating(4)),
            File(FileAction::Delete),
        ] {
            assert_eq!(video_route(command, true), VideoRoute::Player);
        }
    }
}
