//! Inspect every native pixel without building another oversized reference.
//! Each page uses the same tiles as the viewer and its own GPU seam check.
use super::{NativePatch, drawable, readback};
use crate::loupe::region::{EDGE, Region};
use image::{Rgb, RgbImage};
use oxy_media::LargeJpeg;
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub(super) fn verify(
    source: &LargeJpeg,
    path: &Path,
    start: Instant,
    result: &mut Value,
) -> Result<(u32, u32), String> {
    let (width, height) = source.dimensions();
    let mut bins = [[0u64; 4]; 32 * 32];
    let mut count = 0;
    let mut page_ms = Vec::new();
    let mut checks = Duration::ZERO;
    for y in (0..height).step_by(EDGE as usize) {
        for x in (0..width).step_by(EDGE as usize) {
            let area = Region {
                x,
                y,
                w: EDGE.min(width - x),
                h: EDGE.min(height - y),
            };
            let page_start = Instant::now();
            let pixels = source
                .native_region(x, y, area.w, area.h, || false)
                .map_err(|e| e.to_string())?;
            let mut tiles = area.tiles(&pixels, area.parts(), || false)?;
            if page_ms.is_empty() {
                result["firstPageMs"] = json!(start.elapsed().as_secs_f64() * 1000.);
            }
            count += tiles.len();
            // Exclude source development and test readback. This is the
            // time to decode and prepare the actual upload tiles per region.
            page_ms.push(page_start.elapsed().as_secs_f64() * 1000.);
            let verify_start = Instant::now();
            // Only readback needs the entire upright RGBA frame. Reuse the
            // decoded page after timing the viewer's actual upload preparation.
            let pixels = pixels.into_rgba(|| false).map_err(|e| e.to_string())?;
            let mut seen = vec![false; (area.w * area.h) as usize];
            for tile in &mut tiles {
                let bytes = tile.image.as_bytes(0).ok_or("Missing native tile")?;
                tile.x = tile.x.checked_sub(x).ok_or("Invalid tile x")?;
                tile.y = tile.y.checked_sub(y).ok_or("Invalid tile y")?;
                if tile.w == 0
                    || tile.h == 0
                    || tile.x.saturating_add(tile.w) > area.w
                    || tile.y.saturating_add(tile.h) > area.h
                    || bytes.len() != (tile.w * tile.h * 4) as usize
                {
                    return Err("Invalid page tile extent".into());
                }
                for (i, bgra) in bytes.as_chunks::<4>().0.iter().enumerate() {
                    let u = tile.x + i as u32 % tile.w;
                    let v = tile.y + i as u32 / tile.w;
                    let index = (v * area.w + u) as usize;
                    if std::mem::replace(&mut seen[index], true)
                        || bgra[3] != 255
                        || pixels.get_pixel(u, v).0 != [bgra[2], bgra[1], bgra[0], 255]
                    {
                        return Err(format!("Invalid native pixel at {},{}", x + u, y + v));
                    }
                    let bin = ((y + v) * 32 / height) * 32 + (x + u) * 32 / width;
                    let sum = &mut bins[bin as usize];
                    for c in 0..3 {
                        sum[c] += u64::from(bgra[2 - c]);
                    }
                    sum[3] += 1;
                }
            }
            if seen.contains(&false) {
                return Err("Page coverage gap".into());
            }
            let center =
                (x..x + area.w).contains(&(width / 2)) && (y..y + area.h).contains(&(height / 2));
            let patch = center.then_some(NativePatch {
                output: path,
                origin: (x, y),
                report: result,
            });
            readback(&drawable(pixels), tiles, None, patch)?;
            checks += verify_start.elapsed();
        }
    }
    if bins.iter().map(|b| b[3]).sum::<u64>() != u64::from(width) * u64::from(height) {
        return Err("Full pixel count mismatch".into());
    }
    let sample = RgbImage::from_fn(32, 32, |x, y| {
        let bin = bins[(y * 32 + x) as usize];
        Rgb(std::array::from_fn(|c| {
            ((bin[c] + bin[3] / 2) / bin[3].max(1)) as u8
        }))
    });
    sample.save(path).map_err(|e| e.to_string())?;
    result["ms"][0]["full"] = json!((start.elapsed() - checks).as_secs_f64() * 1000.);
    result["tiles"] = json!(count);
    result["pages"] = json!(page_ms.len());
    result["pageMs"] = json!(page_ms);
    Ok((width, height))
}
