//! HEIF container-specific behavior, independent of decoder selection.

pub(crate) mod geometry;
pub(crate) mod hlg;
pub(crate) mod quirks;
#[cfg(any(target_os = "macos", windows, test))]
pub(crate) mod single;
