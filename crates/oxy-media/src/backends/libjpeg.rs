//! IDCT reduction using the same pinned libjpeg backend as coefficient stitching.
use crate::control::CancellationToken;
use crate::{MediaError, media_source::PixelDimensions};
use image::{DynamicImage, RgbImage};
use std::ffi::{c_char, c_int, c_ulong, c_void};

mod restart;
pub(crate) use restart::RestartRows;

unsafe extern "C" {
    fn oxy_libjpeg_decode_scaled(
        input: *const u8,
        length: c_ulong,
        entropy: *const u8,
        entropy_length: usize,
        output: *mut u8,
        capacity: usize,
        expected_width: u32,
        expected_height: u32,
        denominator: u32,
        coefficient_limit: u64,
        coefficient_bytes: *mut u64,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        context: *mut c_void,
        cancelled: extern "C" fn(*mut c_void) -> c_int,
        message: *mut c_char,
        message_size: usize,
    ) -> c_int;
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct DecodePlan {
    source: crate::types::EncodedDimensions,
    denominator: u32,
    coefficient_limit: u64,
    origin: (u32, u32),
    pub output: crate::types::EncodedDimensions,
}

impl DecodePlan {
    /// Only admit inputs that libjpeg can stream without a full coefficient buffer.
    /// The native decoder verifies this against the first scan before allocation.
    pub(crate) fn single_scan_only(self) -> Self {
        self.with_coefficient_limit(0)
    }

    /// Recheck the reservation against the actual header at decode time.
    pub(crate) fn with_coefficient_limit(self, coefficient_limit: u64) -> Self {
        Self {
            coefficient_limit,
            ..self
        }
    }
}

pub(crate) fn plan_decode(
    encoded_dimensions: crate::types::EncodedDimensions,
    target_edge: u32,
) -> DecodePlan {
    let dimensions = encoded_dimensions.0;
    let mut denominator = 1;
    while denominator < 8
        && dimensions.width.max(dimensions.height) / (denominator * 2) >= target_edge.max(1)
    {
        denominator *= 2;
    }
    DecodePlan {
        source: encoded_dimensions,
        denominator,
        coefficient_limit: u64::MAX,
        origin: (0, 0),
        output: crate::types::EncodedDimensions(PixelDimensions {
            width: dimensions.width.div_ceil(denominator),
            height: dimensions.height.div_ceil(denominator),
        }),
    }
}

extern "C" fn cancelled<F: Fn() -> bool>(context: *mut c_void) -> c_int {
    // SAFETY: decode_cancellable borrows this exact F throughout the synchronous
    // call. A panicking poll must stop the decoder without unwinding through C.
    let poll = unsafe { &*context.cast::<F>() };
    i32::from(std::panic::catch_unwind(std::panic::AssertUnwindSafe(poll)).unwrap_or(true))
}

pub(crate) fn decode_scaled(
    bytes: &[u8],
    plan: DecodePlan,
    cancellation: &CancellationToken,
) -> Result<DynamicImage, MediaError> {
    decode_cancellable(bytes, plan, &|| cancellation.is_cancelled())
}

pub(crate) fn decode_cancellable<F: Fn() -> bool>(
    bytes: &[u8],
    plan: DecodePlan,
    cancellation: &F,
) -> Result<DynamicImage, MediaError> {
    decode_image(bytes, &[], plan, cancellation)
}

fn decode_image(
    bytes: &[u8],
    entropy: &[u8],
    plan: DecodePlan,
    cancellation: &impl Fn() -> bool,
) -> Result<DynamicImage, MediaError> {
    let scaled = plan.output.0;
    let capacity = u64::from(scaled.width)
        .checked_mul(u64::from(scaled.height))
        .and_then(|pixels| pixels.checked_mul(3))
        .and_then(|bytes| usize::try_from(bytes).ok())
        .ok_or_else(|| MediaError::CacheArtifact("scaled JPEG size overflow".into()))?;
    let mut output = vec![0; capacity];
    decode_into(bytes, entropy, plan, Some(&mut output), cancellation)?;
    RgbImage::from_raw(scaled.width, scaled.height, output)
        .map(DynamicImage::ImageRgb8)
        .ok_or_else(|| MediaError::CacheArtifact("invalid scaled JPEG output".into()))
}

/// Decode disjoint MCU rows into a single reserved RGB buffer. The second
/// decoder starts on a full restart cycle. Neither half needs vertical
/// chroma context in the supported 4:4:4 and 4:2:2 layouts.
pub(crate) fn reduced_halves(
    bytes: &[u8],
    plan: DecodePlan,
    rows: &RestartRows,
    cancelled: &(impl Fn() -> bool + Sync),
) -> Result<DynamicImage, MediaError> {
    let height = plan.source.0.height;
    if plan.denominator != 2 || height < 128 {
        return decode_cancellable(bytes, plan, cancelled);
    }
    let Some(strip) = rows.strip(bytes, height / 2, cancelled)? else {
        return decode_cancellable(bytes, plan, cancelled);
    };
    if cancelled() {
        return Err(MediaError::Cancelled);
    }
    let mut upper = plan;
    upper.output.0.height = strip.first_row / 2;
    let mut lower = plan;
    lower.source.0.height -= strip.first_row;
    lower.output.0.height -= upper.output.0.height;
    let size = plan.output.0;
    let mut image = RgbImage::new(size.width, size.height);
    let cut = (upper.output.0.height * size.width * 3) as usize;
    let split = std::thread::scope(|scope| {
        let (top, bottom) = image.as_mut().split_at_mut(cut);
        let Ok(first) = std::thread::Builder::new()
            .name("preview-decode".into())
            .spawn_scoped(scope, || {
                decode_into(bytes, &[], upper, Some(top), cancelled)
            })
        else {
            return Ok::<_, MediaError>(false);
        };
        let second = decode_into(&strip.header, strip.entropy, lower, Some(bottom), cancelled);
        first
            .join()
            .map_err(|_| MediaError::CacheArtifact("JPEG decoder failed".into()))??;
        second?;
        Ok(true)
    })?;
    if !split {
        decode_into(bytes, &[], plan, Some(image.as_mut()), cancelled)?;
    }
    Ok(DynamicImage::ImageRgb8(image))
}

/// Validate the scan layout without decoding any entropy data.
pub(crate) fn check_single_scan(
    bytes: &[u8],
    source: crate::types::EncodedDimensions,
) -> Result<(), MediaError> {
    let plan = plan_decode(source, u32::MAX).single_scan_only();
    decode_into(bytes, &[], plan, None, &|| false).map(|_| ())
}

/// Read through the first scan header, without starting decompression.
pub(crate) fn coefficient_bytes(
    bytes: &[u8],
    source: crate::types::EncodedDimensions,
    cancellation: &CancellationToken,
) -> Result<u64, MediaError> {
    decode_into(bytes, &[], plan_decode(source, u32::MAX), None, &|| {
        cancellation.is_cancelled()
    })
}

/// The caller validates the requested pixel count before allocating this window.
pub(crate) fn decode_region(
    bytes: &[u8],
    source: crate::types::EncodedDimensions,
    rect: crate::types::PreviewContentRect,
    restarts: Option<&RestartRows>,
    cancellation: &impl Fn() -> bool,
) -> Result<DynamicImage, MediaError> {
    let mut plan = DecodePlan {
        source,
        denominator: 1,
        coefficient_limit: 0,
        origin: (rect.x, rect.y),
        output: crate::types::EncodedDimensions((rect.width, rect.height).into()),
    };
    if let Some(restarts) = restarts
        && let Some(mut strip) = restarts.strip(bytes, rect.y, cancellation)?
    {
        if let Some(window) = restarts.window(bytes, &mut strip, rect, source, cancellation)? {
            plan.source = window.size;
            plan.origin = window.origin;
            return decode_image(&strip.header, &window.entropy, plan, cancellation);
        }
        plan.source.0.height -= strip.first_row;
        plan.origin.1 -= strip.first_row;
        return decode_image(&strip.header, strip.entropy, plan, cancellation);
    }
    decode_cancellable(bytes, plan, cancellation)
}

fn decode_into<F: Fn() -> bool>(
    bytes: &[u8],
    entropy: &[u8],
    plan: DecodePlan,
    output: Option<&mut [u8]>,
    cancellation: &F,
) -> Result<u64, MediaError> {
    let length = c_ulong::try_from(bytes.len())
        .map_err(|_| MediaError::CacheArtifact("JPEG input too large".into()))?;
    let (buffer, capacity) = output.map_or((std::ptr::null_mut(), 0), |pixels| {
        (pixels.as_mut_ptr(), pixels.len())
    });
    let mut message = [0_u8; 256];
    let mut coefficient_bytes = 0;
    // SAFETY: buffers and poll outlive the call; C bounds-checks output before
    // writing. Callbacks cannot unwind; libjpeg longjmps remain inside C.
    let status = unsafe {
        oxy_libjpeg_decode_scaled(
            bytes.as_ptr(),
            length,
            entropy.as_ptr(),
            entropy.len(),
            buffer,
            capacity,
            plan.source.0.width,
            plan.source.0.height,
            plan.denominator,
            plan.coefficient_limit,
            &mut coefficient_bytes,
            plan.origin.0,
            plan.origin.1,
            plan.output.0.width,
            plan.output.0.height,
            std::ptr::from_ref(cancellation).cast_mut().cast(),
            cancelled::<F>,
            message.as_mut_ptr().cast(),
            message.len(),
        )
    };
    match status {
        0 => Ok(coefficient_bytes),
        2 => Err(MediaError::Cancelled),
        _ => Err(MediaError::CacheArtifact(format!(
            "JPEG reduction: {}",
            String::from_utf8_lossy(&message).trim_end_matches('\0')
        ))),
    }
}

pub(crate) mod stitch;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caller_target_controls_idct_plan_and_matches_decoded_dimensions() {
        let source = PixelDimensions {
            width: 1601,
            height: 1001,
        };
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode_image(&DynamicImage::new_rgb8(source.width, source.height))
            .unwrap();
        for (target, denominator) in [(1600, 1), (800, 2), (512, 2), (200, 8)] {
            let plan = plan_decode(crate::types::EncodedDimensions(source), target);
            assert_eq!(plan.denominator, denominator);
            let decoded = decode_scaled(&bytes, plan, &CancellationToken::default()).unwrap();
            assert_eq!(
                (decoded.width(), decoded.height()),
                (plan.output.0.width, plan.output.0.height)
            );
        }
    }

    #[test]
    fn streaming_decode_rejects_multiscan_headers_before_decompression() {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode_image(&DynamicImage::new_rgb8(64, 32))
            .unwrap();
        let plan =
            plan_decode(crate::types::EncodedDimensions((64, 32).into()), 16).single_scan_only();
        let cancel = CancellationToken::default();
        let image = decode_scaled(&bytes, plan, &cancel).unwrap();
        assert_eq!((image.width(), image.height()), (16, 8));

        // No entropy data is needed to identify either kind of multi-scan JPEG.
        let sof = bytes.windows(2).position(|m| m == [0xff, 0xc0]).unwrap();
        let sos = bytes.windows(2).position(|m| m == [0xff, 0xda]).unwrap();
        let mut progressive = bytes[..sos + 14].to_vec();
        progressive[sof + 1] = 0xc2;
        progressive[sos + 12] = 0;
        let mut sequential = bytes[..sos + 2].to_vec();
        sequential.extend_from_slice(&[0, 8, 1, 1, 0, 0, 63, 0]);
        for header in [progressive, sequential] {
            let err = decode_scaled(&header, plan, &cancel).unwrap_err();
            assert!(err.to_string().contains("Multiple JPEG scans"), "{err}");
        }
    }

    #[test]
    fn source_mismatch_rejects_a_stale_decode_plan() {
        let mut bytes = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode_image(&DynamicImage::new_rgb8(32, 24))
            .unwrap();
        let plan = plan_decode(
            crate::types::EncodedDimensions(PixelDimensions {
                width: 64,
                height: 48,
            }),
            16,
        );
        assert!(decode_scaled(&bytes, plan, &CancellationToken::default()).is_err());
    }
}
