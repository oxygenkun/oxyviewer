//! Byte-compatible triangle downsampling for libjpeg RGB thumbnails.
//! Preserve the vertical-first f32 accumulation and final rounding used by
//! image::imageops, but keep just one intermediate scanline, without alpha.
use crate::{MediaError, control::CancellationToken};
use image::{DynamicImage, RgbImage};

// Add one column or row's triangle coefficients to a contiguous table.
// Pixel centers are half a sample from the edge. Normalize after clipping.
fn weights(index: u32, source: u32, target: u32, table: &mut Vec<f32>) -> usize {
    let step = source as f32 / target as f32;
    let center = (index as f32 + 0.5) * step;
    let start = (center - step).floor() as u32;
    let end = ((center + step).ceil() as u32).min(source);
    let offset = table.len();
    let mut total = 0.;
    for sample in start..end {
        let distance = (sample as f32 - (center - 0.5)) / step;
        let weight = (1. - distance.abs()).max(0.);
        table.push(weight);
        total += weight;
    }
    for weight in &mut table[offset..] {
        *weight /= total;
    }
    start as usize
}

pub(super) fn resize(
    image: DynamicImage,
    edge: u32,
    cancellation: &CancellationToken,
) -> Result<DynamicImage, MediaError> {
    if edge == 0 {
        return Err(MediaError::InvalidMediaRequest);
    }
    if cancellation.is_cancelled() {
        return Err(MediaError::Cancelled);
    }
    if image.width().max(image.height()) <= edge {
        return Ok(image);
    }
    let DynamicImage::ImageRgb8(rgb) = image else {
        return Ok(image.resize(edge, edge, image::imageops::FilterType::Triangle));
    };
    let (w, h) = rgb.dimensions();
    let ratio = f64::from(edge) / f64::from(w.max(h));
    let scaled = |n| (f64::from(n) * ratio).round().max(1.) as u32;
    let (width, height) = (scaled(w), scaled(h));
    let mut table = Vec::new();
    let columns = (0..width)
        .map(|x| {
            let offset = table.len();
            let start = weights(x, w, width, &mut table);
            (start, offset..table.len())
        })
        .collect::<Vec<_>>();
    let stride = 3 * w as usize;
    let mut row = vec![0_f32; stride];
    let mut vertical = Vec::new();
    let mut out = RgbImage::new(width, height);
    for (y, dst) in out.rows_mut().enumerate() {
        if cancellation.is_cancelled() {
            return Err(MediaError::Cancelled);
        }
        vertical.clear();
        let top = weights(y as u32, h, height, &mut vertical);
        row.fill(0.);
        let rows = rgb.as_raw()[top * stride..].chunks_exact(stride);
        for (pixels, &weight) in rows.zip(&vertical) {
            for (v, &byte) in row.iter_mut().zip(pixels) {
                *v += f32::from(byte) * weight;
            }
        }
        let (line, _) = row.as_chunks::<3>();
        for (pixel, (start, range)) in dst.zip(&columns) {
            let mut sum = [0_f32; 3];
            for (src, &weight) in line[*start..].iter().zip(&table[range.clone()]) {
                for c in 0..3 {
                    sum[c] += src[c] * weight;
                }
            }
            pixel.0 = sum.map(|v| v.round() as u8);
        }
    }
    Ok(DynamicImage::ImageRgb8(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compare(rgb: DynamicImage, edge: u32) {
        let expected = rgb.resize(edge, edge, image::imageops::FilterType::Triangle);
        let actual = resize(rgb, edge, &CancellationToken::default()).unwrap();
        assert_eq!(actual.width(), expected.width());
        assert_eq!(actual.height(), expected.height());
        assert!(actual.as_bytes() == expected.as_bytes());
    }

    #[test]
    fn scanline_triangle_matches_thumbnail_bytes() {
        for (w, h, edge) in [
            (1, 731, 31),
            (659, 1, 19),
            (129, 89, 65),
            (77, 128, 31),
            (37, 37, 37),
            (99, 98, 98),
            (1000, 667, 512),
        ] {
            let mut state = 7_u32;
            let rgb = RgbImage::from_fn(w, h, |_, _| {
                image::Rgb([0; 3].map(|_| {
                    state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                    (state >> 24) as u8
                }))
            });
            compare(DynamicImage::ImageRgb8(rgb), edge);
        }
    }

    #[test]
    fn cancelled_thumbnail_does_not_resample() {
        let token = CancellationToken::default();
        token.cancel();
        assert!(matches!(
            resize(DynamicImage::new_rgb8(128, 64), 32, &token),
            Err(MediaError::Cancelled)
        ));
    }

    #[test]
    #[ignore = "real camera JPEGs in OXY_BENCH_IMAGE_DIR"]
    fn real_jpeg_thumbnail_parity() {
        use crate::{backends::libjpeg, delivery::THUMBNAIL_EDGE, formats::jpeg};
        let mut checked = 0;
        let source = std::env::var_os("OXY_BENCH_IMAGE_DIR").unwrap();
        for entry in std::fs::read_dir(source).unwrap() {
            let path = entry.unwrap().path();
            if !path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("jpg"))
            {
                continue;
            }
            let bytes = std::fs::read(path).unwrap();
            let header = jpeg::probe(
                &mut std::io::Cursor::new(&bytes),
                bytes.len() as u64,
                || false,
            )
            .unwrap();
            let plan = libjpeg::plan_decode(header.encoded_dimensions.unwrap(), THUMBNAIL_EDGE);
            let image =
                libjpeg::decode_scaled(&bytes, plan, &CancellationToken::default()).unwrap();
            compare(
                image,
                THUMBNAIL_EDGE.min(plan.output.0.width.max(plan.output.0.height)),
            );
            checked += 1;
        }
        assert!(checked > 0);
        eprintln!("checked {checked} JPEG thumbnails");
    }
}
