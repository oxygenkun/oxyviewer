use super::{
    GIB, Section, Setting,
    controls::{meter, preference_row, range_field, switch_row},
};
use crate::{
    Viewer,
    shell::actions::Command,
    ui::components::{button, form_action, form_input, heading, icon, row},
    ui::theme::*,
};
use gpui::{Div, div, prelude::*, px};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::{Sizable, Theme};
use gpui_kit::component::{
    alert::Alert,
    button::ButtonVariant,
    clipboard::Clipboard,
    group_box::{GroupBox, GroupBoxVariants},
    separator::Separator,
    spinner::Spinner,
};
use oxy_core::contracts::{AboutLink, AssetKind};
pub(super) fn settings_group(id: impl Into<gpui::ElementId>, density: Density) -> GroupBox {
    let spacing = density.panel_spacing();
    GroupBox::new().id(id).fill().content_style(
        gpui::StyleRefinement::default()
            .px(spacing.md)
            .py(spacing.sm)
            .gap(spacing.xs),
    )
}

impl Viewer {
    pub(super) fn settings_content(&self, theme: &Theme) -> Div {
        let content = self.page_content(theme);
        div()
            .text_size(BODY)
            .when(self.settings.busy, |d| {
                d.child(
                    row()
                        .child(Spinner::new().small())
                        .child(self.layout.text("Reading settings…")),
                )
            })
            .when_some(self.settings.error.clone(), |d, e| {
                d.child(Alert::error("settings-error", e).small())
            })
            .child(if self.settings.page == Section::General {
                content.into_any_element()
            } else {
                settings_group(
                    ("settings-group", self.settings.page as usize),
                    self.layout.density,
                )
                .child(content)
                .into_any_element()
            })
    }
    pub(super) fn page_content(&self, theme: &Theme) -> Div {
        use Setting::*;
        let state = &self.settings;
        let layout = &self.layout;
        let ready = !state.busy && !self.picking;
        let item = |id: usize, label: &str, op: Setting, enabled: bool| {
            button(
                ("setting", id),
                label.to_owned(),
                Command::Settings(op),
                enabled,
            )
            .map(|b| {
                form_action(
                    b,
                    match op {
                        ApplyLimit | SaveApp if enabled => ButtonVariant::Primary,
                        RemoveApp(_) | Clear if enabled => ButtonVariant::Danger,
                        Link(_) => ButtonVariant::Link,
                        _ => ButtonVariant::Default,
                    },
                )
            })
            .child(div().text_size(BODY).child(label.to_owned()))
        };
        let mut panel = div().text_size(BODY);
        if state.page == Section::General {
            return panel.child(self.general_settings(ready, theme));
        }

        let range = |slider: &super::Slider, key, value: String| {
            let label = layout.text(key);
            preference_row(div(), layout.density)
                .child(div().min_w_0().child(label))
                .child(range_field(slider, label))
                .child(
                    div()
                        .flex_none()
                        .min_w(px(42.))
                        .text_right()
                        .font_family(MONO)
                        .text_color(theme.muted_foreground)
                        .child(value),
                )
        };
        if state.page == Section::Media
            && let Some(sliders) = &state.sliders
        {
            panel = panel.child(range(
                &sliders.prefetch,
                "Full images ahead",
                layout.prefetch.to_string(),
            ));
        }
        if state.page == Section::Display {
            return panel
                .when_some(state.sliders.as_ref(), |p, sliders| {
                    p.child(range(
                        &sliders.zoom,
                        "Zoom sensitivity",
                        format!("{}%", layout.sensitivity),
                    ))
                })
                .children(
                    [
                        ("Zoom with mouse wheel", layout.wheel_zoom, Wheel),
                        ("Camera focus areas", layout.focus_boxes, Focus),
                        ("Show grid metadata", layout.grid_metadata, Grid),
                        ("Show loupe metadata", layout.loupe_metadata, Loupe),
                        ("Sony HIF sharpening", layout.sharpen, Sharpen),
                        (
                            "Auto-hide video controls",
                            layout.video_controls_auto_hide,
                            VideoControlsAutoHide,
                        ),
                    ]
                    .map(|(key, on, op)| {
                        switch_row(key, layout.text(key), on, op).density(layout.density)
                    }),
                )
                .when_some(state.sliders.as_ref(), |p, sliders| {
                    p.child(range(
                        &sliders.video_opacity,
                        "Video controls opacity",
                        format!("{}%", layout.video_controls_opacity),
                    ))
                });
        }
        if state.page == Section::Shortcuts {
            return panel.child(self.binding_panel(theme));
        }
        if state.page == Section::About {
            let t = |s: &'static str| layout.text(s);
            return panel
                .child(format!(
                    "OxyViewer · GPUI {} · oxygenkun",
                    env!("CARGO_PKG_VERSION")
                ))
                .child(
                    row()
                        .my_2()
                        .child(item(90, t("Repository"), Link(AboutLink::Repository), true))
                        .child(item(91, t("License"), Link(AboutLink::License), true))
                        .child(item(92, t("Releases"), Link(AboutLink::Releases), true)),
                )
                .child(
                    switch_row(
                        "auto-updates",
                        t("Check once one minute after startup"),
                        layout.auto_updates,
                        Updates,
                    )
                    .density(layout.density),
                )
                .child(
                    item(
                        94,
                        t(if state.checking {
                            "Checking…"
                        } else {
                            "Check for updates"
                        }),
                        Check,
                        !state.checking,
                    )
                    .loading(state.checking),
                )
                .when_some(state.update_error.clone(), |d, e| {
                    d.child(Alert::error("update-error", e).small())
                })
                .when_some(state.release.as_ref(), |d, r| {
                    d.child(format!(
                        "{} · {}",
                        t(if r.update_available {
                            "Update available"
                        } else {
                            "Up to date"
                        }),
                        r.latest_version
                    ))
                });
        }
        if state.page == Section::Media || state.page == Section::Library {
            let Some(data) = &state.data else {
                return panel;
            };
            if state.page == Section::Media {
                panel = panel.child(section(self.layout.text("Media and storage")));
                let cache = &data.cache;
                panel = panel
                    .child(
                        row()
                            .child(self.layout.text("Preview cache"))
                            .child(format!(
                                "{:.2} / {} GiB",
                                cache.used_size_bytes as f64 / GIB as f64,
                                cache.max_size_bytes / GIB
                            )),
                    )
                    .child(meter(
                        "cache-usage",
                        layout.text("Preview cache"),
                        cache.used_size_bytes,
                        cache.max_size_bytes,
                    ))
                    .when_some(state.cache_input.as_ref(), |panel, editor| {
                        let invalid = !state.cache_limit_valid();
                        let label = if invalid {
                            layout.text("Cache limit must be a whole number from 1 to 500 GiB")
                        } else {
                            layout.text("Cache limit (1–500 GiB)")
                        };
                        panel.child(
                            row()
                                .my_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .when(invalid, |s| s.text_color(theme.danger))
                                        .child(label),
                                )
                                .child(
                                    div().w(px(80.)).child(
                                        form_input(Input::new(editor))
                                            .aria_label(label)
                                            .when(invalid, |input| {
                                                input
                                                    .border_color(theme.danger)
                                                    .bg(theme.danger.opacity(0.1))
                                            })
                                            .disabled(!ready),
                                    ),
                                )
                                .child(item(
                                    20,
                                    layout.text("Apply limit"),
                                    ApplyLimit,
                                    ready && state.limit.is_some_and(|n| n != cache.max_size_bytes),
                                )),
                        )
                    })
                    .child(
                        div()
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(cache.location.to_string_lossy().into_owned()),
                    )
                    .child(
                        row()
                            .my_2()
                            .child(item(22, self.layout.text("Choose…"), Choose, ready))
                            .child(item(
                                23,
                                self.layout.text("Restore default"),
                                Restore,
                                ready && cache.is_custom_location,
                            ))
                            .child(item(24, self.layout.text("Clear previews…"), Clear, ready)),
                    )
                    .when(
                        data.raw.availability
                            == oxy_core::contracts::RawSystemAvailability::Missing,
                        |d| d.child(layout.text("System RAW extension missing")),
                    )
                    .when(
                        data.raw.attempt.as_ref().is_some_and(|a| {
                            a.state == oxy_core::contracts::RawSystemAttemptState::UnsupportedFile
                        }),
                        |d| d.child(layout.text("This RAW file is unsupported")),
                    )
                    .child(data.codecs.clone())
                    .when_some(data.raw.detail.clone(), gpui::ParentElement::child)
                    .when_some(
                        data.raw.attempt.as_ref().and_then(|a| a.detail.clone()),
                        gpui::ParentElement::child,
                    )
                    .child(
                        row()
                            .child(item(45, layout.text("Recheck"), RefreshRaw, ready))
                            .when(ready, |r| {
                                r.child(
                                    Clipboard::new("copy-diagnostics")
                                        .label(layout.text("Copy diagnostics"))
                                        .value(format!("{}\n{:#?}", data.codecs, data.raw)),
                                )
                            })
                            .when(!ready, |r| {
                                r.child(
                                    div()
                                        .text_color(theme.muted_foreground)
                                        .child(layout.text("Copy diagnostics")),
                                )
                            }),
                    )
                    .when(cfg!(windows) && data.raw.install_available, |d| {
                        d.child(
                            row()
                                .child(item(
                                    47,
                                    layout.text("Install RAW extension"),
                                    RawInstall(false),
                                    ready,
                                ))
                                .child(item(
                                    48,
                                    layout.text("Official page"),
                                    RawInstall(true),
                                    ready,
                                )),
                        )
                    })
                    .when(self.operations.awaiting_tool.is_some(), |d| {
                        d.child(layout.text("ExifTool is required to write originals"))
                            .child(item(49, layout.text("Recheck"), Reload, ready))
                    })
                    .child(
                        row()
                            .child(item(
                                31,
                                self.layout.text("Choose ExifTool…"),
                                ExifTool,
                                ready,
                            ))
                            .child(item(
                                32,
                                self.layout.text("Install ExifTool…"),
                                InstallExifTool,
                                ready,
                            )),
                    )
                    .when(
                        self.session.current().and_then(AssetKind::from_path)
                            == Some(AssetKind::Raw),
                        |d| {
                            d.child(item(
                                25,
                                self.layout.text("Retry RAW decode"),
                                RetryRaw,
                                ready,
                            ))
                        },
                    );
                return panel;
            }
            panel = panel
                .child(section(self.layout.text("Tag indexing")))
                .child(item(
                    29,
                    layout.text("Scan all folders"),
                    ScanRoot(None),
                    ready
                        && !self.services.core.tag_scan.status().running
                        && !self.library.roots.is_empty(),
                ))
                .child(layout.sync_summary(self.management.sync.as_ref().unwrap_or(&data.sync)));
            let status = self.services.core.tag_scan.status();
            panel = panel
                .child(layout.scan_summary(status.processed, status.failed))
                .child(
                    row()
                        .child(item(
                            26,
                            self.layout.text("Scan folder"),
                            Scan,
                            ready && !status.running && self.library.directory.is_some(),
                        ))
                        .child(item(
                            27,
                            if status.paused {
                                self.layout.text("Resume")
                            } else {
                                self.layout.text("Pause")
                            },
                            Pause,
                            ready && status.running,
                        ))
                        .child(item(
                            28,
                            self.layout.text("Cancel"),
                            Cancel,
                            ready && status.running,
                        )),
                );
            panel = panel.child(section(self.layout.text("Library folders")));
            if let Some(msg) = &state.message {
                panel = panel.child(msg.clone());
            }
            if let Some(plan) = &state.plan {
                panel = panel.child(plan.description()).child(
                    row()
                        .child(item(33, self.layout.text("Cancel"), DiscardPlan, ready))
                        .child(item(
                            34,
                            self.layout.text("Confirm folder change"),
                            ApplyPlan,
                            ready,
                        )),
                );
            } else {
                for (i, path) in self.library.roots.iter().enumerate() {
                    panel = panel.child(
                        row()
                            .h(px(32.))
                            .child(
                                div()
                                    .truncate()
                                    .flex_1()
                                    .child(path.to_string_lossy().into_owned()),
                            )
                            .child(
                                button(
                                    ("scan-root", i),
                                    layout.text("Scan folder"),
                                    Command::Settings(ScanRoot(Some(i))),
                                    ready && !status.running,
                                )
                                .child(icon(IconName::Search, 14.)),
                            )
                            .child(
                                button(
                                    ("relink", i),
                                    "Relink library root",
                                    Command::Settings(Relink(i)),
                                    ready && !self.library.busy,
                                )
                                .child(self.layout.text("Relink…")),
                            ),
                    );
                }
                panel = panel.child(item(
                    35,
                    self.layout.text("Migrate current folder…"),
                    Migrate,
                    ready
                        && self.settings.progress.is_none()
                        && !self.library.busy
                        && self.library.session.is_some(),
                ));
            }
            for (i, status) in data.migrations.iter().enumerate() {
                panel = panel.child(format!(
                    "#{} · {:?} · {} / {} MiB · {}",
                    status.id,
                    status.phase,
                    status.copied_bytes >> 20,
                    status.total_bytes >> 20,
                    status.destination.display()
                ));
                if status.total_bytes > 0 {
                    panel = panel.child(meter(
                        gpui::SharedString::from(format!("migration-progress-{}", status.id)),
                        self.layout.text("Folder migration"),
                        status.copied_bytes,
                        status.total_bytes,
                    ));
                }
                if let Some(detail) = &status.detail {
                    panel = panel.child(detail.clone());
                }
                if let Some(path) = &status.recovery {
                    panel = panel.child(format!(
                        "{} · {}",
                        self.layout.text("Recovery"),
                        path.display()
                    ));
                }
                if let Some(path) = &status.staging {
                    panel = panel.child(format!(
                        "{} · {}",
                        self.layout.text("Staging"),
                        path.display()
                    ));
                }
                if status.can_restore_source {
                    panel = panel.child(
                        button(
                            ("restore", i),
                            "Restore source",
                            Command::Settings(RestoreSource(i)),
                            ready,
                        )
                        .child(self.layout.text("Restore source…")),
                    );
                }
            }
            if !data.recovery.is_empty() {
                panel = panel.child(section(self.layout.text("Interrupted file operations")));
                for r in &data.recovery {
                    panel = panel.child(format!(
                        "#{} · {} · {}",
                        r.id,
                        r.phase,
                        r.detail
                            .as_deref()
                            .unwrap_or("Inspect files before continuing")
                    ));
                    if r.phase == "filesApplied" {
                        panel = panel.child(
                            button(
                                ("recover", r.id as usize),
                                self.layout.text("Retry catalog update"),
                                Command::File(crate::operations::Action::Recover(r.id)),
                                !self.operations.busy,
                            )
                            .child(self.layout.text("Retry catalog update")),
                        );
                    }
                }
            }
            return panel;
        }
        panel = panel.child(section(self.layout.text("External applications")));
        match self.services.core.external_apps.get() {
            Ok(apps) => {
                for (i, app) in apps.apps.iter().enumerate() {
                    if let Some((id, fields)) = &state.editing_app
                        && id == &app.id
                    {
                        panel = panel
                            .child(
                                form_input(Input::new(&fields[0]))
                                    .aria_label(layout.text("Application name")),
                            )
                            .child(
                                form_input(Input::new(&fields[1]))
                                    .aria_label(layout.text("Executable")),
                            )
                            .child(
                                row()
                                    .child(item(40, layout.text("Save"), SaveApp, ready))
                                    .child(item(
                                        41,
                                        layout.text("Cancel"),
                                        Page(Section::Apps),
                                        ready,
                                    )),
                            );
                        continue;
                    }
                    let default = apps.default_app_id.as_ref() == Some(&app.id);
                    panel = panel.child(
                        row()
                            .h(px(32.))
                            .child(div().flex_1().min_w_0().truncate().child(app.name.clone()))
                            .child(item(
                                102 + 5 * i,
                                layout.text("Edit app"),
                                EditApp(i),
                                ready,
                            ))
                            .child(item(
                                103 + 5 * i,
                                layout.text("Move up"),
                                MoveApp(i, i.saturating_sub(1)),
                                ready && i > 0,
                            ))
                            .child(item(
                                104 + 5 * i,
                                layout.text("Move down"),
                                MoveApp(i, i + 1),
                                ready && i + 1 < apps.apps.len(),
                            ))
                            .child(item(
                                100 + 5 * i,
                                if default {
                                    self.layout.text("Default")
                                } else {
                                    self.layout.text("Make default")
                                },
                                DefaultApp(i),
                                ready && !default,
                            ))
                            .child(item(
                                101 + 5 * i,
                                self.layout.text("Remove"),
                                RemoveApp(i),
                                ready,
                            )),
                    );
                }
                if apps.apps.is_empty() {
                    panel = panel.child(div().text_color(theme.muted_foreground).mb_2().child(
                        layout.text(
                            "No applications yet. Add one to open originals from the photo menu.",
                        ),
                    ));
                }
                panel = panel.child(item(30, self.layout.text("Add executable…"), AddApp, ready));
            }
            Err(e) => panel = panel.child(e),
        }
        panel
    }
}
fn section(title: &'static str) -> Div {
    div()
        .mt_3()
        .pt_2()
        .pb_1()
        .child(Separator::horizontal().mb_1())
        .child(heading(title))
}
