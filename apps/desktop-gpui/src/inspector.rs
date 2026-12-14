//! Photo details, editable markings and tag management.
mod controls;
pub(crate) mod management;

use crate::{
    Viewer,
    shell::actions::Command,
    ui::components::*,
    ui::theme::*,
    workspace::{Columns, name},
};
use gpui::{Div, div, prelude::*, px};
use gpui_kit::component::{
    Sizable, Theme,
    clipboard::Clipboard,
    description_list::{DescriptionItem, DescriptionList},
    empty::Empty,
    scroll::ScrollableElement,
    separator::Separator,
    spinner::Spinner,
};

fn attributes() -> DescriptionList {
    DescriptionList::horizontal()
        .columns(1)
        .label_width(gpui::relative(0.42))
        .bordered(false)
        .xsmall()
}

fn detail(label: &'static str, value: String) -> DescriptionItem {
    DescriptionItem::new(
        div()
            .text_size(CAPTION)
            .truncate()
            .child(label)
            .into_any_element(),
    )
    .value(
        div()
            .text_size(CAPTION)
            .font_family(MONO)
            .text_right()
            .truncate()
            .child(value)
            .into_any_element(),
    )
}

fn format_bytes(bytes: u64) -> String {
    if bytes < 1_000_000 {
        format!("{} KB", (bytes + 500) / 1000)
    } else {
        let tenths = bytes.saturating_add(50000) / 100000;
        format!("{}.{} MB", tenths / 10, tenths % 10)
    }
}

fn capture(theme: &Theme, label: &'static str, value: Option<&str>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .h(px(50.))
        .px_2()
        .py_2()
        .bg(theme.popover)
        .child(
            div()
                .font_family(MONO)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .truncate()
                .child(value.unwrap_or("—").to_owned()),
        )
        .child(
            div()
                .text_size(CAPTION)
                .text_color(theme.muted_foreground)
                .child(label),
        )
}

impl Viewer {
    pub(crate) fn inspector(
        &self,
        cols: Columns,
        scale: f32,
        theme: &Theme,
    ) -> impl IntoElement + use<> {
        let l = &self.layout;
        let panel = div()
            .overflow_y_scrollbar()
            .id("inspector")
            .flex_none()
            .h_full()
            .w(px(cols.right))
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.background)
            .px(px(13.))
            .pb_3()
            .when_some(
                self.management
                    .sync
                    .as_ref()
                    .filter(|s| s.failed_count + s.pending_count > 0),
                |panel, status| {
                    let label = if l.chinese {
                        format!(
                            "XMP · {} 待写 · {} 失败",
                            status.pending_count, status.failed_count
                        )
                    } else {
                        format!(
                            "XMP · {} pending · {} failed",
                            status.pending_count, status.failed_count
                        )
                    };
                    panel.child(row().child(div().flex_1().child(label)).when(
                        status.failed_count > 0,
                        |r| {
                            r.child(
                                button(
                                    "retry-tags",
                                    status
                                        .last_error
                                        .clone()
                                        .unwrap_or_else(|| l.text("Retry").into()),
                                    Command::File(crate::operations::Action::RetryTags),
                                    true,
                                )
                                .child(l.text("Retry")),
                            )
                        },
                    ))
                },
            );
        let Some(path) = self.session.current() else {
            return panel
                .when_some(self.management.notice.clone(), |d, msg| {
                    d.child(div().text_color(theme.primary).child(msg))
                })
                .child(
                    Empty::new()
                        .h_full()
                        .justify_center()
                        .gap_2()
                        .text_size(CAPTION)
                        .text_color(theme.muted_foreground)
                        .child(icon(PHOTO, 25.).text_color(theme.muted_foreground))
                        .child(l.text("Select a photo to view details")),
                );
        };
        let bytes = self.photo.as_ref().map(|photo| photo.bytes).or_else(|| {
            self.details
                .as_ref()?
                .as_ref()
                .ok()
                .map(|details| details.asset.size_bytes)
        });
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_uppercase();
        panel
            .child(
                row()
                    .h(px(42.))
                    .child(
                        div()
                            .flex_1()
                            .text_size(CAPTION)
                            .text_color(theme.muted_foreground)
                            .child(l.text("Basic info")),
                    )
                    .when(self.management.saving, |d| {
                        d.child(div().text_color(theme.primary).child(l.text("Saving…")))
                    })
                    .child(
                        button(
                            "file-actions",
                            l.text("Photo actions"),
                            Command::File(crate::operations::Action::Menu),
                            self.session.position().is_some(),
                        )
                        .child(icon(MORE, 16.)),
                    ),
            )
            .child(self.info(theme))
            .child(Separator::horizontal().mt_3())
            .child(self.management_panel(theme))
            .child(Separator::horizontal().my_2())
            .child(heading(l.text("File information")))
            .child(
                row()
                    .child(div().flex_1().min_w_0().truncate().child(name(path)))
                    .child(
                        Clipboard::new("copy")
                            .accessibility_label(l.text("Copy path"))
                            .tooltip(l.text("Copy path"))
                            .value(path.to_string_lossy().into_owned()),
                    ),
            )
            .child(
                attributes()
                    .child(detail(l.text("Format"), ext))
                    .when_some(bytes, |d, bytes| {
                        d.child(detail(l.text("File size"), format_bytes(bytes)))
                    })
                    .when_some(self.photo.as_ref(), |d, photo| {
                        let (w, h) = self.loupe.size.unwrap_or(photo.size);
                        d.child(detail(
                            l.text(if self.loupe.done && self.loupe.error.is_none() {
                                "Full image"
                            } else {
                                "Preview"
                            }),
                            format!("{w} × {h}"),
                        ))
                    })
                    .child(detail(l.text("View"), self.zoom_label()))
                    .child(detail(l.text("Display scale"), format!("{scale}×"))),
            )
            .when_some(self.loupe.error.as_ref(), |d, error| {
                d.child(
                    div()
                        .text_color(theme.muted_foreground)
                        .child(error.clone()),
                )
            })
    }
    fn info(&self, theme: &Theme) -> Div {
        let l = &self.layout;
        let Some(Ok(details)) = &self.details else {
            return row()
                .when(self.details.is_none(), |r| r.child(Spinner::new().xsmall()))
                .text_color(theme.muted_foreground)
                .child(match &self.details {
                    Some(Err(error)) => error.clone(),
                    _ => l.text("Reading metadata…").to_owned(),
                });
        };
        let c = &details.capture_metadata;
        let iso = c.iso.as_ref().map(|iso| format!("ISO {iso}"));
        let dimensions = details
            .width
            .zip(details.height)
            .map(|(w, h)| format!("{w} × {h}"));
        let strip = div()
            .mb_2()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .overflow_hidden()
            .bg(theme.border)
            .child(
                row()
                    .gap_px()
                    .child(capture(theme, l.text("Aperture"), c.aperture.as_deref()))
                    .child(capture(
                        theme,
                        l.text("Exposure"),
                        c.exposure_time.as_deref(),
                    )),
            )
            .child(
                row()
                    .mt_px()
                    .gap_px()
                    .child(capture(
                        theme,
                        l.text("Focal length"),
                        c.focal_length.as_deref(),
                    ))
                    .child(capture(theme, "ISO", iso.as_deref())),
            );
        let modified = i64::try_from(details.asset.modified_at_ms)
            .ok()
            .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
            .map(|t| {
                t.to_zoned(jiff::tz::TimeZone::system())
                    .strftime("%Y-%m-%d %H:%M:%S")
                    .to_string()
            });
        let sidecar = details.asset.has_sidecar;
        let source = if sidecar {
            l.text("Sidecar overrides embedded metadata")
        } else if matches!(
            details.metadata_capability.provider,
            oxy_core::contracts::MetadataProvider::Native
                | oxy_core::contracts::MetadataProvider::Exiftool
        ) {
            l.text("Embedded metadata")
        } else {
            "—"
        };
        div().child(strip).text_size(CAPTION).child(
            attributes()
                .child(detail(
                    l.text("Sidecar"),
                    if sidecar { "XMP".into() } else { "—".into() },
                ))
                .child(detail(l.text("Metadata source"), source.to_owned()))
                .children(
                    [
                        ("Pixels", &dimensions),
                        ("Chroma", &c.chroma_subsampling),
                        ("Temperature", &c.color_temperature),
                        ("Tint", &c.tint),
                        ("Dynamic range", &c.dynamic_range_optimizer),
                        ("Captured", &c.captured_at),
                        ("Modified", &modified),
                        ("Compensation", &c.exposure_compensation),
                        ("Camera make", &c.camera_make),
                        ("Camera", &c.camera_model),
                        ("Lens make", &c.lens_make),
                        ("Lens", &c.lens_model),
                        ("Drive mode", &c.release_mode),
                    ]
                    .into_iter()
                    .map(|(key, value)| {
                        detail(l.text(key), value.clone().unwrap_or_else(|| "—".into()))
                    }),
                ),
        )
    }
}
