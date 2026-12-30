//! Decode planning, concrete backend selection, and ordered execution.

pub(crate) mod artifact;
pub(crate) mod dispatcher;
#[cfg(all(test, any(target_os = "macos", windows)))]
mod handoff_test;
pub(crate) mod heif;
pub(crate) mod jpeg;
pub(crate) mod jpeg_transform;
pub(crate) mod raster;
pub(crate) mod raw;
pub(crate) mod system;
pub(crate) mod thumbnail;

pub(crate) mod input;
pub(crate) mod pixels;
mod poster;
mod resize;
