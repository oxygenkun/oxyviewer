//! Compose the workspace and route input to the active view.
pub(crate) mod actions;
pub(crate) mod bindings;
mod dialog;
pub(crate) mod drag;
pub(crate) mod guidance;
pub(crate) mod input;
mod sidebar;
mod status;
mod toolbar;

use crate::{Viewer, ui::components::*, ui::theme::*, workspace::Panel};
use gpui::Focusable;
use gpui::{Axis, Context, Div, DragMoveEvent, Empty, Window, div, prelude::*, px};

use gpui_kit::base::{InteractiveElementExt as _, resize_handle};
use gpui_kit::component::{ActiveTheme, Theme, button::ButtonVariants};

impl Viewer {
    pub fn empty_canvas(&self, theme: &Theme) -> Div {
        let canvas = row()
            .flex_1()
            .min_h_0()
            .w_full()
            .justify_center()
            .overflow_hidden();
        if self.session.len() == 0
            && self.error.is_none()
            && !self.catalog.active
            && self.library.directory.is_none()
        {
            let l = &self.layout;
            return canvas.bg(theme.background).child(
                empty_state(self.library.busy)
                    .gap_2()
                    .child(heading(l.text(if self.library.busy {
                        "Reading folder…"
                    } else {
                        "No folder open"
                    })))
                    .when(!self.library.busy, |d| {
                        d.child(
                            button(
                                "choose-folder",
                                l.text("Choose folder"),
                                crate::shell::actions::Command::AddFolder,
                                self.can_load(),
                            )
                            .px_2()
                            .h(px(FIELD))
                            .primary()
                            .child(l.text("Choose folder")),
                        )
                    }),
            );
        }
        let busy = self.session.selected.is_some() && self.error.is_none();
        let title = if busy {
            self.layout.text("Loading preview…")
        } else if self.error.is_some() {
            self.layout.text("Preview unavailable")
        } else {
            self.layout.text("Open a photo")
        };
        let description = self.error.clone().unwrap_or_else(|| {
            self.layout
                .text("JPEG, RAW, HEIF, PNG, WebP and TIFF")
                .into()
        });
        canvas.child(
            empty_state(busy)
                .gap_3()
                .px_5()
                .when(!busy, |d| {
                    d.child(icon(PHOTO, 46.).text_color(theme.muted_foreground))
                })
                .child(div().text_size(PAGE_TITLE).child(title))
                .when(!busy, |d| {
                    d.child(
                        div()
                            .max_w_full()
                            .text_color(theme.muted_foreground)
                            .child(description),
                    )
                    .child(choose_photos_button(self.can_load(), self.layout))
                }),
        )
    }

    fn splitter(&self, panel: Panel, x: f32, cx: &Context<Self>) -> Div {
        let id = match panel {
            Panel::Sidebar => "resize-sidebar",
            Panel::Inspector => "resize-inspector",
        };
        div().absolute().top_0().left(px(x)).w_0().h_full().child(
            resize_handle(id, Axis::Horizontal)
                .on_drag(panel, |_, _, _, cx| cx.new(|_| Empty))
                .tab_stop(true)
                .tab_index(0)
                .aria_label(self.layout.text(if panel == Panel::Sidebar {
                    "Resize sidebar"
                } else {
                    "Resize inspector"
                }))
                .on_double_click(cx.listener(move |v, _, _, cx| {
                    v.layout.adjust_size(Some(panel), "reset");
                    cx.notify();
                }))
                .on_key_down(cx.listener(move |v, e: &gpui::KeyDownEvent, _, cx| {
                    if v.layout.adjust_size(Some(panel), &e.keystroke.key) {
                        cx.stop_propagation();
                        cx.notify();
                    }
                })),
        )
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.delivery_refresh.begin_frame();
        self.begin_mark_frame(window.refresh_interval(cx));
        if self.closing.is_some() {
            return div()
                .size_full()
                .bg(cx.theme().background)
                .into_any_element();
        }
        // The grid and standalone player keep the photo but skip photo_stage.
        #[cfg(target_os = "macos")]
        if let Some(photo) = &self.photo
            && let Some(image) =
                self.loupe
                    .hidden_fit_for_release(&photo.image, self.zoom, &self.services.warm)
        {
            // GPUI defers removal while either painted frame uses it.
            let _ = window.drop_image(image);
        }
        if let Some(player) = &self.video
            && !self.gallery_video
        {
            return div()
                .size_full()
                .track_focus(&self.focus)
                .key_context("VideoLoupe")
                .on_action(cx.listener(Self::run))
                .child(player.clone())
                .into_any_element();
        }
        if !cx.has_active_drag() {
            self.imports.preview = None;
        }
        self.show_file_result(window, cx);
        self.apply_directory_update(cx);
        self.take_loupe_thumbnail(cx);
        self.prepare_catalog(window, cx);
        self.prepare_folders(window, cx);
        self.prepare_suggestions(window, cx);
        self.prepare_settings_inputs(window, cx);
        // Loupe measures the filmstrip after building the photo stage. A
        // batch for the previous viewport would block the new visible rows.
        if self.grid.shown {
            self.summaries(cx);
        }
        self.schedule_bursts(window, cx);
        if let Some(started) = self.measure.take() {
            self.after_preview_frames(window, cx, move |view, window, cx| {
                view.frame(started, window, cx);
            });
        }
        if self.probe.is_some() {
            self.probe_grid(window, cx);
        }
        if !self.library.busy
            && self.library.next.is_some()
            && self.probe.as_ref().is_none_or(|p| p.scroll)
        {
            let generation = self.library.generation;
            cx.on_next_frame(window, move |view, _, cx| {
                if view.library.generation == generation
                    && let Some(next) = view.next_folder_page()
                {
                    view.browse(crate::browsing::library::Operation::More(next), cx);
                }
            });
        }
        let size = window.viewport_size();
        let width = f32::from(size.width);
        let cols = self.layout.columns(width);
        if cols.right <= 0. && self.management.picker.take().is_some() {
            window.focus(&self.focus, cx);
        }
        let scale = window.scale_factor();
        div()
            .id("workspace")
            .key_context(
                if self.operations.open
                    || self.settings.open
                    || self
                        .catalog
                        .input
                        .as_ref()
                        .is_some_and(|i| i.focus_handle(cx).is_focused(window))
                    || self.folder_input_focused(window, cx)
                    || self.finding
                    || self.management.picker.is_some()
                    || self.management.draft.is_some()
                {
                    "Find"
                } else if self.gallery_video {
                    "VideoLoupe"
                } else if self.grid.shown {
                    "Viewer GridView"
                } else {
                    "Viewer PhotoLoupe"
                },
            )
            .track_focus(&self.focus)
            .tab_group()
            .tab_stop(false)
            .on_drop(cx.listener(Self::drop_files))
            .on_drag_move(
                cx.listener(|v, e: &DragMoveEvent<gpui::ExternalPaths>, _, cx| {
                    let label = drag::preview(e.drag(cx).paths());
                    if v.imports.preview.as_ref() != Some(&label) {
                        v.imports.preview = Some(label);
                        cx.notify();
                    }
                }),
            )
            .drag_over::<gpui::ExternalPaths>(|s, _, _, cx| {
                s.border_2().border_color(cx.theme().primary)
            })
            .on_modifiers_changed(
                cx.listener(|_, _: &gpui::ModifiersChangedEvent, _, cx| cx.notify()),
            )
            .on_action(cx.listener(Self::run))
            .capture_action(
                cx.listener(|view, _: &gpui_kit::component::input::MoveUp, w, cx| {
                    view.search_key(-1, w, cx);
                }),
            )
            .capture_action(
                cx.listener(|view, _: &gpui_kit::component::input::MoveDown, w, cx| {
                    view.search_key(1, w, cx);
                }),
            )
            .capture_action(cx.listener(
                |view, _: &gpui_kit::component::input::Backspace, w, cx| view.search_key(0, w, cx),
            ))
            .on_key_down(cx.listener(Self::shortcut_key))
            .on_drag_move(cx.listener(|view, event: &DragMoveEvent<Panel>, _, cx| {
                view.layout.resize(
                    *event.drag(cx),
                    event.bounds.size.width.into(),
                    event.event.position.x.into(),
                );
                cx.notify();
            }))
            .flex()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(cx.theme().background)
            .text_size(BODY)
            .text_color(cx.theme().foreground)
            .when(cols.left > 0., |d| {
                d.child(self.sidebar(cols.left, window, cx))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .h_full()
                    .min_w_0()
                    .flex_1()
                    .child(self.toolbar(cols, cx))
                    .child(self.filterbar(cols, cx.theme()))
                    .when(self.catalog.active && self.grid.shown, |d| {
                        d.child(self.tag_pathbar(cx))
                    })
                    .when(self.grid.shown, |d| {
                        d.child(self.grid_view(cols.center, cx))
                    })
                    .when(!self.grid.shown, |d| {
                        d.child(self.loupe_view(
                            cols,
                            f32::from(size.height) - HEADER - STATUS,
                            window,
                            cx,
                        ))
                    })
                    .when_some(self.imports.preview.clone(), |d, label| {
                        d.child(
                            row()
                                .px_2()
                                .bg(cx.theme().popover)
                                .child(div().flex_1().truncate().child(label)),
                        )
                    })
                    .when(self.imports.visible && self.imports.expanded, |d| {
                        use gpui_kit::component::scroll::ScrollableElement;
                        d.child(
                            div()
                                .id("import-details")
                                .max_h(px(132.))
                                .px_2()
                                .overflow_y_scrollbar()
                                .children(
                                    self.imports
                                        .details(self.layout)
                                        .map(|line| div().child(line)),
                                ),
                        )
                    })
                    .when(!self.management.failed.is_empty() && !self.smoke, |d| {
                        let label = format!(
                            "{} · {}",
                            self.layout.text("Retry metadata"),
                            self.management.failed.len()
                        );
                        d.child(
                            button(
                                "retry-metadata",
                                label.clone(),
                                actions::Command::Edit(
                                    crate::inspector::management::Manage::RetryMetadata,
                                ),
                                !self.management.reading,
                            )
                            .child(label),
                        )
                    })
                    .child(self.status(cols.center, cx.theme())),
            )
            .when(cols.right > 0., |d| {
                d.child(self.inspector(cols, scale, cx))
            })
            .when(cols.left > 0., |d| {
                d.child(self.splitter(Panel::Sidebar, cols.left, cx))
            })
            .when(cols.right > 0., |d| {
                d.child(self.splitter(Panel::Inspector, width - cols.right, cx))
            })
            .when_some(self.guidance(cols, cx.theme()), ParentElement::child)
            .children(self.removal_toasts(size, cx))
            .when(self.operations.open || self.settings.open, |d| {
                d.child(self.dialog(width, size.height.into(), cx))
            })
            .when(self.has_mouse_binding(), |d| {
                d.child(self.mouse_bindings(cx))
            })
            .into_any_element()
    }
}
