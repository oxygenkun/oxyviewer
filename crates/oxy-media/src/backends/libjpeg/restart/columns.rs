//! Reframe independent 4:2:2 restart intervals as a narrower JPEG scan.
//! Only the frame dimensions and restart numbers change. The selected
//! compressed samples are copied verbatim, including their stuffed bytes.

use super::{EncodedDimensions, MCU_HEIGHT, MediaError, PreviewContentRect, RestartRows, Strip};

const MAX_ENTROPY: usize = 8 * 1024 * 1024;

pub(in crate::backends::libjpeg) struct Window {
    pub entropy: Vec<u8>,
    pub size: EncodedDimensions,
    pub origin: (u32, u32),
}

impl RestartRows {
    pub(in crate::backends::libjpeg) fn window(
        &self,
        bytes: &[u8],
        strip: &mut Strip<'_>,
        rect: PreviewContentRect,
        source: EncodedDimensions,
        cancelled: &impl Fn() -> bool,
    ) -> Result<Option<Window>, MediaError> {
        // Reuse the validated strip index. A first request at the top
        // of the image should still avoid scanning the entire input.
        let Some(index) = self.offsets.get().and_then(Option::as_ref) else {
            return Ok(None);
        };
        let offsets = &index.intervals;
        if offsets.is_empty() {
            return Ok(None);
        }
        let step = self.interval_width;
        // Keep one complete neighboring chroma sample on each side.
        let left = rect.x.saturating_sub(2) / step;
        let right = (rect.x + rect.width + 2).min(source.0.width).div_ceil(step);
        let stride = self.intervals_per_row;
        if (right - left) * 2 > stride {
            return Ok(None);
        }
        let top = rect.y / MCU_HEIGHT;
        let bottom = (rect.y + rect.height).div_ceil(MCU_HEIGHT);
        let rows = (top..bottom)
            .map(|row| (row * stride + left) as usize..(row * stride + right) as usize);
        let mut size = 0;
        for row in rows.clone() {
            let length = (offsets[row.end] - offsets[row.start]) as usize;
            if length > MAX_ENTROPY - size {
                return Ok(None);
            }
            size += length;
        }
        let scan = &bytes[self.header_len..];
        let mut entropy = Vec::with_capacity(size);
        let mut number = 0;
        for row in rows {
            if cancelled() {
                return Err(MediaError::Cancelled);
            }
            let start = offsets[row.start] as usize;
            let end = offsets[row.end] as usize;
            let base = entropy.len();
            entropy.extend_from_slice(&scan[start..end]);
            for interval in row {
                let marker = base + (offsets[interval + 1] as usize - start) - 1;
                entropy[marker] = 0xd0 + number;
                number = (number + 1) % 8;
            }
        }
        entropy[size - 1] = 0xd9;

        let x = left * step;
        let y = top * MCU_HEIGHT;
        let width = (right * step).min(source.0.width) - x;
        let height = (bottom * MCU_HEIGHT).min(source.0.height) - y;
        let header = strip.header.to_mut();
        let pos = self.height_offset;
        header[pos..pos + 2].copy_from_slice(&(height as u16).to_be_bytes());
        header[pos + 2..pos + 4].copy_from_slice(&(width as u16).to_be_bytes());
        Ok(Some(Window {
            entropy,
            size: EncodedDimensions((width, height).into()),
            origin: (rect.x - x, rect.y - y),
        }))
    }
}
