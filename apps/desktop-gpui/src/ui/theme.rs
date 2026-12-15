//! Opaque desktop surfaces. Kit and custom photo controls share the same roles.
use gpui::{App, Rems, px, rems, rgb, rgba};
use gpui_kit::component::{Theme, ThemeMode};

const BASE: f32 = 16.;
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
pub const SETTING_ROW: f32 = 44.;
const RADIUS: f32 = 8.;
const RADIUS_GROUP: f32 = 10.;

// Match the desktop CSS. Text scales with preferences, row geometry stays fixed.
pub const SIDEBAR_ROW: f32 = 30.;
pub const TREE_INDENT: f32 = 13.;
pub const TREE_ACTION: f32 = 21.;

const GROUP_FILL: u32 = 0xffffff0f;
const SELECTION_BORDER: u32 = (ACCENT << 8) | 0x61;
pub const FOCUS_FRAME: u32 = 0x30d158;
const DANGER: u32 = 0xff908c;

pub fn photo_matte() -> gpui::Hsla {
    rgb(0x1c1c1e).into()
}

// Nova neutral dark surfaces. Keep the lime action color and the photo matte
// independent of the navigation, fields and popup palette.
const CANVAS: u32 = 0x0a0a0a;
const PANEL: u32 = 0x171717;
const RAISED: u32 = 0x262626;
const PRESSED: u32 = 0x333333;
const TEXT: u32 = 0xfafafa;
const MUTED: u32 = 0xa1a1a1;
const ACCENT: u32 = 0xd6ff58;
const LINE: u32 = 0xffffff1a;
pub const TOOLBAR: f32 = 52.;
pub const FILTERBAR: f32 = 44.;
pub const HEADER: f32 = TOOLBAR + FILTERBAR;
pub const FILMSTRIP: f32 = 116.;
pub const RATING: u32 = 0xff9f0a;
pub const STATUS: f32 = 28.;
pub const MONO: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else if cfg!(target_os = "windows") {
    "Consolas"
} else {
    "monospace"
};

pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.radius = px(RADIUS);
        theme.radius_lg = px(RADIUS_GROUP);
        theme.font_size = px(BASE);
        let c = &mut theme.colors;
        c.background = rgb(CANVAS).into();
        c.foreground = rgb(TEXT).into();
        c.muted_foreground = rgb(MUTED).into();
        c.border = rgba(LINE).into();
        c.input = rgba(0xffffff26).into();
        c.overlay = rgba(0x00000088).into();
        c.primary = rgb(ACCENT).into();
        c.primary_hover = rgb(0xc6f26b).into();
        c.primary_active = rgb(0xb1dc4d).into();
        c.primary_foreground = c.background;
        c.ring = c.primary;
        c.caret = c.primary;
        c.progress_bar = c.primary;
        c.slider_bar = c.primary;
        c.slider_thumb = c.background;
        c.switch = c.input;
        c.switch_thumb = c.foreground;
        c.selection = rgba(SELECTION_BORDER).into();
        c.danger = rgb(DANGER).into();

        c.popover = rgb(PANEL).into();
        c.popover_foreground = c.foreground;
        c.group_box = rgba(GROUP_FILL).into();
        c.group_box_foreground = c.foreground;
        c.sidebar = c.popover;
        c.sidebar_foreground = c.foreground;
        c.sidebar_border = c.border;
        c.sidebar_accent = rgb(RAISED).into();
        c.sidebar_accent_foreground = c.foreground;
        c.title_bar = c.popover;
        c.title_bar_border = c.border;
        c.status_bar = c.background;
        c.status_bar_border = c.border;

        // Kit resolves ghost, filled and primary buttons from separate tokens.
        c.secondary = c.sidebar_accent;
        c.muted = c.secondary;
        c.secondary_foreground = c.foreground;
        c.secondary_hover = c.group_box;
        c.secondary_active = rgb(PRESSED).into();
        c.button = c.secondary;
        c.button_foreground = c.foreground;
        c.button_hover = c.secondary_active;
        c.button_active = rgba(0xffffff20).into();
        c.button_secondary = c.secondary;
        c.button_secondary_foreground = c.secondary_foreground;
        c.button_secondary_hover = c.secondary_active;
        c.button_secondary_active = c.button_active;
        c.button_primary = c.primary;
        c.button_primary_hover = c.primary_hover;
        c.button_primary_active = c.primary_active;
        c.button_primary_foreground = c.primary_foreground;
        c.accent = c.sidebar_accent;
        c.accent_foreground = c.foreground;
        c.list = c.popover;
        c.list_hover = c.sidebar_accent.opacity(0.5);
        c.list_active = c.sidebar_accent;
        c.list_active_border = c.ring;
        c.list_highlight_foreground = c.primary;
        c.description_list_label_foreground = c.muted_foreground;
        c.table_head = c.secondary;
        c.table_head_foreground = c.foreground;
        c.table_even = c.group_box;
        c.table_hover = c.list_hover;
        c.table_row_border = c.border;
        c.link = c.primary;
        c.link_hover = c.primary_hover;
        c.tab_bar_segmented = c.background;
        c.tab_active = c.secondary_active;
        c.tab_active_foreground = c.foreground;
        c.tab_foreground = c.muted_foreground;
    });
}

// Root sets the window rem from this value. Update on preference changes only,
// never while rendering or in response to a display scale change.
pub fn set_font_percent(cx: &mut App, percent: u16) {
    let size = px(BASE * f32::from(percent.clamp(80, 175)) / 100.);
    if Theme::global(cx).font_size != size {
        Theme::update(cx, |theme| theme.font_size = size);
    }
}

pub fn language(chinese: bool) {
    gpui_kit::component::set_locale(if chinese { "zh-CN" } else { "en" });
}

// Overlays track the active theme, while rating stars, camera marks and
// file labels retain their domain colours.
pub trait PhotoTheme {
    fn over_photo(&self) -> gpui::Hsla;
    fn selection_fill(&self) -> gpui::Hsla;
    fn navigator_fill(&self) -> gpui::Hsla;
}
impl PhotoTheme for Theme {
    fn over_photo(&self) -> gpui::Hsla {
        self.background.opacity(0.90)
    }
    fn selection_fill(&self) -> gpui::Hsla {
        self.primary.opacity(0.16)
    }
    fn navigator_fill(&self) -> gpui::Hsla {
        self.primary.opacity(0.08)
    }
}

pub const COLORS: [(&str, u32); 5] = [
    ("Red", 0xff453a),
    ("Yellow", 0xffd60a),
    ("Green", 0x30d158),
    ("Blue", 0x0a84ff),
    ("Purple", 0xbf5af2),
];
