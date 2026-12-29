//! Indexed access to baseline JPEGs with restart-aligned MCU rows.
//! Every eight MCU rows start a new RST0..RST7 cycle, even when a row
//! contains several restart intervals.

mod columns;

use crate::{
    MediaError,
    types::{EncodedDimensions, PreviewContentRect},
};
use std::{borrow::Cow, sync::OnceLock};

const MCU_HEIGHT: u32 = 8;
const STRIP_HEIGHT: u32 = 8 * MCU_HEIGHT;

pub(crate) struct RestartRows {
    header_len: usize,
    height_offset: usize,
    height: u32,
    intervals_per_row: u32,
    interval_width: u32,
    // A malformed or unsupported entropy layout is a cached fallback.
    // Cancellation must leave the index uninitialized for the next viewport.
    offsets: OnceLock<Option<Index>>,
}

#[derive(Debug, PartialEq)]
struct Index {
    strips: Vec<usize>,
    // Optional interval boundaries including the end marker, relative to SOS.
    intervals: Vec<u32>,
}

pub(super) struct Strip<'a> {
    pub header: Cow<'a, [u8]>,
    pub entropy: &'a [u8],
    pub first_row: u32,
}

impl RestartRows {
    /// The caller already verified the single scan with libjpeg. Accept only
    /// the simple interleaved layout, with no vertical chroma interpolation.
    pub(crate) fn parse(header: &[u8], source: EncodedDimensions) -> Option<Self> {
        let size = source.0;
        if header.len() > 1024 * 1024 || size.height <= STRIP_HEIGHT || size.width == 0 {
            return None;
        }
        let mut rest = header.strip_prefix(&[0xff, 0xd8])?;
        let mut frame = None;
        let mut restart = None;
        loop {
            let marker = *rest.strip_prefix(&[0xff])?.first()?;
            let length = usize::from(u16::from_be_bytes(rest.get(2..4)?.try_into().ok()?));
            let body = rest.get(4..2 + length)?;
            match marker {
                0xc0 if frame.is_none() => {
                    if body.len() != 15
                        || body[0] != 8
                        || body[5] != 3
                        || u32::from(u16::from_be_bytes([body[1], body[2]])) != size.height
                        || u32::from(u16::from_be_bytes([body[3], body[4]])) != size.width
                    {
                        return None;
                    }
                    let mcu_width = match [body[7], body[10], body[13]] {
                        [0x11, 0x11, 0x11] => 8,
                        [0x21, 0x11, 0x11] => 16,
                        _ => return None,
                    };
                    frame = Some((header.len() - rest.len() + 5, mcu_width));
                }
                0xdd if restart.is_none() => {
                    restart = Some(u32::from(u16::from_be_bytes(body.try_into().ok()?)));
                }
                0xda if rest.len() == length + 2 => {
                    if !matches!(body, [3, _, _, _, _, _, _, 0, 63, 0]) {
                        return None;
                    }
                    let (height_offset, mcu_width) = frame?;
                    let interval = restart?;
                    let columns = size.width.div_ceil(mcu_width);
                    if interval == 0
                        || !columns.is_multiple_of(interval)
                        || (mcu_width == 8 && interval != columns)
                    {
                        return None;
                    }
                    return Some(Self {
                        header_len: header.len(),
                        height_offset,
                        height: size.height,
                        intervals_per_row: columns / interval,
                        interval_width: interval * mcu_width,
                        offsets: OnceLock::new(),
                    });
                }
                0xc4 | 0xdb | 0xe0..=0xef | 0xfe => {}
                _ => return None,
            }
            rest = rest.get(2 + length..)?;
        }
    }

    fn index(
        &self,
        entropy: &[u8],
        cancelled: &impl Fn() -> bool,
    ) -> Result<Option<Index>, MediaError> {
        let Some(data) = entropy.strip_suffix(&[0xff, 0xd9]) else {
            return Ok(None);
        };
        // The final interval ends with EOI, not a restart marker. Count all
        // markers even when the interval table would exceed its budget.
        let expected = self.height.div_ceil(MCU_HEIGHT) * self.intervals_per_row - 1;
        let intervals_per_strip = (STRIP_HEIGHT / MCU_HEIGHT) * self.intervals_per_row;
        let mut strips = vec![0];
        let mut intervals = Vec::new();
        // Cap the optional table at 1 MiB and never index individual MCUs.
        if self.intervals_per_row > 1
            && self.interval_width >= 64
            && expected + 2 <= 256 * 1024
            && u32::try_from(entropy.len()).is_ok()
        {
            intervals.reserve_exact(expected as usize + 2);
            intervals.push(0);
        }
        let mut count = 0;
        let mut start = 0;
        const CHUNK: usize = 256 * 1024;
        for (block, chunk) in data.chunks(CHUNK).enumerate() {
            if cancelled() {
                return Err(MediaError::Cancelled);
            }
            // Fit and the first page can race to index the same source. Once
            // either publishes, strip() will use that result, even on fallback.
            if self.offsets.get().is_some() {
                return Ok(None);
            }
            for offset in memchr::memchr_iter(0xff, chunk) {
                // The second byte may fall in the next cancellation chunk.
                let code = block * CHUNK + offset + 1;
                let Some(&byte) = data.get(code) else {
                    return Ok(None);
                };
                if byte == 0 {
                    continue; // stuffed 0xff data byte
                }
                let pos = code + 1;
                if count >= expected || byte != 0xd0 + (count % 8) as u8 || pos <= start + 2 {
                    return Ok(None);
                }
                start = pos;
                count += 1;
                if !intervals.is_empty() {
                    intervals.push(pos as u32);
                }
                if count.is_multiple_of(intervals_per_strip) {
                    strips.push(pos);
                }
            }
        }
        if !intervals.is_empty() {
            intervals.push(entropy.len() as u32);
        }
        Ok((count == expected && start < data.len()).then_some(Index { strips, intervals }))
    }

    #[cfg(test)]
    pub(crate) fn indexed_strips(&self) -> Option<usize> {
        self.offsets.get()?.as_ref().map(|index| index.strips.len())
    }

    pub(super) fn strip<'a>(
        &self,
        bytes: &'a [u8],
        y: u32,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Option<Strip<'a>>, MediaError> {
        let Some((header, entropy)) = bytes.split_at_checked(self.header_len) else {
            return Ok(None);
        };
        let strip = y / STRIP_HEIGHT;
        if strip == 0 {
            return Ok(Some(Strip {
                header: Cow::Borrowed(header),
                entropy,
                first_row: 0,
            }));
        }
        let offsets = if let Some(offsets) = self.offsets.get() {
            offsets
        } else {
            // Don't hold an initialization lock across a cancellable scan.
            let index = self.index(entropy, cancelled)?;
            self.offsets.get_or_init(|| index)
        };
        let Some(&offset) = offsets
            .as_ref()
            .and_then(|rows| rows.strips.get(strip as usize))
        else {
            return Ok(None);
        };
        let first_row = strip * STRIP_HEIGHT;
        let Some(entropy) = entropy.get(offset..) else {
            return Ok(None);
        };
        let mut prefix = header.to_vec();
        let remaining = (self.height - first_row) as u16;
        prefix[self.height_offset..self.height_offset + 2]
            .copy_from_slice(&remaining.to_be_bytes());
        Ok(Some(Strip {
            header: Cow::Owned(prefix),
            entropy,
            first_row,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> RestartRows {
        RestartRows {
            header_len: 2,
            height_offset: 0,
            height: 72,
            intervals_per_row: 1,
            interval_width: 8,
            offsets: OnceLock::new(),
        }
    }

    fn sample() -> Vec<u8> {
        let mut input = vec![0, 72];
        for i in 0..8 {
            input.extend_from_slice(&[0xff, 0, 0xff, 0xd0 + i]);
        }
        input.extend_from_slice(&[1, 2, 3, 0xff, 0xd9]);
        input
    }

    // 12 MCUs per row, with a partial right edge and a partial final row.
    const SIZE_422: EncodedDimensions = EncodedDimensions(crate::types::PixelDimensions {
        width: 189,
        height: 137,
    });

    fn header_422(interval: u8) -> Vec<u8> {
        let mut bytes = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
        bytes.extend_from_slice(&[1; 64]);
        bytes.extend_from_slice(&[
            0xff, 0xc0, 0, 17, 8, 0, 137, 0, 189, 3, 1, 0x21, 0, 2, 0x11, 0, 3, 0x11, 0,
        ]);
        // One-bit codes for DC category 8 and AC end-of-block.
        bytes.extend_from_slice(&[0xff, 0xc4, 0, 38]);
        for (table, symbol) in [(0, 8), (0x10, 0)] {
            bytes.extend_from_slice(&[table, 1]);
            bytes.extend_from_slice(&[0; 15]);
            bytes.push(symbol);
        }
        bytes.extend_from_slice(&[0xff, 0xdd, 0, 4, 0, interval]);
        bytes.extend_from_slice(&[0xff, 0xda, 0, 12, 3, 1, 0, 2, 0, 3, 0, 0, 63, 0]);
        bytes
    }

    fn sample_422() -> (RestartRows, Vec<u8>) {
        let mut data = header_422(4);
        let layout = RestartRows::parse(&data, SIZE_422).unwrap();
        for interval in 0..54_u8 {
            if interval != 0 {
                data.extend_from_slice(&[0xff, 0xd0 + (interval - 1) % 8]);
            }
            // Vary both chroma predictors across rows and MCU boundaries.
            // Each block is a zero bit, eight DC bits and a zero EOB bit.
            for mcu in 0..4 {
                let cb = 128 + interval + mcu;
                let mut bits = 0_u64;
                for dc in [128, 127, cb, 255 - cb] {
                    bits = (bits << 10) | (u64::from(dc) << 1);
                }
                data.extend_from_slice(&bits.to_be_bytes()[3..]);
            }
        }
        data.extend_from_slice(&[0xff, 0xd9]);
        (layout, data)
    }

    #[test]
    fn multiple_restarts_per_row_preserve_horizontal_chroma_and_partial_edges() {
        use super::super::{decode_cancellable, decode_region, plan_decode};
        let (layout, data) = sample_422();
        let strip = layout.strip(&data, 131, &|| false).unwrap().unwrap();
        assert_eq!(strip.first_row, 128);
        assert_eq!(layout.indexed_strips(), Some(3));
        let full = decode_cancellable(&data, plan_decode(SIZE_422, u32::MAX), &|| false).unwrap();
        // Single columns expose both phases of chroma interpolation at
        // every block boundary, including the partial MCU at the right edge.
        let columns = (0..SIZE_422.0.width).map(|x| (x, 63, 1, 3));
        for (x, y, width, height) in columns.chain([
            (16, 1, 32, 8),
            (63, 64, 65, 13),
            (64, 101, 16, 36),
            (127, 128, 62, 9),
            (188, 136, 1, 1),
        ]) {
            let rect = crate::types::PreviewContentRect {
                x,
                y,
                width,
                height,
            };
            let region = decode_region(&data, SIZE_422, rect, Some(&layout), &|| false).unwrap();
            assert_eq!(region, full.crop_imm(x, y, width, height));
        }
    }

    #[test]
    fn reduced_halves_preserve_the_join_and_odd_last_row() {
        use super::super::{decode_cancellable, plan_decode, reduced_halves};
        let (layout, data) = sample_422();
        let plan = plan_decode(SIZE_422, 94).single_scan_only();
        let expected = decode_cancellable(&data, plan, &|| false).unwrap();
        assert!(matches!(
            reduced_halves(&data, plan, &layout, &|| true),
            Err(MediaError::Cancelled)
        ));
        let actual = reduced_halves(&data, plan, &layout, &|| false).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(layout.indexed_strips(), Some(3));
        assert!(matches!(
            reduced_halves(&data, plan, &layout, &|| true),
            Err(MediaError::Cancelled)
        ));
    }

    #[test]
    fn interval_window_keeps_chroma_context_and_renumbers_markers() {
        let (layout, bytes) = sample_422();
        let mut strip = layout.strip(&bytes, 64, &|| false).unwrap().unwrap();
        let mut rect = PreviewContentRect {
            x: 66,
            y: 65,
            width: 60,
            height: 70,
        };
        assert!(matches!(
            layout.window(&bytes, &mut strip, rect, SIZE_422, &|| true),
            Err(MediaError::Cancelled)
        ));
        let window = layout
            .window(&bytes, &mut strip, rect, SIZE_422, &|| false)
            .unwrap()
            .unwrap();
        assert_eq!(window.origin, (2, 1));
        assert_eq!(window.size.0, (64, 72).into());
        assert_eq!(window.entropy.len(), 9 * 22);
        for (i, row) in window.entropy.as_chunks::<22>().0.iter().enumerate() {
            assert_eq!(
                row[20..],
                [0xff, if i == 8 { 0xd9 } else { 0xd0 + i as u8 }]
            );
        }
        // One pixel closer needs the preceding interval for interpolation.
        // The two intervals together exceed half the scan, so use the strip.
        rect.x -= 1;
        assert!(
            layout
                .window(&bytes, &mut strip, rect, SIZE_422, &|| false)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn multiple_restarts_require_integral_rows_and_the_complete_marker_sequence() {
        for interval in [0, 5, 13] {
            assert!(RestartRows::parse(&header_422(interval), SIZE_422).is_none());
        }
        for missing in [false, true] {
            let (layout, mut data) = sample_422();
            // Damage the last restart, well after the requested strip.
            let last = data.len() - 2 - 20 - 2;
            if missing {
                data.drain(last..last + 2);
            } else {
                data[last + 1] ^= 1;
            }
            assert!(layout.strip(&data, 64, &|| false).unwrap().is_none());
            assert_eq!(layout.offsets.get(), Some(&None));
        }
    }

    #[test]
    fn index_is_lazy_and_cancelled_build_does_not_poison_later_windows() {
        let mut bytes = sample();
        // Split a stuffed pair between two cancellation chunks.
        bytes.splice(2..2, vec![0; 256 * 1024 - 1]);
        let layout = layout();
        assert_eq!(
            layout
                .strip(&bytes, 63, &|| false)
                .unwrap()
                .unwrap()
                .first_row,
            0
        );
        assert!(layout.offsets.get().is_none());
        let polls = std::cell::Cell::new(0);
        let cancelled = layout.strip(&bytes, 64, &|| {
            polls.set(polls.get() + 1);
            polls.get() == 2
        });
        assert!(matches!(cancelled, Err(MediaError::Cancelled)));
        assert!(layout.offsets.get().is_none());
        let strip = layout.strip(&bytes, 70, &|| false).unwrap().unwrap();
        assert_eq!(&*strip.header, &[0, 8]);
        assert_eq!(strip.entropy, &[1, 2, 3, 0xff, 0xd9]);
        assert_eq!(strip.first_row, 64);
        assert!(
            layout
                .strip(&bytes, 65, &|| panic!("reindexed"))
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn concurrent_first_windows_reuse_the_first_published_index_or_fallback() {
        for valid in [true, false] {
            let mut bytes = sample();
            // The first restart code straddles a cancellation boundary.
            bytes.splice(2..2, vec![0; 3 * 256 * 1024 - 3]);
            if !valid {
                // An incomplete marker immediately before EOI.
                bytes.insert(bytes.len() - 2, 0xff);
            }
            let layout = layout();
            let polls = std::cell::Cell::new(0);
            let strip = layout
                .strip(&bytes, 64, &|| {
                    polls.set(polls.get() + 1);
                    if polls.get() == 2 {
                        // Fit finishes while the first page is still scanning.
                        let fit = layout.strip(&bytes, 70, &|| false).unwrap();
                        assert_eq!(fit.is_some(), valid);
                    }
                    false
                })
                .unwrap();
            assert_eq!(polls.get(), 2);
            assert_eq!(strip.is_some(), valid);
            if let Some(strip) = strip {
                assert_eq!(strip.entropy, &[1, 2, 3, 0xff, 0xd9]);
            }
        }
    }

    #[test]
    fn invalid_restart_order_count_or_end_disables_index_for_this_source() {
        let bytes = sample();
        let mut missing = bytes.clone();
        missing.drain(30..34);
        let mut extra = bytes.clone();
        extra.splice(34..34, [1, 0xff, 0xd0]);
        let mut wrong = bytes.clone();
        wrong[5] = 0xd1;
        for invalid in [missing, extra, wrong, bytes[..bytes.len() - 1].to_vec()] {
            let layout = layout();
            assert!(layout.strip(&invalid, 64, &|| false).unwrap().is_none());
            assert_eq!(layout.offsets.get(), Some(&None));
        }
    }
}
