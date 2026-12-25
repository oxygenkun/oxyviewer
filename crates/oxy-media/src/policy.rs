use crate::types::{AssetKind, RenderLevel};

pub(crate) const RAW_PREVIEW: &str = "raw-native-v16-camera-color";
#[cfg(target_os = "macos")]
pub(crate) const RAW_FULL: &str = "raw-native-full-v21-core-image-color";
#[cfg(not(target_os = "macos"))]
pub(crate) const RAW_FULL: &str = "raw-native-full-v21-camera-color";
pub(crate) const RAW_THUMBNAIL: &str = "raw-thumbnail-v5-camera-color";
pub(crate) const LARGEST_EMBEDDED_JPEG_TARGET: &str = "raw-largest-embedded-jpeg-v5-camera-color";
pub(crate) const HEIF_PREVIEW: &str = "heif-native-preview-v16-native-quality";
pub(crate) const HEIF_FULL: &str = "heif-source-jpeg-v3-primary";
pub(crate) const HEIF_THUMBNAIL: &str = "heif-native-thumbnail-v15-sidebar-color";
pub(crate) const SYSTEM_PREVIEW: &str = "system-preview-v5-tiff-rgb";
pub(crate) const COMPATIBLE_THUMBNAIL: &str = "compatible-thumbnail-v2-camera-color";
pub(crate) const VIDEO_POSTER: &str = "video-default-track-start-display-v1-512";
const ORIGINAL: &str = "original-v1-facts-v1";
pub(crate) const JPEG_THUMBNAIL: &str = "jpeg-thumbnail-v2-camera-color";
pub(crate) const RASTER_THUMBNAIL: &str = "raster-thumbnail-v1-bounded-png-facts-v1";

/// A generic display request can reuse any rendition, including a thumbnail
/// derived from a full decode. Require the current color policy throughout
/// those families, preserving unrelated targets such as the Canon PQ grid.
pub(crate) fn current_camera_color(target: &str) -> bool {
    // Strip backend, size or retry generation without accepting partial versions.
    let revision = target.split_once(':').map_or(target, |(name, _)| name);
    let expected = match revision.split_once("-v") {
        Some(("raw-native", _)) => RAW_PREVIEW,
        Some(("raw-native-full", _)) => RAW_FULL,
        Some(("raw-thumbnail", _)) => RAW_THUMBNAIL,
        Some(("raw-largest-embedded-jpeg", _)) => LARGEST_EMBEDDED_JPEG_TARGET,
        Some(("jpeg-thumbnail", _)) => JPEG_THUMBNAIL,
        Some(("compatible-thumbnail", _)) => COMPATIBLE_THUMBNAIL,
        _ => return true,
    };
    revision == expected
}

/// The same policy identity is used by cache keys and persisted projections.
/// Changing media behavior therefore cannot leave a ready projection pointing
/// at an artifact produced by an older policy.
pub const fn preview_policy_revision(kind: AssetKind, level: RenderLevel) -> &'static str {
    match (kind, level) {
        (AssetKind::Video, _) => VIDEO_POSTER,
        (AssetKind::Raw, RenderLevel::Full) => RAW_FULL,
        (AssetKind::Raw, RenderLevel::Thumbnail) => RAW_THUMBNAIL,
        (AssetKind::Raw, _) => RAW_PREVIEW,
        (AssetKind::Heif, RenderLevel::Full) => HEIF_FULL,
        (AssetKind::Heif, RenderLevel::Thumbnail) => HEIF_THUMBNAIL,
        (AssetKind::Heif, _) => HEIF_PREVIEW,
        (AssetKind::Tiff, _) => SYSTEM_PREVIEW,
        (AssetKind::Jpeg, RenderLevel::Thumbnail | RenderLevel::Preview) => JPEG_THUMBNAIL,
        (AssetKind::Png | AssetKind::Webp, RenderLevel::Thumbnail | RenderLevel::Preview) => {
            RASTER_THUMBNAIL
        }
        (AssetKind::Jpeg | AssetKind::Png | AssetKind::Webp, _) => ORIGINAL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projection_and_artifact_policies_share_one_source() {
        assert_eq!(
            preview_policy_revision(AssetKind::Raw, RenderLevel::Thumbnail),
            RAW_THUMBNAIL
        );
        for level in [RenderLevel::Thumbnail, RenderLevel::Preview] {
            assert_eq!(
                preview_policy_revision(AssetKind::Jpeg, level),
                JPEG_THUMBNAIL
            );
        }
        assert_eq!(
            preview_policy_revision(AssetKind::Jpeg, RenderLevel::Full),
            ORIGINAL
        );
        assert_eq!(
            preview_policy_revision(AssetKind::Raw, RenderLevel::Preview),
            RAW_PREVIEW
        );
        assert_eq!(
            preview_policy_revision(AssetKind::Raw, RenderLevel::Full),
            RAW_FULL
        );
        assert_eq!(
            preview_policy_revision(AssetKind::Heif, RenderLevel::Preview),
            HEIF_PREVIEW
        );
        assert_eq!(
            preview_policy_revision(AssetKind::Heif, RenderLevel::Full),
            HEIF_FULL
        );
        assert_eq!(
            preview_policy_revision(AssetKind::Tiff, RenderLevel::Full),
            SYSTEM_PREVIEW
        );
    }
}
