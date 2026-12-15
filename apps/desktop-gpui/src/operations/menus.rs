//! Menu callbacks keep the clicked path, even if a page or directory tree changes.
use super::{Action, Task};
use crate::{
    Viewer,
    browsing::library::Operation,
    settings::{Section, Setting},
    shell::actions::Command,
    ui::components::{delete_menu_item, file_menu, file_menu_item, file_submenu_icon},
};
use gpui::{ClipboardItem, Context, PromptLevel, Window};
use gpui_kit::{
    assets::IconName,
    component::menu::{PopupMenu, PopupMenuItem},
};
use oxy_core::contracts::FileOperation;
use std::path::{Path, PathBuf};

fn relative(root: &Path, path: &Path) -> String {
    let value = path.strip_prefix(root).unwrap_or(path);
    if value.as_os_str().is_empty() {
        ".".into()
    } else {
        value.to_string_lossy().into_owned()
    }
}
fn path_items(
    menu: PopupMenu,
    layout: crate::workspace::Layout,
    root: &Path,
    path: &Path,
) -> PopupMenu {
    let mut menu = menu;
    for (key, value) in [
        ("Copy relative path", relative(root, path)),
        ("Copy absolute path", path.to_string_lossy().into_owned()),
    ] {
        menu = menu.item(file_menu_item(IconName::Copy, layout.text(key)).on_click(
            move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
            },
        ));
    }
    let path = path.to_owned();
    menu.item(
        file_menu_item(IconName::FolderOpen, layout.text("Reveal in file manager"))
            .on_click(move |_, _, cx| cx.reveal_path(&path)),
    )
}

impl Viewer {
    pub(crate) fn photo_menu(
        &self,
        index: usize,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        let entity = cx.entity().downgrade();
        let epoch = self.grid.epoch;
        move |menu, window, cx| {
            let Some(view) = entity.upgrade() else {
                return menu;
            };
            let state = view.read(cx);
            if state.grid.epoch != epoch || !state.can_load() || state.operations.busy {
                return menu;
            }
            let l = state.layout;
            let path = state.session.path(index).to_owned();
            let root = state
                .library
                .roots
                .iter()
                .filter(|r| path.starts_with(r))
                .max_by_key(|r| r.components().count())
                .or(state.library.root.as_ref())
                .map_or_else(|| path.parent().unwrap_or(&path), PathBuf::as_path)
                .to_owned();
            let mut menu = file_menu(menu, window).action_context(state.focus.clone());
            let settings = state.services.core.external_apps.get().unwrap_or_default();
            let permanent = state.library.permanent;
            let catalog = state.catalog.active;
            let external = {
                let path = path.clone();
                let entity = entity.clone();
                move |label: String, id: Option<String>| {
                    let path = path.clone();
                    let entity = entity.clone();
                    file_menu_item(IconName::ExternalLink, label).on_click(move |_, _, cx| {
                        let _ = entity.update(cx, |v, cx| {
                            v.submit_operation(Task::External(path.clone(), id.clone()), cx);
                        });
                    })
                }
            };
            if let Some(app) = settings
                .apps
                .iter()
                .find(|a| Some(&a.id) == settings.default_app_id.as_ref())
            {
                menu = menu.item(external(app.name.clone(), Some(app.id.clone())));
            }
            let editor = entity.clone();
            menu = menu.submenu_with_icon(
                Some(file_submenu_icon(IconName::ExternalLink)),
                l.text("Open with…"),
                window,
                cx,
                move |menu, window, _| {
                    let mut menu = file_menu(menu, window);
                    for app in &settings.apps {
                        menu = menu.item(external(app.name.clone(), Some(app.id.clone())));
                    }
                    if cfg!(windows) {
                        menu = menu.item(external(l.text("More…").into(), None));
                    }
                    let editor = editor.clone();
                    menu.separator().item(
                        file_menu_item(IconName::Settings, l.text("External applications"))
                            .on_click(move |_, w, cx| {
                                let _ = editor.update(cx, |v, cx| {
                                    v.settings.page = Section::Apps;
                                    v.run(&Command::Settings(Setting::Toggle), w, cx);
                                });
                            }),
                    )
                },
            );
            menu = path_items(menu.separator(), l, &root, &path);
            let photo_action = |item: PopupMenuItem, command: Command| {
                let entity = entity.clone();
                item.on_click(move |_, window, cx| {
                    let _ = entity.update(cx, |v, cx| {
                        if v.grid.epoch != epoch
                            || !v.can_load()
                            || v.session.visible.binary_search(&index).is_err()
                        {
                            return;
                        }
                        if !v.grid.selected.contains(&index) {
                            v.grid.select(&v.session.visible, index, false, false);
                        }
                        if v.session.selected != Some(index) {
                            v.load(index, cx);
                        }
                        v.run(&command, window, cx);
                    });
                })
            };
            if catalog {
                menu = menu.item(photo_action(
                    file_menu_item(IconName::LocateFixed, l.text("Locate in folder")),
                    Command::Catalog(crate::browsing::catalog::Browse::Locate),
                ));
            }
            menu.item(photo_action(
                file_menu_item(IconName::Ellipsis, l.text("Photo actions")),
                Command::File(Action::Menu),
            ))
            .separator()
            .item(photo_action(
                delete_menu_item(l.text(if permanent {
                    "Delete permanently…"
                } else {
                    "Move to Trash…"
                })),
                Command::File(Action::Delete),
            ))
        }
    }

    pub(crate) fn directory_menu(
        &self,
        root: PathBuf,
        path: PathBuf,
        cx: &Context<Self>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + use<> {
        let entity = cx.entity().downgrade();
        let l = self.layout;
        move |menu, window, cx| {
            let mut menu = path_items(file_menu(menu, window), l, &root, &path).separator();
            let Some(view) = entity.upgrade() else {
                return menu;
            };
            let state = view.read(cx);
            if !state.can_load() || state.operations.busy || state.management.saving {
                return menu;
            }
            if root == path && state.library.roots.contains(&path) {
                let target = path.clone();
                let entity = entity.clone();
                menu = menu.item(
                    file_menu_item(IconName::FolderMinus, l.text("Remove folder from library"))
                        .on_click(move |_, w, cx| {
                            let _ = entity.update(cx, |v, cx| {
                                if let Some(i) = v.library.roots.iter().position(|p| p == &target) {
                                    v.run(
                                        &Command::Edit(
                                            crate::inspector::management::Manage::Remove(i),
                                        ),
                                        w,
                                        cx,
                                    );
                                }
                            });
                        }),
                );
            }
            for (item, action) in [
                (
                    file_menu_item(IconName::FileInput, l.text("Review folder XMP sync…")),
                    Action::ScanFolder,
                ),
                (
                    file_menu_item(IconName::FolderInput, l.text("Migrate current folder…")),
                    Action::Move,
                ),
                (delete_menu_item(l.text("Delete folder…")), Action::Delete),
            ] {
                if action == Action::Delete {
                    menu = menu.separator();
                }
                let (root, path, entity) = (root.clone(), path.clone(), entity.clone());
                menu = menu.item(item.on_click(move |_, window, cx| {
                    let _ = entity.update(cx, |v, cx| {
                        if !v.can_load() || v.operations.busy || v.management.saving {
                            return;
                        }
                        if action == Action::Delete {
                            v.confirm_directory_delete(root.clone(), path.clone(), window, cx);
                        } else if action == Action::Move {
                            v.settings.page = Section::Library;
                            v.run(&Command::Settings(Setting::Toggle), window, cx);
                            v.migration_picker(root.clone(), path.clone(), cx);
                        } else {
                            v.scan_directory(root.clone(), path.clone(), cx);
                        }
                    });
                }));
            }
            menu
        }
    }

    fn confirm_directory_delete(
        &mut self,
        root: PathBuf,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.picking = true;
        let verify = root.clone();
        let target = path.clone();
        let handle = window.window_handle();
        self.run_worker(
            "gpui-folder-mode",
            move |app| {
                let folder = app.browse.open_folder(verify)?;
                let dir =
                    oxy_core::files::relocation_directory(&target).map_err(|e| e.to_string())?;
                if !dir.starts_with(&folder.root_path) || dir != target {
                    return Err("Folder changed".into());
                }
                Ok(folder.deletion_mode == oxy_core::contracts::FileDeletionMode::Permanent)
            },
            move |v, result, cx| {
                v.picking = false;
                let permanent = match result {
                    Ok(value) => value,
                    Err(e) => {
                        v.operations.notice = Some(e);
                        return;
                    }
                };
                let l = v.layout;
                let title = l.text(if permanent {
                    "Permanently delete this folder and all its contents?"
                } else {
                    "Move this folder and all its contents to Trash?"
                });
                let Ok(prompt) = handle.update(cx, |_, w, cx| {
                    w.prompt(
                        PromptLevel::Warning,
                        title,
                        Some(&path.to_string_lossy()),
                        &[
                            l.text("Cancel"),
                            l.text(if permanent {
                                "Delete permanently"
                            } else {
                                "Move to Trash"
                            }),
                        ],
                        cx,
                    )
                }) else {
                    return;
                };
                v.picking = true;
                cx.spawn(async move |this, cx| {
                    let yes = matches!(prompt.await, Ok(1));
                    let _ = this.update(cx, |v, cx| {
                        v.picking = false;
                        if yes && v.closing.is_none() && !v.operations.busy && !v.management.saving
                        {
                            v.delete_directory(root, path, permanent, cx);
                        }
                        cx.notify();
                    });
                })
                .detach();
            },
            cx,
        );
    }

    fn delete_directory(
        &mut self,
        root: PathBuf,
        path: PathBuf,
        permanent: bool,
        cx: &mut Context<Self>,
    ) {
        self.operations.busy = true;
        let target = path.clone();
        let remove = path == root && self.library.roots.contains(&root);
        self.run_worker(
            "gpui-delete-folder",
            move |app| {
                let paths = vec![target.clone()];
                Task::Files(if permanent {
                    FileOperation::DeletePermanently { paths }
                } else {
                    FileOperation::Trash { paths }
                })
                .run(app)?;
                if remove {
                    app.library_service.remove_root(&target)
                } else {
                    app.library_service.roots()
                }
            },
            move |v, result, cx| {
                v.operations.busy = false;
                match result {
                    Err(e) => {
                        v.operations.notice = Some(format!("Check files before retrying · {e}"));
                    }
                    Ok(roots) => {
                        v.library.roots = roots;
                        if remove {
                            v.history.forget(&root);
                        }
                        if v.library
                            .directory
                            .as_ref()
                            .is_some_and(|d| d.starts_with(&path))
                        {
                            if root == path {
                                v.clear_folder(cx);
                                v.library.session = None;
                                v.library.directory = None;
                                v.library.root = None;
                                v.library.nodes.clear();
                                v.resume_library(cx);
                            } else if let Some(parent) = path.parent() {
                                v.browse(Operation::Resume(root, parent.to_owned()), cx);
                            }
                        } else if v.library.root.as_ref() == Some(&root) {
                            v.refresh(cx);
                        }
                    }
                }
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relative_root_is_dot_and_children_strip_only_the_root() {
        let root = Path::new("A");
        assert_eq!(relative(root, root), ".");
        assert_eq!(
            relative(root, Path::new("A/B/C")),
            Path::new("B/C").to_string_lossy()
        );
        assert_eq!(relative(root, Path::new("AB/C")), "AB/C");
    }
}
