//! Photo details, editable markings and tag management.
mod controls;
pub(crate) mod management;
mod tags;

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
            .min_w_0()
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

fn capture(theme: &Theme, label: &str, value: Option<&str>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .h(px(50.))
        .px_2()
        .py_2()
        .bg(theme.secondary)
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
                .truncate()
                .child(label.to_owned()),
        )
}

impl Viewer {
    pub(crate) fn inspector(
        &self,
        cols: Columns,
        scale: f32,
        cx: &gpui::Context<Self>,
    ) -> impl IntoElement + use<> {
        use gpui_kit::component::ActiveTheme;
        let theme = cx.theme();
        let l = &self.layout;
        let panel = div()
            .overflow_y_scrollbar()
            .id("inspector")
            .flex_none()
            .h_full()
            .w(px(cols.right))
            .border_l_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .px(l.density.bordered_inset())
            .pb_3();
        // A short XMP drain must never insert a row above the inspector.
        let sync = self.management.sync.as_ref().and_then(|status| {
            use gpui_kit::assets::IconName;
            let failed = status.failed_count > 0;
            if !failed && status.pending_count == 0 {
                return None;
            }
            let mut label = l.sync_summary(status);
            if failed {
                if let Some(error) = &status.last_error {
                    label.push_str(&format!(" · {error}"));
                }
                label.push_str(&format!(" · {}", l.text("Retry")));
            }
            Some(
                button(
                    "retry-tags",
                    label,
                    Command::File(crate::operations::Action::RetryTags),
                    failed,
                )
                .child(if failed {
                    icon(IconName::TriangleAlert, 13.).text_color(theme.danger)
                } else {
                    icon(IconName::RefreshCw, 13.).text_color(theme.muted_foreground)
                }),
            )
        });
        let Some(path) = self.grid.active_photo(&self.session) else {
            return panel
                .children(sync)
                .when_some(self.management.notice.clone(), |d, msg| {
                    d.child(div().text_color(theme.primary).child(msg))
                })
                .child(
                    empty_state(false)
                        .h_full()
                        .justify_center()
                        .gap_2()
                        .text_size(CAPTION)
                        .text_color(theme.muted_foreground)
                        .child(icon(PHOTO, 25.).text_color(theme.muted_foreground))
                        .child(l.text("Select a photo to view details")),
                );
        };
        if oxy_media::video::is_video_candidate(path) {
            return panel
                .child(div().py_3().child(crate::workspace::name(path)))
                .child(l.text("Video · Read only"));
        }
        let details = self
            .details
            .as_ref()
            .and_then(|result| result.as_ref().ok());
        let file = details
            .map(|d| crate::workspace::FileInfo::from(&d.asset))
            .or_else(|| {
                self.session
                    .selected
                    .and_then(|i| self.session.marks[i].file)
            });
        let sidecar = file.is_some_and(|f| f.sidecar);
        let source = if sidecar {
            l.text("Sidecar overrides embedded metadata")
        } else if details.is_some_and(|d| {
            matches!(
                d.metadata_capability.provider,
                oxy_core::contracts::MetadataProvider::Native
                    | oxy_core::contracts::MetadataProvider::Exiftool
            )
        }) {
            l.text("Embedded metadata")
        } else {
            "—"
        };
        let bytes = file
            .map(|f| f.bytes)
            .or_else(|| self.photo.as_ref().map(|photo| photo.bytes));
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
                    .when(self.management.slow_details, |d| {
                        d.child(Spinner::new().xsmall())
                            .child(l.text("Reading metadata…"))
                    })
                    .children(sync)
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
            .child(self.info(theme, file.map(|f| f.modified)))
            .child(Separator::horizontal().mt_3())
            .child(self.management_panel(cx))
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
                    .child(detail(
                        l.text("Sidecar"),
                        if sidecar { "XMP".into() } else { "—".into() },
                    ))
                    .child(detail(l.text("Metadata source"), source.to_owned()))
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
    fn info(&self, theme: &Theme, modified: Option<u64>) -> Div {
        let l = &self.layout;
        if let Some(Err(error)) = &self.details {
            return row().text_color(theme.danger).child(error.clone());
        }
        let details = self.details.as_ref().and_then(|r| r.as_ref().ok());
        let pending = oxy_core::contracts::CaptureMetadata::default();
        let c = details.map_or(&pending, |d| &d.capture_metadata);
        let iso = c.iso.as_ref().map(|iso| format!("ISO {iso}"));
        let dimensions = details
            .and_then(|d| d.width.zip(d.height))
            .map(|(w, h)| format!("{w} × {h}"));
        let captured = c.captured_at.as_deref().map(capture_date);
        let exposure = format!(
            "{}    {}",
            l.text("Exposure value"),
            c.exposure_compensation.as_deref().unwrap_or("—")
        );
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
                    .child(capture(theme, &exposure, iso.as_deref())),
            );
        let modified = modified
            .and_then(|ms| i64::try_from(ms).ok())
            .and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok())
            .map(|t| {
                t.to_zoned(jiff::tz::TimeZone::system())
                    .strftime("%Y-%m-%d %H:%M:%S")
                    .to_string()
            });
        div().child(strip).text_size(CAPTION).child(
            attributes().children(
                [
                    ("Pixels", &dimensions),
                    ("Chroma", &c.chroma_subsampling),
                    ("Temperature", &c.color_temperature),
                    ("Tint", &c.tint),
                    ("DRO status", &c.dynamic_range_optimizer),
                    ("Captured", &captured),
                    ("Modified", &modified),
                    ("Camera make", &c.camera_make),
                    ("Camera", &c.camera_model),
                    ("Lens make", &c.lens_make),
                    ("Lens", &c.lens_model),
                ]
                .into_iter()
                .map(|(key, value)| {
                    detail(l.text(key), value.clone().unwrap_or_else(|| "—".into()))
                }),
            ),
        )
    }
}

fn capture_date(value: &str) -> String {
    if value.get(..10).is_some_and(|date| {
        date.bytes().enumerate().all(|(index, b)| {
            if matches!(index, 4 | 7) {
                b == b':'
            } else {
                b.is_ascii_digit()
            }
        })
    }) {
        value.replacen(':', "-", 2)
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_reformat_the_exif_date_prefix() {
        for (input, expected) in [
            ("2026:12:15 08:09:10", "2026-12-15 08:09:10"),
            ("2026-12-15 08:09:10", "2026-12-15 08:09:10"),
            ("08:09:10", "08:09:10"),
            ("未提供", "未提供"),
        ] {
            assert_eq!(super::capture_date(input), expected);
        }
    }
}
