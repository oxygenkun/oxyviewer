//! Portable libheif adapter used by preview and tile-session fallbacks.

use image::DynamicImage;
use libheif_rs::{ColorSpace, DecodingOptions, HeifContext, LibHeif, RgbChroma};
use std::path::Path;

use crate::{ImageDimensions, MediaError};

pub fn dimensions(path: &Path) -> Result<ImageDimensions, MediaError> {
    let input = crate::media_input::MediaInput::open(path)?;
    let context = open(path, input.bytes())?;
    let handle = context
        .primary_image_handle()
        .map_err(|error| heif_error(path, error))?;
    Ok(ImageDimensions {
        width: handle.width(),
        height: handle.height(),
    })
}

pub(crate) fn decode_frame(
    path: &Path,
    request: crate::request::MediaRequest,
) -> Result<crate::media_source::DecodedImage, MediaError> {
    let max_size = request.max_size;
    let input = crate::media_input::MediaInput::open(path)?;
    let context = open(path, input.bytes())?;
    let handle = context
        .primary_image_handle()
        .map_err(|error| heif_error(path, error))?;
    let original_longest = handle.width().max(handle.height());
    // Like nomacs, prefer a container thumbnail before decoding the primary
    // image. Use the smallest thumbnail that satisfies the request, or the
    // largest available thumbnail as a fast progressive first stage.
    if max_size <= 2048 {
        let mut ids = Vec::new();
        handle.thumbnail_ids(&mut ids);
        let mut thumbnails = ids
            .into_iter()
            .filter_map(|id| handle.thumbnail(id).ok().map(|thumbnail| (id, thumbnail)))
            .filter(|(id, thumbnail)| {
                let source =
                    crate::types::DisplayDimensions((thumbnail.width(), thumbnail.height()).into());
                let scale = (f64::from(max_size)
                    / f64::from(thumbnail.width().max(thumbnail.height())))
                .min(1.0);
                let output = crate::types::DisplayDimensions(
                    (
                        (f64::from(thumbnail.width()) * scale).round().max(1.0) as u32,
                        (f64::from(thumbnail.height()) * scale).round().max(1.0) as u32,
                    )
                        .into(),
                );
                let facts = crate::media_source::decoded_facts(
                    crate::types::ImageOrigin::EmbeddedPreview,
                    format!("heif-thumbnail-item:{id}"),
                    source,
                    crate::types::DisplayDimensions((handle.width(), handle.height()).into()),
                    output,
                    "libheif",
                );
                request.accepts(&facts)
            })
            .collect::<Vec<_>>();
        thumbnails.sort_by_key(|(_, thumbnail)| thumbnail.width().max(thumbnail.height()));
        let thumbnail = thumbnails
            .iter()
            .find(|(_, thumbnail)| thumbnail.width().max(thumbnail.height()) >= max_size)
            .or_else(|| {
                may_use_undersized_thumbnail(request.allow_interim)
                    .then(|| thumbnails.last())
                    .flatten()
            });
        if let Some((id, thumbnail)) = thumbnail
            && let Ok(image) =
                decode_preview_handle(thumbnail, path, Some(preview_thread_limit(max_size)))
        {
            let output = image.thumbnail(max_size, max_size);
            let facts = crate::media_source::decoded_facts(
                crate::types::ImageOrigin::EmbeddedPreview,
                format!("heif-thumbnail-item:{id}"),
                crate::types::DisplayDimensions((thumbnail.width(), thumbnail.height()).into()),
                crate::types::DisplayDimensions((handle.width(), handle.height()).into()),
                crate::types::DisplayDimensions((output.width(), output.height()).into()),
                "libheif",
            );
            if request.accepts(&facts) {
                return Ok(crate::media_source::DecodedImage {
                    image: output,
                    facts,
                });
            }
        }
    }

    // Decode the primary image to display-oriented 8-bit RGB, then scale in
    // libheif before copying pixels into the cache image. Full-detail requests
    // retain the separate high-bit-depth, color-managed path above.
    // This avoids unpacking and color-converting millions of pixels that will be
    // discarded by the subsequent resize.
    let bit_depth = handle.luma_bits_per_pixel();
    let mut options = decoding_options(Some(preview_thread_limit(max_size)));
    if let Some(ref mut opts) = options
        && bit_depth > 8
    {
        opts.set_convert_hdr_to_8bit(true);
    }
    let image = LibHeif::new()
        .decode(&handle, ColorSpace::Rgb(RgbChroma::Rgb), options)
        .map_err(|error| heif_error(path, error))?;

    let scale = (max_size as f64 / original_longest as f64).min(1.0);
    let target_w = ((handle.width() as f64 * scale).round() as u32).max(1);
    let target_h = ((handle.height() as f64 * scale).round() as u32).max(1);
    let scaled = image
        .scale(target_w, target_h, None)
        .map_err(|error| heif_error(path, error))?;

    let plane = scaled
        .planes()
        .interleaved
        .ok_or_else(|| MediaError::Heif {
            path: path.to_owned(),
            message: "decoded image has no interleaved RGB plane".into(),
        })?;
    let image = image_from_rgb8_plane(plane.data, plane.width, plane.height, plane.stride)?;
    let source = crate::types::DisplayDimensions((handle.width(), handle.height()).into());
    let facts = crate::media_source::decoded_facts(
        crate::types::ImageOrigin::PrimaryImage,
        "primary".into(),
        source,
        source,
        crate::types::DisplayDimensions((image.width(), image.height()).into()),
        "libheif",
    );
    Ok(crate::media_source::DecodedImage { image, facts })
}

const fn may_use_undersized_thumbnail(allow_interim: bool) -> bool {
    allow_interim
}

pub fn decode_full_rgb8(path: &Path) -> Result<DynamicImage, MediaError> {
    let input = crate::media_input::MediaInput::open(path)?;
    let context = open(path, input.bytes())?;
    let handle = context
        .primary_image_handle()
        .map_err(|error| heif_error(path, error))?;
    decode_preview_handle(&handle, path, None)
}

fn decode_preview_handle(
    handle: &libheif_rs::ImageHandle,
    path: &Path,
    thread_limit: Option<u32>,
) -> Result<DynamicImage, MediaError> {
    let bit_depth = handle.luma_bits_per_pixel();
    let mut options = decoding_options(thread_limit);
    if let Some(ref mut opts) = options
        && bit_depth > 8
    {
        opts.set_convert_hdr_to_8bit(true);
    }
    let image = LibHeif::new()
        .decode(handle, ColorSpace::Rgb(RgbChroma::Rgb), options)
        .map_err(|error| heif_error(path, error))?;
    let plane = image.planes().interleaved.ok_or_else(|| MediaError::Heif {
        path: path.to_owned(),
        message: "decoded image has no interleaved RGB plane".into(),
    })?;
    image_from_rgb8_plane(plane.data, plane.width, plane.height, plane.stride)
}

fn image_from_rgb8_plane(
    data: &[u8],
    width: u32,
    height: u32,
    stride: usize,
) -> Result<DynamicImage, MediaError> {
    let pixels = unpack_rgb_8_raw(data, width, height, stride)?;
    let buffer = image::ImageBuffer::<image::Rgb<u8>, Vec<u8>>::from_vec(width, height, pixels)
        .expect("pixel buffer dimensions match image dimensions");
    Ok(DynamicImage::ImageRgb8(buffer))
}

fn open<'a>(path: &Path, bytes: &'a [u8]) -> Result<HeifContext<'a>, MediaError> {
    HeifContext::read_from_bytes(bytes).map_err(|error| heif_error(path, error))
}

fn heif_error(path: &Path, error: impl std::fmt::Display) -> MediaError {
    MediaError::Heif {
        path: path.to_owned(),
        message: error.to_string(),
    }
}

/// Build [`DecodingOptions`] with an optional workload-specific thread limit.
fn decoding_options(thread_limit: Option<u32>) -> Option<DecodingOptions> {
    let mut options = DecodingOptions::new()?;
    let available = std::thread::available_parallelism().map_or(1, |n| n.get() as u32);
    let threads = thread_limit.unwrap_or(available).min(available).max(1);
    options.set_num_codec_threads(threads);
    options.set_num_library_threads(threads);
    Some(options)
}

fn preview_thread_limit(max_size: u32) -> u32 {
    match max_size {
        0..=512 => 1,
        513..=2_048 => 2,
        _ => 4,
    }
}

fn unpack_rgb_8_raw(
    data: &[u8],
    width: u32,
    height: u32,
    stride: usize,
) -> Result<Vec<u8>, MediaError> {
    let row_bytes = width as usize * 3;
    if data.len() < stride * height as usize {
        return Err(MediaError::Color("invalid decoded HEIF RGB stride".into()));
    }
    let mut pixels = Vec::with_capacity(row_bytes * height as usize);
    for row in data.chunks_exact(stride).take(height as usize) {
        pixels.extend_from_slice(&row[..row_bytes]);
    }
    Ok(pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_libheif_meets_security_baseline() {
        let version = LibHeif::new().version();
        assert!(
            version >= [1, 23, 7],
            "linked libheif {version:?} is older than the required 1.23.7"
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_libheif_has_hevc_decoder() {
        let libheif = LibHeif::new();
        let decoders = libheif.decoder_descriptors(16, None);
        assert!(
            decoders.iter().any(|decoder| decoder.id() == "libde265"),
            "enable the libde265 feature in vcpkg, found {decoders:?}"
        );
    }

    #[test]
    fn undersized_thumbnail_fallback_requires_interim_permission() {
        assert!(may_use_undersized_thumbnail(true));
        assert!(!may_use_undersized_thumbnail(false));
    }

    #[test]
    fn preview_thread_limits_keep_grid_decode_lightweight() {
        assert_eq!(preview_thread_limit(512), 1);
        assert_eq!(preview_thread_limit(1_024), 2);
        assert_eq!(preview_thread_limit(4_096), 4);
    }
}
