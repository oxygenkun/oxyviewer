use crate::MediaError;
use std::{os::unix::ffi::OsStrExt, path::Path};

unsafe extern "C" {
    fn oxy_apple_core_image_render_raw_jpeg(
        source_bytes: *const u8,
        source_bytes_len: usize,
        extension: *const u8,
        extension_len: usize,
        destination_path: *const u8,
        destination_path_len: usize,
        max_size: u32,
        quality: u8,
    ) -> i32;
}

// Without a URL Apple can misidentify TIFF-based camera files as ordinary TIFF.
pub(super) fn raw_extension(path: &Path) -> &[u8] {
    if crate::types::AssetKind::from_path(path) == Some(crate::types::AssetKind::Raw) {
        path.extension().unwrap_or_default().as_bytes()
    } else {
        &[]
    }
}

pub fn render_raw_jpeg(
    source: &Path,
    destination: &Path,
    max_size: Option<u32>,
    quality: u8,
) -> Result<(), MediaError> {
    let input = crate::media_input::MediaInput::open(source)?;
    let extension = raw_extension(source);
    let source = input.bytes();
    let destination = destination.as_os_str().as_bytes();
    let status = unsafe {
        oxy_apple_core_image_render_raw_jpeg(
            source.as_ptr(),
            source.len(),
            extension.as_ptr(),
            extension.len(),
            destination.as_ptr(),
            destination.len(),
            max_size.unwrap_or(0),
            quality,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(MediaError::NativeDecode {
            backend: "Apple Core Image RAW",
            message: format!("render failed at native stage {status}"),
        })
    }
}
