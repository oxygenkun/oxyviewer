//! Selection over trusted, oriented extents. Format adapters must first prove
//! association, transforms, color and editing history. The resulting order
//! bounds decode attempts; it never establishes satisfaction or native detail.
use crate::ImageDimensions;
use std::{fmt, sync::LazyLock};

const MAX_ATTEMPTS: usize = 3;
pub(crate) const LOUPE_EDGE: u32 = 2048;

/// A small rounding difference is expected between camera previews and
/// the logical canvas. Compare products without overflowing or using floats.
pub fn preview_aspect_matches((w, h): (u32, u32), (width, height): (u32, u32)) -> bool {
    let a = u64::from(w) * u64::from(height);
    let b = u64::from(h) * u64::from(width);
    a.min(b) > 0 && a.abs_diff(b) <= a.max(b) / 100
}

#[derive(Clone, Copy)]
enum Purpose {
    // MPF already checked the request's detail requirement. Preserve its
    // tighter half-percent tolerance relative to the primary raster.
    Mpf,
    Thumbnail { target: u32, allow_interim: bool },
    Loupe,
}

#[derive(Clone, Copy)]
pub(crate) struct CandidatePolicy {
    primary: ImageDimensions,
    purpose: Purpose,
}

impl CandidatePolicy {
    pub(crate) fn mpf(primary: ImageDimensions) -> Self {
        Self {
            primary,
            purpose: Purpose::Mpf,
        }
    }

    pub(crate) fn thumbnail(primary: ImageDimensions, target: u32, allow_interim: bool) -> Self {
        Self {
            primary,
            purpose: Purpose::Thumbnail {
                target,
                allow_interim,
            },
        }
    }

    pub(crate) fn loupe(primary: ImageDimensions) -> Self {
        Self {
            primary,
            purpose: Purpose::Loupe,
        }
    }

    pub(crate) fn accepts(self, size: ImageDimensions) -> bool {
        let (w, h) = (size.width, size.height);
        let (width, height) = (self.primary.width, self.primary.height);
        let edge = w.max(h);
        match self.purpose {
            Purpose::Mpf => {
                let reference = u64::from(width) * u64::from(h);
                let candidate = u64::from(height) * u64::from(w);
                return reference > 0 && reference.abs_diff(candidate) <= reference / 200;
            }
            Purpose::Thumbnail {
                target,
                allow_interim,
            } if !allow_interim && edge < target => return false,
            Purpose::Loupe
                if !(crate::delivery::THUMBNAIL_EDGE + 1..=LOUPE_EDGE).contains(&edge) =>
            {
                return false;
            }
            _ => {}
        }
        edge <= width.max(height) && preview_aspect_matches((w, h), (width, height))
    }

    /// Prefer the smallest sufficient representation. If only interim detail
    /// is requested, prefer the largest within budget. Keep equal keys stable.
    pub(crate) fn rank<T>(self, items: &mut Vec<T>, facts: impl Fn(&T) -> (ImageDimensions, u64)) {
        items.retain(|item| self.accepts(facts(item).0));
        items.sort_by_key(|item| {
            let (size, bytes) = facts(item);
            let area = u64::from(size.width) * u64::from(size.height);
            let interim = match self.purpose {
                Purpose::Mpf => false,
                Purpose::Thumbnail { target, .. } => size.width.max(size.height) < target,
                Purpose::Loupe => true,
            };
            (interim, if interim { u64::MAX - area } else { area }, bytes)
        });
        items.truncate(MAX_ATTEMPTS);
    }
}

/// Off by default. Only log format decisions, never paths or image contents.
pub(crate) fn trace(message: fmt::Arguments<'_>) {
    static ENABLED: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("OXY_PREVIEW_TRACE").is_some_and(|v| v == "1"));
    if *ENABLED {
        eprintln!("preview {message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspect_checks_reject_rotation_zero_and_overflow_without_losing_rounding() {
        assert!(preview_aspect_matches((107, 160), (4672, 7008)));
        assert!(!preview_aspect_matches((120, 160), (4672, 7008)));
        assert!(!preview_aspect_matches((1616, 1080), (4672, 7008)));
        assert!(!preview_aspect_matches((0, 0), (0, 0)));
        let m = u32::MAX;
        assert!(preview_aspect_matches((m, m - 1), (m, m)));
        assert!(!CandidatePolicy::mpf((m, m).into()).accepts((m, 1).into()));
    }

    #[test]
    fn rank_after_filtering_and_keep_the_best_bounded_fallbacks() {
        let primary = (4000, 3000).into();
        let rank = |policy: CandidatePolicy| {
            let mut widths = vec![160, 320, 2048, 480, 600, 640, 2560, 8000];
            policy.rank(&mut widths, |&width| ((width, width * 3 / 4).into(), 0));
            widths
        };
        assert_eq!(rank(CandidatePolicy::loupe(primary)), [2048, 640, 600]);
        assert_eq!(
            rank(CandidatePolicy::thumbnail(primary, 1024, false)),
            [2048, 2560]
        );
        assert_eq!(
            rank(CandidatePolicy::thumbnail(primary, 1024, true)),
            [2048, 2560, 640]
        );
        assert!(!CandidatePolicy::loupe((640, 480).into()).accepts((800, 600).into()));
    }
}
