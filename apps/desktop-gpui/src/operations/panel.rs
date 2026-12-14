use super::{Action, percent};
use crate::{
    Viewer,
    shell::actions::Command,
    ui::components::{button, heading, icon, row},
    ui::theme::*,
};
use gpui::{Div, div, prelude::*, px};
use gpui_kit::{
    assets::IconName,
    component::{Sizable, clipboard::Clipboard},
};
impl Viewer {
    pub fn file_panel(&self, theme: &gpui_kit::component::Theme) -> Div {
        use Action::*;
        let count = self.grid.target_count(&self.session);
        let item = |id: usize, label: &str, cmd: Command, enabled: bool| {
            let glyph = match cmd {
                Command::File(Reveal) => IconName::FolderSearch,
                Command::File(Rename) => IconName::Pencil,
                Command::File(Copy) => IconName::Files,
                Command::File(Move) => IconName::FolderInput,
                Command::File(Sync | WriteFolder) => IconName::Save,
                Command::File(ScanFolder) => IconName::FolderSync,
                Command::File(Delete) => IconName::Trash,
                Command::File(Close) => IconName::X,
                Command::File(SetZoom | SaveName) => IconName::Check,
                _ => IconName::ExternalLink,
            };
            let danger = enabled && cmd == Command::File(Delete);
            button(("file-item", id), label.to_owned(), cmd, enabled)
                .px_2()
                .w_full()
                .h(px(FIELD))
                .when(danger, |b| b.text_color(theme.danger))
                .child(icon(glyph, 14.).text_color(if danger {
                    theme.danger
                } else {
                    theme.muted_foreground
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .ml_1()
                        .child(label.to_owned()),
                )
        };
        let mut body = div().child(
            row()
                .justify_between()
                .child(heading(self.layout.text("Photo actions")))
                .child(
                    button(
                        "dismiss-files",
                        self.layout.text("Close"),
                        Command::File(Close),
                        true,
                    )
                    .child(icon(IconName::X, 15.)),
                ),
        );
        if let Some(value) = &self.operations.zoom {
            return body
                .child(
                    div()
                        .py_2()
                        .child(format!("{} · ≤ 400%", self.layout.text("Zoom percentage"))),
                )
                .child(div().py_2().child(self.field()))
                .child(item(
                    0,
                    self.layout.text("Apply"),
                    Command::File(SetZoom),
                    percent(value).is_some(),
                ));
        }
        if let Some((dir, paths, skipped)) = &self.operations.folder {
            return body.child(div().py_2().child(format!("Write XMP into {} original JPEG/HEIF files in {}? Subfolders are excluded. {} files skipped. Check your backups before continuing.",paths.len(),dir.display(),skipped)))
            .child(item(0,self.layout.text("Cancel"),Command::File(Close),true))
            .child(item(1,self.layout.text("Write originals"),Command::File(WriteFolder),true));
        }
        if let Some((_, value)) = &self.operations.rename {
            return body
                .child(
                    div()
                        .py_2()
                        .child(self.layout.text("File name including extension")),
                )
                .child(div().py_2().child(self.field()))
                .child(item(
                    0,
                    self.layout.text("Rename"),
                    Command::File(SaveName),
                    !value.trim().is_empty(),
                ));
        }
        body = body.child(
            div()
                .text_color(theme.muted_foreground)
                .py_1()
                .child(self.layout.selected(count)),
        );
        if let Ok(settings) = self.services.core.external_apps.get() {
            let mut apps: Vec<_> = settings.apps.iter().enumerate().collect();
            apps.sort_by_key(|(_, a)| settings.default_app_id.as_ref() != Some(&a.id));
            for (i, app) in apps {
                body = body.child(item(
                    20 + i,
                    &format!("Open with {}", app.name),
                    Command::File(OpenWith(i)),
                    true,
                ));
            }
        }
        if self.library.directory.is_some() {
            body = body.child(item(
                17,
                self.layout.text("Review folder XMP sync…"),
                Command::File(ScanFolder),
                !self.library.busy,
            ));
        }
        if cfg!(windows) {
            body = body.child(item(
                15,
                self.layout.text("Open with…"),
                Command::File(System),
                true,
            ));
        }
        body = body.child(item(
            16,
            self.layout.text("Reveal in file manager"),
            Command::File(Reveal),
            count > 0,
        ));
        if count > 0
            && let Some(path) = self.session.current()
        {
            let root = self
                .library
                .nodes
                .first()
                .map(|n| n.1.as_path())
                .or_else(|| path.parent());
            let relative = root.and_then(|r| path.strip_prefix(r).ok()).unwrap_or(path);
            for (id, label, value) in [
                ("absolute-path", "Copy absolute path", path),
                ("relative-path", "Copy relative path", relative),
            ] {
                body = body.child(
                    row().h(px(FIELD)).child(
                        Clipboard::new(id)
                            .small()
                            .label(self.layout.text(label))
                            .value(value.to_string_lossy().into_owned())
                            .on_copied(|_, window, cx| {
                                window.dispatch_action(Box::new(Command::File(Close)), cx);
                            }),
                    ),
                );
            }
        }
        body.children(
            [
                (self.layout.text("Rename…"), Command::File(Rename)),
                (self.layout.text("Copy to folder…"), Command::File(Copy)),
                (self.layout.text("Move to folder…"), Command::File(Move)),
                (
                    self.layout.text("Write metadata into originals…"),
                    Command::File(Sync),
                ),
                (
                    if self.library.permanent {
                        self.layout.text("Delete permanently…")
                    } else {
                        self.layout.text("Move to Trash…")
                    },
                    Command::File(Delete),
                ),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (label, cmd))| {
                item(
                    i,
                    label,
                    cmd,
                    count > 0 && (cmd != Command::File(Rename) || count == 1),
                )
            }),
        )
    }
}
