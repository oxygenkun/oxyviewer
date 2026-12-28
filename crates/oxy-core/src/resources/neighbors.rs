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

#[cfg(test)]
mod tests {
    use super::*;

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
