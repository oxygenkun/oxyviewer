//! This panel shares the playback controls' native video cutout.
use super::*;
use gpui_kit::{
    base::{Radio, RadioGroup},
    component::{Disableable, Sizable, button::Button, scroll::ScrollableElement},
};
use oxy_core::contracts::{VideoLut, VideoLutIssue};

pub(super) struct Panel {
    pub(super) open: bool,
    trigger: gpui::FocusHandle,
    entries: Vec<VideoLut>,
    busy: bool,
    error: Option<String>,
}

impl Panel {
    pub(super) fn new(cx: &Context<Player>) -> Self {
        Self {
            open: false,
            trigger: cx.focus_handle(),
            entries: Vec::new(),
            busy: false,
            error: None,
        }
    }
}

impl Player {
    pub(crate) fn close_luts(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.luts.open {
            return false;
        }
        self.luts.open = false;
        window.focus(&self.luts.trigger, cx);
        self.controls.wake(cx);
        cx.notify();
        true
    }

    fn choose_lut(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.luts.error = self.session.control(VideoAction::SetLut(id)).err();
        if let Ok(state) = self.session.state() {
            self.state = state;
        }
        self.controls.wake(cx);
        cx.notify();
    }

    fn refresh_luts(&mut self, import: bool, cx: &mut Context<Self>) {
        if self.luts.busy {
            return;
        }
        self.luts.busy = true;
        self.luts.error = None;
        let revision = self.state.lut.revision;
        let library = self.session.luts();
        let picker = import.then(|| {
            cx.prompt_for_paths(gpui::PathPromptOptions {
                files: true,
                directories: false,
                multiple: false,
                prompt: Some(self.layout.text("Import LUT…").to_string().into()),
            })
        });
        cx.spawn(async move |this, cx| {
            let path = match picker {
                Some(choice) => match choice.await {
                    Ok(Ok(Some(paths))) => Ok(paths.into_iter().next()),
                    Ok(Ok(None)) => Ok(None),
                    Ok(Err(e)) => Err(std::io::Error::other(e.to_string())),
                    Err(e) => Err(std::io::Error::other(e.to_string())),
                },
                None => Ok(None),
            };
            let result = cx
                .background_spawn(async move {
                    let entry = path?.map(|file| library.import(&file)).transpose()?;
                    Ok::<_, std::io::Error>((library.list()?, entry))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.luts.busy = false;
                match result {
                    Ok((list, entry)) => {
                        this.luts.entries = list;
                        if let Some(entry) = entry
                            && this.state.lut.revision == revision
                        {
                            this.choose_lut(Some(entry.id), cx);
                        }
                    }
                    Err(e) => this.luts.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn lut_button(&self, ready: bool, width: f32, cx: &Context<Self>) -> Button {
        let lut = &self.state.lut;
        let name = lut
            .applied
            .as_ref()
            .map_or("None", |v| v.file_name.as_str());
        let label = format!("{} · {name}", self.layout.text("Video LUT"));
        Button::new("video-lut")
            .ghost()
            .xsmall()
            .compact()
            .disabled(!ready)
            .track_focus(&self.luts.trigger)
            .accessibility_label(label.clone())
            .tooltip(label)
            .flex_none()
            .h(px(28.))
            .px_1()
            .when(lut.applied.is_some() || self.luts.open, |b| {
                b.text_color(cx.theme().primary)
            })
            .child(if lut.pending {
                "LUT…"
            } else if lut.issue.is_some() {
                "LUT !"
            } else {
                "LUT"
            })
            .when(width >= 620., |b| {
                b.child(div().max_w(px(72.)).truncate().child(name.to_owned()))
            })
            .on_click(cx.listener(|this, _, window, cx| {
                if !this.close_luts(window, cx) {
                    this.luts.open = true;
                    this.refresh_luts(false, cx);
                    cx.notify();
                }
            }))
    }

    pub(super) fn lut_panel(&self, window: &Window, cx: &Context<Self>) -> gpui::Div {
        let theme = cx.theme();
        let l = self.layout;
        let lut = &self.state.lut;
        let entries = &self.luts.entries;
        let height = (f32::from(window.viewport_size().height) * 0.26).clamp(56., 174.);
        let list = RadioGroup::new("video-lut-list")
            .aria_label(l.text("Video LUT"))
            .axis(gpui::Axis::Vertical)
            .children(
                std::iter::once(None)
                    .chain(entries.iter().map(Some))
                    .enumerate()
                    .map(|(index, item)| {
                        let id = item.map(|v| v.id.clone());
                        let label = item.map_or("None", |v| v.file_name.as_str()).to_owned();
                        let active = id == lut.requested_id;
                        let player = cx.weak_entity();
                        Radio::new(gpui::SharedString::from(
                            id.clone().unwrap_or_else(|| "none".into()),
                        ))
                        .accessibility_label(label.clone())
                        .checked(active)
                        .set_position(index + 1, entries.len() + 1)
                        .on_change(move |_, _, _, cx| {
                            let _ = player.update(cx, |this, cx| this.choose_lut(id.clone(), cx));
                        })
                        .flex()
                        .items_center()
                        .flex_none()
                        .w_full()
                        .h(px(28.))
                        .px_2()
                        .rounded(theme.radius)
                        .cursor_pointer()
                        .focus_visible(|s| crate::ui::components::control_focus(s, theme))
                        .hover(|s| s.bg(theme.secondary_hover))
                        .when(active, |d| d.bg(theme.tab_active).text_color(theme.primary))
                        .child(div().flex_1().truncate().child(label))
                        .when(active, |d| d.child(icon(IconName::Check, 15.)))
                    }),
            );
        let issue = match lut.issue {
            Some(VideoLutIssue::Load) => Some("Cannot read LUT. Import it again."),
            Some(VideoLutIssue::Apply) => Some("This player could not apply the LUT."),
            Some(VideoLutIssue::Save) => Some("Could not save the LUT selection."),
            Some(VideoLutIssue::Conflict) => {
                Some("Another window changed the LUT. Reopen the video.")
            }
            None if lut.pending || self.luts.busy => Some("Loading LUT…"),
            None => None,
        };
        let status = self
            .luts
            .error
            .clone()
            .or_else(|| issue.map(|s| l.text(s).to_string()));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .pb_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                row()
                    .child(l.text("Video LUT"))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_size(CAPTION)
                            .text_color(theme.muted_foreground)
                            .child(l.text("This video only")),
                    )
                    .child(
                        Button::new("import-lut")
                            .ghost()
                            .xsmall()
                            .disabled(self.luts.busy)
                            .label(l.text("Import LUT…"))
                            .on_click(cx.listener(|this, _, _, cx| this.refresh_luts(true, cx))),
                    )
                    .child(
                        button(
                            "close-luts",
                            l.text("Close LUT list"),
                            Command::Escape,
                            true,
                        )
                        .child(icon(IconName::X, 15.)),
                    ),
            )
            .child(
                div()
                    .id("lut-scroll")
                    .max_h(px(height))
                    .overflow_y_scrollbar()
                    .child(list),
            )
            .when_some(status, |d, status| {
                d.child(
                    row()
                        .text_size(CAPTION)
                        .child(div().flex_1().child(status))
                        .when(lut.issue == Some(VideoLutIssue::Save), |r| {
                            r.child(
                                Button::new("retry-lut")
                                    .ghost()
                                    .xsmall()
                                    .label(l.text("Retry"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.choose_lut(
                                            this.state.lut.applied.as_ref().map(|v| v.id.clone()),
                                            cx,
                                        );
                                    })),
                            )
                        }),
                )
            })
    }
}
