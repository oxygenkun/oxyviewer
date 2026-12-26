use crate::{Viewer, shell::actions::Command, ui::components::*, ui::theme::*};
use gpui::{div, prelude::*, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Sizable, Theme, spinner::Spinner, status_bar::StatusBar};

struct FileResult;
impl Viewer {
    // Progress stays in the status bar, where cancellation is always reachable.
    // Consume each terminal result once, even on frames redrawn by the decoder.
    pub(super) fn show_file_result(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) {
        use gpui_kit::component::{
            WindowExt,
            notification::{Notification, NotificationDelivery},
        };
        if !self.operations.busy
            && !self.operations.open
            && !self.settings.open
            && let Some(message) = self.operations.notice.take().filter(|s| !s.is_empty())
        {
            window.defer(cx, move |window, cx| {
                window.push_notification(
                    Notification::info(message)
                        .id::<FileResult>()
                        .delivery(NotificationDelivery::InApp)
                        .autohide(false),
                    cx,
                );
            });
        }
    }

    pub(crate) fn status(&self, width: f32, theme: &Theme) -> StatusBar {
        let bar = StatusBar::new()
            .flex_none()
            .h(px(STATUS))
            .py_0()
            .text_size(CAPTION);
        let compact = width < 480. * f32::from(self.layout.font_percent) / 100.;
        if self.operations.busy && !self.operations.deleting {
            return bar
                .child(Spinner::new().xsmall())
                .child(
                    div().truncate().flex_1().child(
                        self.operations
                            .notice
                            .clone()
                            .unwrap_or_else(|| self.layout.text("Working…").into()),
                    ),
                )
                .when(
                    self.operations.request.is_some() || self.operations.scan.is_some(),
                    |d| {
                        d.child(
                            button(
                                "stop-sync",
                                self.layout.text("Cancel"),
                                Command::File(crate::operations::Action::StopSync),
                                !self.operations.stopping,
                            )
                            .px_2()
                            .child(if self.operations.stopping {
                                self.layout.text("Stopping…")
                            } else {
                                self.layout.text("Cancel")
                            }),
                        )
                    },
                );
        }
        if let Some(issue) = self.input_config.issues.first() {
            return bar.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.danger)
                    .child(issue.clone()),
            );
        }
        let count = if self.catalog.active
            || (!self.session.filtered()
                && (self.library.next.is_some()
                    || self.library.paging
                    || self.library.failed.is_some()))
        {
            self.library
                .total
                .saturating_sub(self.session.len() - self.session.visible.len())
                .max(self.session.visible.len())
        } else {
            self.session.visible.len()
        };
        let pos = if self.snapshot_grid() {
            self.session.selected
        } else {
            self.session.position()
        }
        .map_or_else(|| "—".to_string(), |i| (i + 1).to_string());
        let path = self.grid.active_photo(&self.session).or_else(|| {
            if self.catalog.active {
                self.catalog.directory()
            } else {
                self.library.directory.as_deref()
            }
        });
        let message = self
            .error
            .clone()
            .or_else(|| self.settings.progress.clone());
        let filename = path
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        let prefix = path
            .filter(|_| !compact)
            .and_then(|p| p.parent())
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| format!("{}{}", p.display(), std::path::MAIN_SEPARATOR));
        let asset =
            if let Some(text) = message {
                div().min_w_0().truncate().child(text)
            } else {
                row()
                    .gap_0()
                    .overflow_hidden()
                    .when_some(prefix, |d, p| d.child(div().truncate().child(p)))
                    .child(div().flex_none().max_w_full().truncate().child(
                        filename.unwrap_or_else(|| {
                            if self.catalog.active {
                                String::new()
                            } else {
                                self.layout.text("No folder open").to_owned()
                            }
                        }),
                    ))
            };
        use oxy_core::contracts::AssetKind;
        let kind = self.session.current().and_then(AssetKind::from_path);
        let raw = kind == Some(AssetKind::Raw);
        let quality = if self.loupe.error.is_some() {
            (
                if raw {
                    "Full RAW failed · showing preview"
                } else {
                    "Full quality failed · showing preview"
                },
                theme.danger,
            )
        } else if self.loupe.done {
            (
                if raw {
                    "Full RAW ready"
                } else {
                    "Full quality ready"
                },
                theme.primary,
            )
        } else if raw {
            (
                if self.photo.is_some() {
                    "Preview · developing full RAW"
                } else {
                    "Loading preview"
                },
                theme.muted_foreground,
            )
        } else {
            ("Loading full quality", theme.muted_foreground)
        };
        let selected = self.grid.target_count(&self.session);
        let position = if compact || self.gallery_video {
            format!("{pos}/{count}")
        } else if self.layout.chinese {
            format!("{pos} / {count} 张照片")
        } else {
            format!("{pos} / {count} photos")
        };
        bar.when(!self.catalog.active, |r| {
            r.child(
                div()
                    .size(px(6.))
                    .flex_none()
                    .rounded_full()
                    .bg(theme.primary),
            )
        })
        .when(!self.imports.visible || !compact && self.grid.shown, |d| {
            d.child(asset.when(self.imports.visible, |a| {
                a.min_w_0().flex_1().overflow_hidden()
            }))
        })
        .when(
            !self.grid.shown
                && self.error.is_none()
                && matches!(kind, Some(AssetKind::Raw | AssetKind::Heif)),
            |d| {
                d.child(
                    row()
                        .flex_none()
                        .text_color(quality.1)
                        .child(div().size(px(6.)).rounded_full().bg(quality.1))
                        .child(self.layout.text(quality.0))
                        .when(!compact && raw && self.loupe.done, |r| {
                            let size = self
                                .loupe
                                .size
                                .or_else(|| self.photo.as_ref().map(|p| p.size));
                            r.when_some(size, |r, (w, h)| r.child(format!("{w} × {h}")))
                        }),
                )
            },
        )
        .when(self.imports.visible, |d| d.child(self.import_notice()))
        .when(!self.imports.visible, |d| d.child(div().flex_1()))
        .child(div().flex_none().font_family(MONO).child(position))
        .when(
            !self.gallery_video && !self.catalog.active && !(compact && self.imports.visible),
            |r| r.child(self.grid_controls(theme)),
        )
        .when(!self.catalog.active && (!compact || selected > 1), |r| {
            r.child(div().flex_none().child(self.layout.selected(selected)))
        })
    }
    fn import_notice(&self) -> gpui::Div {
        let label = self.imports.message(self.layout.chinese);
        row()
            .min_w(px(90.))
            .flex_1()
            .child(
                button(
                    "import-summary",
                    label.clone(),
                    Command::ImportDetails,
                    true,
                )
                .px_2()
                .flex_1()
                .min_w_0()
                .child(icon(
                    if self.imports.expanded {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronUp
                    },
                    13.,
                ))
                .child(div().truncate().child(label)),
            )
            .when(
                !self.imports.failed.is_empty() && !self.imports.pending(),
                |r| {
                    r.child(
                        button(
                            "retry-imports",
                            self.layout.text("Retry"),
                            Command::RetryImports,
                            self.can_load() && !self.library.busy,
                        )
                        .px_2()
                        .child(self.layout.text("Retry")),
                    )
                },
            )
            .child(
                button(
                    "dismiss-imports",
                    self.layout.text("Dismiss"),
                    Command::DismissImports,
                    true,
                )
                .child(icon(IconName::X, 13.)),
            )
    }
}
