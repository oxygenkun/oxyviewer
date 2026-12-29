//! Full predecode policy. The WebView uses the same bounded plan exported by
//! export-contracts. No round trip or lookup of the entire directory is needed.
use oxy_media::types::AssetKind;

pub const DEFAULT_COUNT: usize = 2;
pub const MAX_COUNT: usize = 20;
pub const SKIP: AssetKind = AssetKind::Video;

/// A video or unavailable position consumes its original slot. Hosts resolve
/// offsets in display order, with no wrap, and keep their own page boundaries.
pub fn offsets(ready: bool, backward: bool, count: usize) -> impl Iterator<Item = isize> {
    let end = if ready { count.min(MAX_COUNT) } else { 0 };
    (1..=end as isize).map(move |i| if backward { -i } else { i })
}

/// Original raster projections expose source dimensions without synthesizing
/// a preview. Unknown RAW and TIFF costs must not trigger speculative rendering.
#[derive(Debug, PartialEq, Eq)]
pub enum Admission {
    Skip,
    CachedOnly,
    Full,
}

pub fn admission(
    kind: AssetKind,
    rank: usize,
    size: Option<oxy_media::ImageDimensions>,
    available: usize,
    encoded_capacity: usize,
) -> Admission {
    if kind == SKIP || available < 4 {
        return Admission::Skip;
    }
    // The nearest photo keeps its retained-pixel allowance. Farther JPEGs
    // must also fit the RGB source while BGRA tiles accumulate. Include
    // the compressed input as soon as the caller knows its capacity.
    let max_pixels = if rank > 0 && kind == AssetKind::Jpeg {
        available.saturating_sub(encoded_capacity) / 7
    } else {
        available / 4
    };
    if let Some(size) = size
        && (u64::from(size.width) * u64::from(size.height) > max_pixels as u64
            || (matches!(kind, AssetKind::Jpeg | AssetKind::Png | AssetKind::Webp)
                && size.width.max(size.height) < 4096))
    {
        return Admission::Skip;
    }
    if kind == AssetKind::Heif
        || (size.is_none() && matches!(kind, AssetKind::Raw | AssetKind::Tiff))
    {
        return Admission::CachedOnly;
    }
    Admission::Full
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_excess_cost_before_production_and_preserve_cache_only_paths() {
        let size = Some((4096, 2048).into());
        let bytes = 4096 * 2048 * 4;
        for (kind, hint, free, expected) in [
            (AssetKind::Raw, size, bytes - 1, Admission::Skip),
            (AssetKind::Raw, size, bytes, Admission::Full),
            (AssetKind::Raw, None, bytes, Admission::CachedOnly),
            (AssetKind::Tiff, None, bytes, Admission::CachedOnly),
            (AssetKind::Heif, size, bytes, Admission::CachedOnly),
            (AssetKind::Video, None, bytes, Admission::Skip),
            (AssetKind::Jpeg, None, 0, Admission::Skip),
            (
                AssetKind::Jpeg,
                Some((256, 256).into()),
                bytes,
                Admission::Skip,
            ),
            (AssetKind::Jpeg, size, bytes, Admission::Full),
        ] {
            assert_eq!(admission(kind, 0, hint, free, 0), expected);
        }
    }

    #[test]
    fn distant_jpeg_admission_includes_rgb_tiles_and_encoded_input() {
        let size = Some((4608, 3456).into());
        let free = 98_117_632;
        let encoded = 3_397_566;
        let peak = 4608 * 3456 * 7 + encoded;
        let jpeg = |rank, size, free, bytes| admission(AssetKind::Jpeg, rank, size, free, bytes);
        assert_eq!(jpeg(1, None, free, 0), Admission::Full);
        assert_eq!(jpeg(1, size, free, 0), Admission::Skip);
        assert_eq!(jpeg(1, size, peak - 1, 0), Admission::Full);
        assert_eq!(jpeg(1, size, peak - 1, encoded), Admission::Skip);
        assert_eq!(jpeg(1, size, peak, encoded), Admission::Full);
        assert_eq!(jpeg(1, size, free, usize::MAX), Admission::Skip);
        assert_eq!(jpeg(0, size, free, encoded), Admission::Full);
        assert_eq!(
            admission(AssetKind::Png, 1, size, free, encoded),
            Admission::Full
        );
    }

    #[test]
    fn bounded_display_order_only_after_presentation() {
        for (ready, backward, count, expected) in [
            (false, false, 2, vec![]),
            (false, true, 20, vec![]),
            (true, false, 0, vec![]),
            (true, false, DEFAULT_COUNT, vec![1, 2]),
            (true, true, 3, vec![-1, -2, -3]),
            (true, false, usize::MAX, (1..=20).collect()),
        ] {
            assert_eq!(
                offsets(ready, backward, count).collect::<Vec<_>>(),
                expected
            );
        }
    }
}
