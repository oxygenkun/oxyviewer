//! Rank the bounded set of camera renderings in directory order.

#[derive(Clone, Copy, Default)]
#[repr(C)]
pub(crate) struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub jpeg: bool,
    pub jpeg_xl: bool,
}

pub(crate) fn select(
    candidates: &[Thumbnail],
    target: u32,
    jpeg_only: bool,
    sigma_crop: Option<(u32, u32)>,
) -> Option<usize> {
    let entries = candidates.iter().enumerate();
    if jpeg_only {
        // Keep the first entry on ties, even for unresolved JPEG dimensions.
        return entries
            .filter(|(_, t)| t.jpeg && t.width.max(t.height) >= target)
            .min_by_key(|(_, t)| std::cmp::Reverse(u64::from(t.width) * u64::from(t.height)))
            .map(|(index, _)| index);
    }
    // Smallest sufficient image, otherwise the largest available.
    let (index, chosen) = entries
        .filter(|(_, t)| !t.jpeg_xl && t.width.max(t.height) > 0)
        .min_by_key(|(_, t)| {
            let size = t.width.max(t.height);
            (size < target, size.abs_diff(target))
        })?;
    if let Some((width, height)) = sigma_crop
        && chosen.jpeg
        && (chosen.width, chosen.height) == (640, 480)
        && width > 640
        && height > 480
        && (149 * u64::from(height)..=151 * u64::from(height)).contains(&(100 * u64::from(width)))
    {
        // Sigma fp / fp L letterbox a 3:2 frame in the icon. LibRaw rounds
        // an odd Bayer top offset up one row, reducing crop height by one.
        if let Some(full) = candidates.iter().position(|t| {
            t.jpeg && t.width == width && matches!(t.height.checked_sub(height), Some(0 | 1))
        }) {
            return Some(full);
        }
    }
    Some(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(width: u32, height: u32) -> Thumbnail {
        Thumbnail {
            width,
            height,
            jpeg: true,
            jpeg_xl: false,
        }
    }

    #[test]
    fn selects_by_edge_or_jpeg_area_and_preserves_directory_order() {
        let candidates = [
            Thumbnail {
                jpeg_xl: true,
                width: 512,
                ..Default::default()
            },
            Thumbnail {
                width: 600,
                height: 400,
                ..Default::default()
            },
            jpeg(400, 600),
            jpeg(1200, 400),
            jpeg(800, 800),
            jpeg(800, 800),
        ];
        assert_eq!(select(&candidates, 512, false, None), Some(1));
        assert_eq!(select(&candidates, 4096, false, None), Some(3));
        assert_eq!(select(&candidates, 0, true, None), Some(4));
        assert_eq!(select(&candidates, 1024, true, None), Some(3));
        assert_eq!(select(&candidates, 4096, true, None), None);
        assert_eq!(select(&candidates[..1], 512, false, None), None);
    }

    #[test]
    fn only_verified_sigma_crops_can_replace_the_letterboxed_icon() {
        let candidates = [jpeg(640, 480), jpeg(6000, 4000)];
        for crop in [
            None,
            Some((6000, 3998)),
            Some((6001, 4000)),
            Some((6000, 4001)),
        ] {
            assert_eq!(select(&candidates, 512, false, crop), Some(0));
        }
        for height in [3999, 4000] {
            assert_eq!(
                select(&candidates, 512, false, Some((6000, height))),
                Some(1)
            );
        }
        assert_eq!(
            select(
                &[jpeg(640, 480), jpeg(6400, 4800)],
                512,
                false,
                Some((6400, 4800))
            ),
            Some(0)
        );
    }
}
