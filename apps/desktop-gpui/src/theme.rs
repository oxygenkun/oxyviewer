//! Mirrors the desktop foundation. Opaque material fallback keeps the canvas neutral.
pub const CANVAS: u32 = 0x1c1c1e;
pub const PANEL: u32 = 0x2c2c2e;
pub const RAISED: u32 = 0x3a3a3c;
pub const SELECTED: u32 = 0x49494e;
pub const TEXT: u32 = 0xf2f2f7;
pub const MUTED: u32 = 0xaaaab0;
pub const ACCENT: u32 = 0xd6ff58;
pub const LINE: u32 = 0xffffff1a;
pub const HOVER: u32 = 0xffffff14;
pub const TOOLBAR: f32 = 52.;
pub const STATUS: f32 = 28.;
pub const MONO: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else if cfg!(target_os = "windows") {
    "Consolas"
} else {
    "monospace"
};
