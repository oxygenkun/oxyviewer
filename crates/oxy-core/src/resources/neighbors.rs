//! Full predecode policy. The WebView uses the same bounded plan exported by
//! export-contracts. No round trip or lookup of the entire directory is needed.
use oxy_media::types::AssetKind;

pub const DEFAULT_COUNT: usize = 2;
pub const MAX_COUNT: usize = 20;
pub const SKIP: AssetKind = AssetKind::Video;

/// Host signals affect speculative pixels only. Never lower a user setting
/// or change the budget used to deliver a selected Full.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MemoryPressure {
    #[default]
    Normal,
    Warning,
    Critical,
}

#[derive(Default)]
pub struct NeighborPressure {
    level: MemoryPressure,
    recovering: Option<usize>,
}

impl NeighborPressure {
    pub fn change(&mut self, level: MemoryPressure) {
        if self.level != level {
            self.level = level;
            self.recovering = (level == MemoryPressure::Normal).then_some(0);
        }
    }

    /// Allow one additional slot per new foreground completion. Recovering
    /// neither wakes a producer nor launches a catch-up batch.
    pub fn begin_batch(&mut self) {
        if let Some(count) = self.recovering {
            self.recovering = (count + 1 < MAX_COUNT).then_some(count + 1);
        }
    }

    pub fn allows(&self, rank: usize) -> bool {
        let limit = match self.level {
            MemoryPressure::Normal => self.recovering.unwrap_or(MAX_COUNT).max(1),
            MemoryPressure::Warning | MemoryPressure::Critical => 1,
        };
        rank < limit
    }

    /// Under critical pressure retain at most half the pool for the next
    /// candidate. The selected image still has access to the full budget.
    pub fn speculative_bytes(&self, remaining: usize, budget: usize) -> usize {
        if self.is_critical() {
            remaining.min(budget / 2)
        } else {
            remaining
        }
    }

    pub fn is_critical(&self) -> bool {
        self.level == MemoryPressure::Critical
    }

    /// Current pressure, independent of the gradual recovery of new admissions.
    pub fn level(&self) -> MemoryPressure {
        self.level
    }
}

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
    // The nearest photo keeps its retained-pixel allowance. Every distant
    // decode holds its input alongside the pixels, even when the decoder
    // returns RGBA directly. JPEG also needs RGB while BGRA tiles accumulate.
    let max_pixels = if rank == 0 {
        available / 4
    } else {
        let bytes_per_pixel = if kind == AssetKind::Jpeg { 7 } else { 4 };
        available.saturating_sub(encoded_capacity) / bytes_per_pixel
    };
    if size.is_some_and(|size| !fits(kind, size, max_pixels)) {
        return Admission::Skip;
    }
    if kind == AssetKind::Heif
        || (size.is_none() && matches!(kind, AssetKind::Raw | AssetKind::Tiff))
    {
        return Admission::CachedOnly;
    }
    Admission::Full
}

fn fits(kind: AssetKind, size: oxy_media::ImageDimensions, max_pixels: usize) -> bool {
    let small_original = matches!(kind, AssetKind::Jpeg | AssetKind::Png | AssetKind::Webp)
        && size.width.max(size.height) < 4096;
    !small_original && u64::from(size.width) * u64::from(size.height) <= max_pixels as u64
}

/// After decode the layout is known, including for RAW and TIFF artifacts.
/// Distant RGB conversions keep both allocations until all BGRA tiles exist.
pub fn rgb_tiles_fit(
    kind: AssetKind,
    rank: usize,
    size: oxy_media::ImageDimensions,
    available: usize,
    encoded_capacity: usize,
    rgb_capacity: usize,
) -> bool {
    if rank == 0 {
        return u64::from(size.width) * u64::from(size.height) <= available as u64 / 4;
    }
    let remaining = available
        .saturating_sub(encoded_capacity)
        .saturating_sub(rgb_capacity);
    fits(kind, size, remaining / 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressure_recovers_one_slot_per_completed_selection() {
        use MemoryPressure::{Critical, Normal, Warning};

        let mut policy = NeighborPressure::default();
        assert!(policy.allows(MAX_COUNT - 1));
        policy.change(Warning);
        assert!(policy.allows(0) && !policy.allows(1));
        assert_eq!(policy.level(), Warning);
        assert!(!policy.is_critical());
        policy.change(Critical);
        policy.begin_batch();
        assert!(policy.allows(0) && !policy.allows(1) && policy.is_critical());
        assert_eq!(policy.speculative_bytes(200, 256), 128);
        assert_eq!(policy.speculative_bytes(40, 256), 40);
        policy.change(Normal);
        assert_eq!(policy.level(), Normal);
        assert!(!policy.allows(1));
        assert_eq!(policy.speculative_bytes(200, 256), 200);
        for count in 1..=MAX_COUNT {
            policy.begin_batch();
            policy.change(Normal);
            assert!(policy.allows(count - 1));
            assert!(!policy.allows(count));
        }
        policy.change(Warning);
        assert!(!policy.allows(1));
    }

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
    fn distant_non_jpeg_admission_reserves_the_input_before_decode() {
        let size = Some((4096, 2048).into());
        let smaller = Some((4096, 2047).into());
        let pixels = 4096 * 2048 * 4;
        let encoded = 1_234_567;
        for (kind, accepted) in [
            (AssetKind::Tiff, Admission::Full),
            (AssetKind::Raw, Admission::Full),
            (AssetKind::Heif, Admission::CachedOnly),
            (AssetKind::Png, Admission::Full),
            (AssetKind::Webp, Admission::Full),
        ] {
            let check = |rank, free, input| admission(kind, rank, size, free, input);
            assert_eq!(check(1, pixels, 0), accepted);
            assert_eq!(check(1, pixels + encoded - 1, encoded), Admission::Skip);
            assert_eq!(
                admission(kind, 2, smaller, pixels + encoded - 1, encoded),
                accepted
            );
            assert_eq!(check(1, pixels + encoded, encoded), accepted);
            assert_eq!(check(1, pixels, usize::MAX), Admission::Skip);
            assert_eq!(check(0, pixels, encoded), accepted);
        }
    }

    #[test]
    fn distant_rgb_tiles_use_decoded_capacity_including_padding() {
        let size = (6048, 4024).into();
        let encoded = 26_960_927;
        let rgb = 73_011_456;
        let peak = encoded + rgb + 97_348_608;
        let tiff =
            |rank, size, free, rgb| rgb_tiles_fit(AssetKind::Tiff, rank, size, free, encoded, rgb);
        assert!(tiff(1, size, peak, rgb));
        assert!(!tiff(1, size, peak, rgb + 1));
        assert!(!tiff(1, size, 98_117_632, rgb));
        assert!(tiff(0, size, 98_117_632, rgb));
        assert!(!tiff(1, size, usize::MAX, usize::MAX));
        assert!(!tiff(1, (u32::MAX, u32::MAX).into(), usize::MAX, 0));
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
