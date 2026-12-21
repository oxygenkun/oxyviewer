//! Cheap discovery hints only. An explicitly selected file can have an
//! unknown suffix. Its bytes, never its name, drive container detection.
use std::path::Path;

pub const VIDEO_EXTENSIONS: &[&str] = &[
    "3g2", "3gp", "3gpp", "asf", "av1", "avc", "avi", "divx", "dv", "f4v", "flv", "h264", "h265",
    "hevc", "ivf", "m1v", "m2t", "m2ts", "m2v", "m4v", "mj2", "mjpeg", "mjpg", "mkv", "mov", "mp4",
    "mp4v", "mpe", "mpeg", "mpg", "mts", "mxf", "ogm", "ogv", "qt", "rm", "rmvb", "ts", "vob",
    "webm", "wmv", "y4m",
];

pub fn is_video_candidate(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        VIDEO_EXTENSIONS
            .iter()
            .any(|candidate| extension.eq_ignore_ascii_case(candidate))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_hints_classify_only_video_candidates() {
        assert!(VIDEO_EXTENSIONS.windows(2).all(|pair| pair[0] < pair[1]));
        for ext in VIDEO_EXTENSIONS {
            assert_eq!(
                crate::types::AssetKind::from_extension(ext),
                Some(crate::types::AssetKind::Video)
            );
            assert!(is_video_candidate(Path::new(&format!(
                "a.{}",
                ext.to_uppercase()
            ))));
        }
        for name in [
            "movie.mkv.jpg",
            "clip.m3u8",
            "x.xmp",
            "cover.heif",
            "unknown",
        ] {
            assert!(!is_video_candidate(Path::new(name)));
        }
    }
}
