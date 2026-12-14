use crate::{
    Viewer,
    actions::{Command, MOD},
    components::*,
    theme::*,
    workspace::{Columns, Panel, name},
};
use gpui::{
    Context, CursorStyle, Div, MouseButton, Role, Window, div, img, prelude::*, px, rgb, rgba,
    uniform_list,
};
use std::sync::Arc;

impl Viewer {
    fn toolbar(&self, cols: Columns) -> impl IntoElement {
        let available = self.can_load();
        let loaded = self.photo.is_some();
        let query = &self.session.query;
        let search = button("find", "Find in session", Command::Find, true)
            .flex_1()
            .min_w_0()
            .max_w(px(330.))
            .justify_start()
            .px_2()
            .bg(rgb(CANVAS))
            .border_color(if self.finding {
                rgb(ACCENT)
            } else {
                rgba(LINE)
            })
            .text_color(rgb(if query.is_empty() { MUTED } else { TEXT }))
            .child(icon(FIND, 14.).text_color(rgb(MUTED)))
            .child(div().truncate().flex_1().child(if query.is_empty() {
                if self.finding {
                    "Type a filename".into()
                } else {
                    "Find in session".into()
                }
            } else {
                query.clone()
            }))
            .when(
                cols.center >= 600. && query.is_empty() && !self.finding,
                |d| d.child(keycap(format!("{MOD}F"))),
            );
        row()
            .id("toolbar")
            .role(Role::Toolbar)
            .flex_none()
            .h(px(TOOLBAR))
            .bg(rgb(RAISED))
            .border_b_1()
            .border_color(rgba(LINE))
            .px(px(10.))
            .justify_between()
            .child(
                row()
                    .child(
                        button(
                            "sidebar",
                            "Toggle sidebar",
                            Command::Toggle(Panel::Sidebar),
                            true,
                        )
                        .aria_expanded(cols.left > 0.)
                        .child(icon(SIDEBAR, 18.)),
                    )
                    .child(
                        button("open", "Open photos", Command::Open, available)
                            .child(icon(FOLDER, 18.)),
                    )
                    .when(cols.center >= 480., |d| {
                        d.child(
                            button(
                                "previous",
                                "Previous photo",
                                Command::Previous,
                                available && self.session.neighbor(-1).is_some(),
                            )
                            .child(icon(LEFT, 16.)),
                        )
                        .child(
                            button(
                                "next",
                                "Next photo",
                                Command::Next,
                                available && self.session.neighbor(1).is_some(),
                            )
                            .child(icon(RIGHT, 16.)),
                        )
                    }),
            )
            .child(
                button("grid", "Grid (G)", Command::Grid, true)
                    .when(self.grid.shown, |b| b.bg(rgb(SELECTED)))
                    .child(icon(
                        "M3 3h7v7H3ZM14 3h7v7h-7ZM3 14h7v7H3ZM14 14h7v7h-7Z",
                        16.,
                    )),
            )
            .child(
                button(
                    "loupe",
                    "Loupe (E)",
                    Command::Loupe,
                    self.session.selected.is_some(),
                )
                .when(!self.grid.shown, |b| b.bg(rgb(SELECTED)))
                .child(icon(PHOTO, 17.)),
            )
            .child(search)
            .when(!query.is_empty(), |d| {
                d.child(
                    button("clear", "Clear search", Command::ClearFind, true)
                        .child(icon(CLEAR, 14.)),
                )
            })
            .child(
                row()
                    .when(self.grid.shown, |r| r.child(self.grid_controls()))
                    .when(!self.grid.shown, |r| {
                        r.child(
                            row().gap_0().rounded(px(6.)).bg(rgb(CANVAS)).children(
                                [
                                    (false, "Fit", Command::Fit),
                                    (true, "100%", Command::Actual),
                                ]
                                .into_iter()
                                .map(|(zoom, label, cmd)| {
                                    button(label, label, cmd, loaded)
                                        .px(px(8.))
                                        .when(zoom == self.zoom && loaded, |b| b.bg(rgb(SELECTED)))
                                        .child(label)
                                }),
                            ),
                        )
                    })
                    .when(cols.center >= 550., |d| {
                        d.child(
                            button(
                                "fullscreen",
                                "Toggle full screen",
                                Command::FullScreen,
                                true,
                            )
                            .child(icon(EXPAND, 16.)),
                        )
                    })
                    .when(cols.right > 0. || cols.left + cols.center > 900., |d| {
                        d.child(
                            button(
                                "info",
                                "Toggle inspector",
                                Command::Toggle(Panel::Inspector),
                                true,
                            )
                            .aria_expanded(cols.right > 0.)
                            .child(icon(INSPECTOR, 18.)),
                        )
                    }),
            )
    }

    fn sidebar(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let count = self.session.visible.len();
        let mut panel = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .h_full()
            .bg(rgb(CANVAS))
            .border_r_1()
            .border_color(rgba(LINE))
            .pt_2()
            .px_2()
            .child(
                row()
                    .h(px(36.))
                    .px_2()
                    .child(icon(FOLDER, 17.))
                    .child(heading("Browse"))
                    .child(div().flex_1())
                    .child(
                        button("add", "Open photos", Command::Open, self.can_load())
                            .child(icon("M5 12h14M12 5v14", 16.)),
                    ),
            )
            .child(
                button(
                    "library-add",
                    "Add library folder",
                    Command::AddFolder,
                    self.can_load() && !self.library.busy,
                )
                .w_full()
                .justify_start()
                .px_2()
                .h(px(30.))
                .child(icon("M3 6h7l2 3h9v11H3ZM9 14h6M12 11v6", 16.))
                .child(div().flex_1().truncate().child("Add library folder…")),
            )
            .when(!self.library.roots.is_empty(), |d| {
                d.child(
                    div()
                        .id("roots")
                        .overflow_y_scroll()
                        .max_h(px(120.))
                        .children(self.library.roots.iter().enumerate().map(|(i, path)| {
                            row()
                                .gap_0()
                                .child(
                                    button(
                                        ("root", i),
                                        path.to_string_lossy().into_owned(),
                                        Command::OpenRoot(i),
                                        self.can_load() && !self.library.busy,
                                    )
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(30.))
                                    .px_2()
                                    .justify_start()
                                    .child(icon(FOLDER, 15.).text_color(rgb(MUTED)))
                                    .child(div().flex_1().truncate().child(name(path))),
                                )
                                .child(self.root_controls(i))
                        })),
                )
            })
            .when(!self.library.nodes.is_empty(), |panel| {
                panel.child(
                    uniform_list(
                        "folders",
                        self.library.nodes.len(),
                        cx.processor(|v, range: std::ops::Range<usize>, _, _| {
                            range
                                .map(|i| {
                                    let (depth, path, expanded, children) = &v.library.nodes[i];
                                    row()
                                        .h(px(30.))
                                        .gap_0()
                                        .pl(px((*depth as f32 * 12.).min(72.)))
                                        .child(
                                            button(
                                                ("expand", i),
                                                "Expand folder",
                                                Command::Tree(i, true),
                                                *children,
                                            )
                                            .child(
                                                if !children {
                                                    ""
                                                } else if *expanded {
                                                    "⌄"
                                                } else {
                                                    "›"
                                                },
                                            ),
                                        )
                                        .child(
                                            button(
                                                ("folder", i),
                                                path.to_string_lossy().into_owned(),
                                                Command::Tree(i, false),
                                                true,
                                            )
                                            .flex_1()
                                            .min_w_0()
                                            .justify_start()
                                            .when(v.library.directory.as_ref() == Some(path), |b| {
                                                b.bg(rgba(HOVER))
                                            })
                                            .child(icon(FOLDER, 14.))
                                            .child(div().flex_1().truncate().child(name(path))),
                                        )
                                })
                                .collect::<Vec<_>>()
                        }),
                    )
                    .w_full()
                    .h(px(self.library.nodes.len().min(6) as f32 * 30.)),
                )
            })
            .child(self.filter_controls())
            .when(self.library.busy && !self.library.paging, |d| {
                d.child(div().px_2().text_color(rgb(MUTED)).child("Reading folder…"))
            })
            .when_some(self.library.notice.as_ref(), |d, message| {
                d.child(
                    div()
                        .id("folder-notice")
                        .max_h(px(48.))
                        .overflow_y_scroll()
                        .px_2()
                        .text_color(rgb(MUTED))
                        .child(message.clone()),
                )
            })
            .child(
                row()
                    .px_2()
                    .h(px(30.))
                    .justify_between()
                    .text_color(rgb(MUTED))
                    .child(if !self.session.filtered() {
                        "This session"
                    } else {
                        "Matches"
                    })
                    .child(count.to_string()),
            );
        if count == 0 {
            panel = panel.child(div().px_2().pt_1().flex_1().text_color(rgb(MUTED)).child(
                if !self.session.filtered() {
                    "Photos you open appear here."
                } else {
                    "No matching photos."
                },
            ));
        } else {
            panel = panel.child(
                uniform_list(
                    "session",
                    count,
                    cx.processor(|view, range: std::ops::Range<usize>, _, _| {
                        range
                            .map(|row| {
                                let index = view.session.visible[row];
                                let path = view.session.path(index);
                                let selected = view.session.selected == Some(index);
                                button(
                                    ("file", index),
                                    path.to_string_lossy().into_owned(),
                                    Command::Select(index),
                                    view.can_load(),
                                )
                                .w_full()
                                .h(px(30.))
                                .px_2()
                                .justify_start()
                                .aria_selected(selected)
                                .when(selected, |b| b.bg(rgba(HOVER)))
                                .child(icon(PHOTO, 15.).text_color(rgb(MUTED)))
                                .child(div().flex_1().truncate().child(name(path)))
                                .when(selected, |b| {
                                    b.child(div().size(px(5.)).rounded_full().bg(rgb(ACCENT)))
                                })
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .flex_1()
                .min_h_0()
                .w_full(),
            );
        }
        panel
            .when(self.library.next.is_some(), |d| {
                d.child(
                    button(
                        "load-more",
                        "Load more photos",
                        Command::More,
                        self.can_load() && !self.library.busy,
                    )
                    .w_full()
                    .text_color(rgb(ACCENT))
                    .child("Load more photos"),
                )
            })
            .child(
                div()
                    .id("guide")
                    .overflow_y_scroll()
                    .max_h(px(230.))
                    .border_t_1()
                    .border_color(rgba(LINE))
                    .py_2()
                    .child(
                        button("keys", "Keyboard shortcuts", Command::Shortcuts, true)
                            .aria_expanded(self.shortcuts)
                            .justify_start()
                            .w_full()
                            .px_2()
                            .child(icon(KEYS, 16.))
                            .child(div().flex_1().truncate().child("Shortcuts"))
                            .child(keycap("F1")),
                    )
                    .when(self.shortcuts, |d| {
                        d.children(
                            [
                                ("Open photos", format!("{MOD}O")),
                                ("Add folder", format!("{MOD}⇧O")),
                                ("Find", format!("{MOD}F")),
                                ("Grid / Loupe", "G / E".into()),
                                ("Rate active photo", "0 – 5".into()),
                                ("Pick / Reject / Clear", "P / X / U".into()),
                                ("Previous / next", "←  →".into()),
                                ("Fit / 100%", "Space".into()),
                                ("Sidebar", format!("{MOD}B")),
                                ("Inspector", format!("{MOD}I")),
                                ("Full screen", "F11".into()),
                            ]
                            .into_iter()
                            .map(|(label, key)| {
                                row()
                                    .px_2()
                                    .h(px(26.))
                                    .justify_between()
                                    .text_color(rgb(MUTED))
                                    .child(label)
                                    .child(keycap(key))
                            }),
                        )
                    }),
            )
    }

    pub fn empty_canvas(&self) -> Div {
        let canvas = row()
            .flex_1()
            .min_h_0()
            .w_full()
            .justify_center()
            .overflow_hidden();
        let busy = self.session.selected.is_some() && self.error.is_none();
        let title = if busy {
            "Loading preview…"
        } else if self.error.is_some() {
            "Preview unavailable"
        } else {
            "Open a photo"
        };
        let description = self
            .error
            .clone()
            .unwrap_or_else(|| "JPEG, RAW, HEIF, PNG, WebP and TIFF".into());
        canvas
            .flex_col()
            .gap_3()
            .px_5()
            .child(icon(PHOTO, 46.).text_color(rgb(MUTED)))
            .child(div().text_size(px(23.)).child(title))
            .when(!busy, |d| {
                d.child(div().max_w_full().text_color(rgb(MUTED)).child(description))
                    .child(
                        button("choose", "Choose photos", Command::Open, self.can_load())
                            .mt_2()
                            .px_3()
                            .h(px(30.))
                            .bg(rgb(ACCENT))
                            .text_color(rgb(CANVAS))
                            .hover(|s| s.bg(rgb(0xc6f26b)))
                            .focus_visible(|s| s.border_color(rgb(TEXT)))
                            .child(icon(FOLDER, 16.).text_color(rgb(CANVAS)))
                            .child("Choose photos…")
                            .child(format!("{MOD}O")),
                    )
            })
    }

    fn status(&self) -> Div {
        let pos = self.session.position().map_or(0, |i| i + 1);
        let count = self.session.visible.len();
        row()
            .h(px(STATUS))
            .flex_none()
            .px_3()
            .text_size(px(11.))
            .text_color(rgb(MUTED))
            .border_t_1()
            .border_color(rgba(LINE))
            .bg(rgb(PANEL))
            .child(
                div().flex_1().truncate().font_family(MONO).child(
                    self.error
                        .clone()
                        .filter(|_| self.photo.is_some())
                        .unwrap_or_else(|| {
                            self.session
                                .current()
                                .map_or_else(String::new, |p| p.to_string_lossy().into_owned())
                        }),
                ),
            )
            .when(self.grid.shown, |d| {
                d.child(format!("{} selected", self.grid.selected.len()))
            })
            .when(!self.grid.shown && self.photo.is_some(), |d| {
                d.child(if self.loupe.error.is_some() {
                    "Preview only"
                } else if self.loupe.done {
                    "Full"
                } else {
                    "Preview"
                })
                .child(self.zoom_label())
            })
            .child(div().flex_none().child(if pos > 0 {
                format!("{pos} of {count}")
            } else if count == 1 {
                "1 photo".into()
            } else {
                format!("{count} photos")
            }))
    }

    fn inspector(&self, cols: Columns, height: f32, scale: f32) -> impl IntoElement {
        let mut panel = div()
            .id("inspector")
            .overflow_y_scroll()
            .flex_none()
            .h_full()
            .w(px(cols.right))
            .border_l_1()
            .border_color(rgba(LINE))
            .bg(rgb(PANEL))
            .px(px(16.))
            .child(row().h(px(TOOLBAR)).child(heading("Basic info")));
        let (Some(photo), Some(path)) = (&self.photo, self.session.current()) else {
            return panel.child(div().text_color(rgb(MUTED)).child(if self.error.is_some() {
                "Preview unavailable"
            } else if self.session.selected.is_none() {
                "No photo selected"
            } else {
                "Loading preview…"
            }));
        };
        let (w, h) = self.loupe.size.unwrap_or(photo.size);
        let factor = ((cols.right - 34.) / w as f32).min((height * 0.26).min(175.) / h as f32);
        let (nw, nh) = (w as f32 * factor, h as f32 * factor);
        let unit = scale * factor / self.loupe.factor.max(0.02);
        let cw = (cols.center * unit).min(nw);
        let ch = (self.loupe.viewport.1 * unit).min(nh);
        let navigator = row()
            .relative()
            .flex_none()
            .justify_center()
            .w(px(nw))
            .h(px(nh))
            .child(img(Arc::clone(&photo.image)).size_full())
            .when(!self.grid.shown && self.zoom && (cw < nw || ch < nh), |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px((nw - cw) / 2. - self.loupe.offset.0 * unit))
                        .top(px((nh - ch) / 2. - self.loupe.offset.1 * unit))
                        .w(px(cw))
                        .h(px(ch))
                        .border_1()
                        .border_color(rgb(ACCENT))
                        .bg(rgba(0xd6ff5815)),
                )
            });
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_uppercase();
        panel = panel
            .child(
                row()
                    .justify_center()
                    .w_full()
                    .bg(rgb(CANVAS))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .child(navigator),
            )
            .child(
                row()
                    .mt_3()
                    .child(div().flex_1().truncate().child(name(path)))
                    .child(
                        button("copy", "Copy path", Command::CopyPath, true).child(icon(COPY, 15.)),
                    ),
            )
            .child(self.management_panel())
            .child(detail("Format", ext))
            .child(detail(
                "File size",
                format!("{:.2} MiB", photo.bytes as f64 / 1048576.),
            ))
            .child(
                div()
                    .mt_3()
                    .pt_3()
                    .border_t_1()
                    .border_color(rgba(LINE))
                    .child(heading(if self.loupe.done && self.loupe.error.is_none() {
                        "Full image"
                    } else {
                        "Preview"
                    })),
            )
            .child(detail("Pixels", format!("{w} × {h}")))
            .child(detail("View", self.zoom_label()))
            .when_some(self.loupe.error.as_ref(), |d, error| {
                d.child(div().text_color(rgb(MUTED)).child(error.clone()))
            })
            .child(detail("Display scale", format!("{scale}×")));
        panel.child(self.info())
    }

    fn info(&self) -> Div {
        let section = div()
            .mt_3()
            .pt_3()
            .pb_3()
            .border_t_1()
            .border_color(rgba(LINE))
            .child(heading("Metadata"));
        let Some(Ok(details)) = &self.details else {
            let message = match &self.details {
                Some(Err(error)) => error.clone(),
                _ => "Reading metadata…".into(),
            };
            return section.child(div().mt_2().text_color(rgb(MUTED)).child(message));
        };
        let capture = &details.capture_metadata;
        let mut section = section
            .when_some(details.width.zip(details.height), |d, (w, h)| {
                d.child(detail("Original", format!("{w} × {h}")))
            })
            .children(
                [
                    ("Camera", &capture.camera_model),
                    ("Lens", &capture.lens_model),
                    ("Captured", &capture.captured_at),
                    ("Focal length", &capture.focal_length),
                    ("Aperture", &capture.aperture),
                    ("Exposure", &capture.exposure_time),
                    ("ISO", &capture.iso),
                ]
                .into_iter()
                .filter_map(|(key, value)| value.as_ref().map(|v| detail(key, v.clone()))),
            );
        if let Some(projection) = &self.metadata {
            use oxy_core::contracts::ResourceLoadStatus;
            section = match projection.status {
                ResourceLoadStatus::Loading => section.child(detail("Rating", "Reading…".into())),
                ResourceLoadStatus::Error => section.child(detail("Rating", "Unavailable".into())),
                ResourceLoadStatus::Ready => section
                    .child(detail(
                        "Rating",
                        projection
                            .rating
                            .map_or_else(|| "Unrated".into(), |n| format!("{n} / 5")),
                    ))
                    .when_some(projection.color_label.clone(), |d, label| {
                        d.child(detail("Color", label))
                    })
                    .when_some(projection.pick_label, |d, pick| {
                        d.child(detail("Pick", pick.as_str().into()))
                    }),
            };
        }
        section
    }

    fn splitter(panel: Panel, x: f32, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(match panel {
                Panel::Sidebar => "resize-sidebar",
                Panel::Inspector => "resize-inspector",
            })
            .absolute()
            .top_0()
            .left(px(x - 3.))
            .w(px(6.))
            .h_full()
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(|s| s.bg(rgba(HOVER)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, _, _, cx| {
                    view.layout.drag = Some(panel);
                    cx.notify();
                }),
            )
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.summaries(cx);
        if let Some(started) = self.measure.take() {
            cx.on_next_frame(window, move |_, window, cx| {
                cx.on_next_frame(window, move |view, window, cx| {
                    view.frame(started, window, cx);
                });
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
                    && let Some(next) = view.library.next.take()
                {
                    view.browse(crate::library::Operation::More(next), cx);
                }
            });
        }
        let size = window.viewport_size();
        let width = f32::from(size.width);
        let cols = self.layout.columns(width);
        let scale = window.scale_factor();
        div()
            .id("workspace")
            .key_context(if self.finding || self.management.draft.is_some() {
                "Find"
            } else {
                "Viewer"
            })
            .track_focus(&self.focus)
            .tab_group()
            .tab_stop(false)
            .on_action(cx.listener(Self::run))
            .on_key_down(cx.listener(Self::type_filter))
            .on_mouse_move(
                cx.listener(|view, event: &gpui::MouseMoveEvent, window, cx| {
                    if view.layout.drag.is_some() {
                        if event.dragging() {
                            view.layout.resize(
                                window.viewport_size().width.into(),
                                event.position.x.into(),
                            );
                        } else {
                            view.layout.drag = None;
                        }
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, _, _, _| view.layout.drag = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _, _, _| view.layout.drag = None),
            )
            .flex()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(rgb(CANVAS))
            .text_size(px(12.))
            .text_color(rgb(TEXT))
            .when(cols.left > 0., |d| d.child(self.sidebar(cols.left, cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .h_full()
                    .min_w_0()
                    .flex_1()
                    .child(self.toolbar(cols))
                    .when(self.grid.shown, |d| {
                        d.child(self.grid_view(cols.center, cx))
                    })
                    .when(!self.grid.shown, |d| {
                        d.child(self.loupe_view(
                            cols.center,
                            f32::from(size.height) - TOOLBAR - STATUS,
                            scale,
                            cx,
                        ))
                    })
                    .child(self.status()),
            )
            .when(cols.right > 0., |d| {
                d.child(self.inspector(cols, size.height.into(), scale))
            })
            .when(cols.left > 0., |d| {
                d.child(Self::splitter(Panel::Sidebar, cols.left, cx))
            })
            .when(cols.right > 0., |d| {
                d.child(Self::splitter(Panel::Inspector, width - cols.right, cx))
            })
    }
}
