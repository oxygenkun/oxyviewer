//! Persist the tutorial step with the workspace. Opening a loose photo,
//! restoring a session or a failed import must not advance it.
use crate::{
    Viewer,
    shell::actions::Command,
    ui::components::{button, popup, row},
    ui::theme::*,
    workspace::Columns,
};
use gpui::{Div, FontWeight, div, prelude::*, px};
use gpui_kit::component::{Theme, button::ButtonVariants};

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Guide {
    #[default]
    New,
    Folder,
    Grid,
    Loupe,
    Inspector,
    Done,
}
impl Guide {
    pub fn next(self) -> Self {
        match self {
            Self::New | Self::Folder => Self::Grid,
            Self::Grid => Self::Loupe,
            Self::Loupe => Self::Inspector,
            Self::Inspector | Self::Done => Self::Done,
        }
    }
    pub fn imported(self) -> Self {
        match self {
            Self::New | Self::Folder => Self::Grid,
            _ => self,
        }
    }
}

impl Viewer {
    pub fn guidance(&self, cols: Columns, theme: &Theme) -> Option<Div> {
        use Guide::*;
        let step = self.layout.guide;
        if step == Done
            || self.smoke
            || self.probe.is_some()
            || self.catalog.active
            || self.settings.open
            || self.operations.open
            || self.editing()
            || self.picking
            || self.library.busy && !self.library.paging
            || step == New && (!self.library.roots.is_empty() || self.session.len() > 0)
        {
            return None;
        }
        let active = self.library.session.is_some();
        let step = if active { step } else { Folder };

        let (n, title, body, anchor) = match step {
            Folder if cols.left == 0. => (
                1,
                "Start with a folder",
                "Open the sidebar to add a folder to your library.",
                24.,
            ),
            Folder | New => (
                1,
                "Start with a folder",
                "Click + beside Folders to browse photos in place.",
                cols.left - 50.,
            ),
            Grid => (
                2,
                "Browse the grid",
                "Use the grid button to compare photos. Shift-click to select a range.",
                cols.view_anchor(false),
            ),
            Loupe => (
                3,
                "Inspect a photo",
                "Double-click a thumbnail to open it. Zoom to 100% to check focus.",
                cols.view_anchor(true),
            ),
            Inspector => (
                4,
                "Photo details",
                "Use the inspector to view camera settings, rate photos and assign tags.",
                cols.left + cols.center - 24.,
            ),
            Done => return None,
        };
        let l = &self.layout;
        let width = 320.;
        let left = (anchor - width * 0.5).clamp(
            10.,
            (cols.left + cols.center + cols.right - width - 10.).max(10.),
        );
        let top = if step == Folder && cols.left > 0. {
            114.
        } else {
            TOOLBAR + 6.
        };
        let action = l.text(if step == Inspector { "Finish" } else { "Next" });
        let skip = l.text("Skip guide");
        Some(
            popup(theme)
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(width))
                .p_3()
                .child(
                    div()
                        .absolute()
                        .top(px(-2.))
                        .left(px((anchor - left - 12.).clamp(8., width - 32.)))
                        .w(px(24.))
                        .h(px(3.))
                        .rounded_full()
                        .bg(theme.primary),
                )
                .child(
                    row()
                        .child(
                            div()
                                .flex_1()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(HEADING)
                                .child(l.text(title)),
                        )
                        .child(
                            div()
                                .text_color(theme.muted_foreground)
                                .text_size(CAPTION)
                                .child(format!("{n} / 4")),
                        ),
                )
                .child(
                    div()
                        .py_2()
                        .text_color(theme.foreground)
                        .text_size(HEADING)
                        .child(l.text(body)),
                )
                .child(
                    row()
                        .when(step != Inspector, |r| {
                            r.child(
                                button("skip-guide", skip, Command::Guide(Done), true)
                                    .px_2()
                                    .text_color(theme.muted_foreground)
                                    .child(skip),
                            )
                        })
                        .child(div().flex_1())
                        .when(step != Folder || active, |r| {
                            r.child(
                                button("next-guide", action, Command::Guide(step.next()), true)
                                    .px_3()
                                    .primary()
                                    .child(action),
                            )
                        }),
                ),
        )
    }
}
