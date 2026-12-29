//! Desktop type and layout metrics. Preserve the distinction between fixed
//! pixels and text-relative GPUI shortcuts when changing font preferences.
use gpui::{Pixels, Rems, px, rems};
use gpui_kit::base::SpacingTokens;

pub(super) const BASE: f32 = 16.;
pub const CAPTION: Rems = rems(11. / BASE);
pub const BODY: Rems = rems(12. / BASE);
pub const HEADING: Rems = rems(13. / BASE);
// Tauri uses <small> inside an 11px tag label.
pub const TAG_COUNT: Rems = rems(11. * 5. / 6. / BASE);
pub const TITLE: Rems = rems(16. / BASE);
pub const PAGE_TITLE: Rems = rems(20. / BASE);
pub const BADGE: Rems = rems(10. / BASE);

pub const CONTROL: f32 = 26.;
pub const FIELD: f32 = 30.;
pub const FORM_CONTROL: f32 = 32.;
// Match the desktop CSS. Text scales with preferences, row geometry stays fixed.
pub const TREE_INDENT: f32 = 13.;
pub const TREE_ACTION: f32 = 21.;

pub const TOOLBAR: f32 = 52.;
pub const FILTERBAR: f32 = 44.;
pub const HEADER: f32 = TOOLBAR + FILTERBAR;
pub const FILMSTRIP: f32 = 116.;
pub const STATUS: f32 = 28.;
pub const MONO: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else if cfg!(target_os = "windows") {
    "Consolas"
} else {
    "monospace"
};

/// Kit 1.0 uses this same scale for Theme::spacing_tokens(). Pure builders
/// such as row() and form_input() do not require an App or a theme lookup.
pub fn space() -> SpacingTokens {
    SpacingTokens::default()
}

/// The desktop's compact row gap sits between Kit's xs and sm steps.
pub const ROW_GAP: Pixels = px(6.);
pub const SEARCH_INSET: Pixels = px(7.);
pub const FIELD_INSET: Pixels = px(10.);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Density {
    Compact,
    Comfortable,
    #[default]
    #[serde(other)]
    Standard,
}

impl Density {
    /// Only apply density to flexible panels. Fixed-size buttons, popups,
    /// media viewports and virtual photo cells keep their measured bounds.
    pub fn panel_spacing(self) -> SpacingTokens {
        let mut spacing = space();
        match self {
            Self::Compact => {
                spacing.sm = px(6.);
                spacing.md = px(10.);
            }
            Self::Standard => {}
            Self::Comfortable => {
                spacing.sm = px(10.);
                spacing.md = px(16.);
            }
        }
        spacing
    }

    /// Align content with the panel's one-pixel border.
    pub fn bordered_inset(self) -> Pixels {
        self.panel_spacing().md + px(1.)
    }

    pub fn sidebar_row(self) -> Pixels {
        match self {
            Self::Compact => px(26.),
            Self::Standard => px(30.),
            Self::Comfortable => px(34.),
        }
    }

    pub fn setting_row(self) -> Pixels {
        match self {
            Self::Compact => px(40.),
            Self::Standard => px(44.),
            Self::Comfortable => px(48.),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_spacing_tracks_kit_without_scaling_fixed_controls() {
        let spacing = Density::default().panel_spacing();
        assert_eq!(
            spacing,
            gpui_kit::component::Theme::default().spacing_tokens()
        );
        assert_eq!(
            [
                spacing.xxs,
                spacing.xs,
                spacing.sm,
                spacing.md,
                spacing.lg,
                spacing.xl,
                spacing.xxl
            ],
            [2., 4., 8., 12., 16., 24., 32.].map(px)
        );
        assert_eq!(Density::default().setting_row(), px(44.));
        assert_eq!(ROW_GAP, px(6.));
    }
}
