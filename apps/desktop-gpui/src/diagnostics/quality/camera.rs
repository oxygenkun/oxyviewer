//! Release probes for tests/cameras. Keep pixel data in temporary files.
mod paged;
use super::{Chart, Loupe, Profile, Request, Services, Tile, Update, collect_frame, drawable};
use gpui::{HeadlessAppContext, RenderImage, prelude::*, px, size};
use image::{ImageBuffer, Rgba, imageops};
use oxy_core::contracts::PreviewPriority;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

/// Retain the measured GPU pixels for an external full-resolution check.
/// Page origins and patch bounds are in oriented image coordinates.
struct NativePatch<'a> {
    output: &'a Path,
    origin: (u32, u32),
    report: &'a mut Value,
}

/// Draw actual GPUI pixels at 1:1, including small embedded thumbnails. Use
/// a central tile boundary if available, otherwise the image center.
fn readback(
    image: &Arc<RenderImage>,
    tiles: Vec<Tile>,
    output: Option<&Path>,
    patch: Option<NativePatch<'_>>,
) -> Result<(u32, u32), String> {
    let dims = image.size(0);
    let (w, h): (u32, u32) = (dims.width.into(), dims.height.into());
    if w == 0 || h == 0 {
        return Err("Empty image".into());
    }
    let (width, height) = (w.min(512), h.min(384));
    let edge = |coordinate: fn(&Tile) -> u32, length: u32, span: u32| {
        tiles
            .iter()
            .map(coordinate)
            .filter(|&p| p > 0)
            .min_by_key(|p| p.abs_diff(length / 2))
            .unwrap_or(length / 2)
            .saturating_sub(span / 2)
            .min(length - span)
    };
    let left = edge(|t| t.x, w, width);
    let top = edge(|t| t.y, h, height);
    // Keep the reconstructed reference out of the layer. A missing tile
    // must not be masked by the same pixels in the fallback image.
    let base = if tiles.is_empty() {
        Arc::clone(image)
    } else {
        drawable(image::RgbaImage::from_pixel(1, 1, Rgba([255, 0, 255, 255])))
    };
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let win = cx
        .open_window(size(px(width as f32), px(height as f32)), |_, cx| {
            cx.new(|_| Chart {
                image: base,
                crop: Some((left as f32, top as f32)),
                loupe: Loupe {
                    size: Some((w, h)),
                    factor: 1.,
                    done: !tiles.is_empty(),
                    tiles,
                    ..Default::default()
                },
            })
        })
        .map_err(|e| e.to_string())?;
    cx.simulate_window_scale_factor_change(win.into(), 1.);
    cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
        .map_err(|e| e.to_string())?;
    let captured = cx
        .capture_screenshot(win.into())
        .map_err(|e| e.to_string())?;
    if captured.dimensions() != (width, height) {
        return Err(format!(
            "Unexpected readback size {:?}",
            captured.dimensions()
        ));
    }
    let bgra = image.as_bytes(0).ok_or("Missing pixels")?;
    for (x, y, pixel) in captured.enumerate_pixels() {
        let i = (((top + y) * w + left + x) as usize) * 4;
        if pixel.0 != [bgra[i + 2], bgra[i + 1], bgra[i], 255] || bgra[i + 3] != 255 {
            return Err(format!(
                "GPU pixel mismatch at {x},{y}: {pixel:?} vs BGRA {:?}",
                &bgra[i..i + 4]
            ));
        }
    }
    if let Some(patch) = patch {
        let (x, y) = patch.origin;
        captured
            .save(patch.output.with_file_name("full-metal.png"))
            .map_err(|error| error.to_string())?;
        patch.report["metalRegion"] = json!([x + left, y + top, width, height]);
    }
    let Some(output) = output else {
        return Ok((w, h));
    };
    // A separate decoder checks the scene, including areas outside the GPU crop.
    let raster = ImageBuffer::<Rgba<u8>, _>::from_raw(w, h, bgra).ok_or("Invalid BGRA size")?;
    let mut sample = imageops::thumbnail(&raster, 32, 32);
    for pixel in sample.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    sample.save(output).map_err(|e| e.to_string())?;
    Ok((w, h))
}

fn repeat<T>(
    name: &str,
    mut load: impl FnMut(usize) -> Result<T, String>,
    same: impl FnOnce(&T, &T) -> bool,
    result: &mut Value,
    errors: &mut Vec<String>,
) -> Option<T> {
    let mut read = |id| {
        let start = Instant::now();
        let value = load(id);
        let duration = start.elapsed().as_secs_f64() * 1000.;
        match value {
            Ok(value) => {
                result["ms"][id - 1][name] = json!(duration);
                Some(value)
            }
            Err(error) => {
                errors.push(format!("{name} attempt {id}: {error}"));
                None
            }
        }
    };
    let first = read(1)?;
    if let Some(second) = read(2)
        && !same(&first, &second)
    {
        errors.push(format!("{name} changed on repeat read"));
    }
    Some(first)
}

fn measure_metadata(app: &oxy_core::OxyApp, path: &Path, errors: &mut Vec<String>) -> Value {
    let mut result = json!({"ms": [{}, {}]});
    let metadata = repeat(
        "metadata",
        |_| {
            Ok(app
                .metadata_service
                .details(path.to_owned())?
                .details
                .capture_metadata)
        },
        PartialEq::eq,
        &mut result,
        errors,
    );
    result["capture"] = json!(metadata);
    result
}

/// Exercise consecutive inspector reads in an isolated process without rendering.
/// Keep the per-photo cold-profile timings in the full probe separate.
pub(crate) fn metadata_batch(paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Err("Expected at least one photo for --camera-metadata".into());
    }
    let paths = paths
        .iter()
        .map(|path| path.canonicalize().map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    let profile = Profile::new(true)?;
    let (app, _events) = oxy_core::OxyApp::open(profile.paths())?;
    let results: Vec<_> = paths
        .iter()
        .map(|path| {
            let mut errors = Vec::new();
            let mut result = measure_metadata(&app, path, &mut errors);
            result["errors"] = json!(errors);
            result["path"] = json!(path);
            result
        })
        .collect();
    if !app.shutdown(Duration::from_secs(5)) {
        return Err("Shutdown timed out".into());
    }
    println!("{}", json!(results));
    Ok(())
}

fn measure(services: &Services, path: &Path, output: &Path, full: bool) -> Value {
    let app = &services.core;
    let mut errors = vec![];
    let mut result = measure_metadata(app, path, &mut errors);
    let same_pixels = |a: &Arc<RenderImage>, b: &Arc<RenderImage>| {
        a.size(0) == b.size(0) && a.as_bytes(0) == b.as_bytes(0)
    };
    let thumbnail = repeat(
        "thumbnail",
        |id| {
            Ok(crate::browsing::grid::thumbnail(
                app,
                path.to_owned(),
                format!("camera-{id}"),
                PreviewPriority::Visible,
                || false,
            )?
            .image)
        },
        same_pixels,
        &mut result,
        &mut errors,
    );
    let mut reused = false;
    let mut stages = [None, None];
    let preview = repeat(
        "preview",
        |id| {
            let photo = services
                .preview(Request::new(id, path.to_owned()))
                .recv_blocking()
                .map_err(|e| e.to_string())??;
            reused = id == 2 && photo.reused;
            // A second request may receive the same projection, including
            // the original generation's timings, without any new decode.
            let media = if id == 1 { photo.diagnostics } else { None };
            stages[id - 1] = Some((photo.ready, photo.pixels, media));
            Ok(photo.image)
        },
        same_pixels,
        &mut result,
        &mut errors,
    );
    result["ms"][1]["reused"] = json!(reused);
    // Keep backend counters separate from end-to-end service times. Wait
    // intervals can overlap and cached artifacts may omit decode timings.
    result["previewStages"] = json!(stages.map(|stage| {
        stage.map(|(ready, pixels, diagnostics)| {
            json!({
                "readyMs": ready.as_secs_f64() * 1000.,
                "pixelsMs": pixels.as_secs_f64() * 1000.,
                "media": diagnostics,
            })
        })
    }));
    for (name, image) in [("thumbnail", thumbnail), ("preview", preview)] {
        if let Some(image) = image {
            match readback(
                &image,
                vec![],
                Some(&output.join(format!("{name}.png"))),
                None,
            ) {
                Ok(size) => result[name] = json!(size),
                Err(error) => errors.push(format!("{name} readback: {error}")),
            }
        }
    }
    if full {
        let start = Instant::now();
        let updates = services.full_with(
            oxy_core::resources::service::LoupeOptions {
                display_sharpening: false,
                ..Default::default()
            },
            None,
        );
        let delivered = updates
            .recv_blocking()
            .map_err(|e| e.to_string())
            .and_then(|first| {
                let path = output.join("full.png");
                if let Update::Paged(source) = first {
                    match updates.recv_blocking().map_err(|e| e.to_string())? {
                        Update::Finished(done) => done?,
                        _ => return Err("Extra data after paged source".into()),
                    }
                    return paged::verify(&source, &path, start, &mut result);
                }
                let (frame, tiles) = collect_frame(first, updates)?;
                result["ms"][0]["full"] = json!(start.elapsed().as_secs_f64() * 1000.);
                result["tiles"] = json!(tiles.len());
                let patch = NativePatch {
                    output: &path,
                    origin: (0, 0),
                    report: &mut result,
                };
                readback(&drawable(frame), tiles, Some(&path), Some(patch))
                    .map_err(|e| format!("readback: {e}"))
            });
        match delivered {
            Ok(size) => result["full"] = json!(size),
            Err(error) => errors.push(format!("full delivery: {error}")),
        }
    }
    result["errors"] = json!(errors);
    result
}

pub(crate) fn run(path: &Path, output: &Path, full: bool) -> Result<(), String> {
    let path = path.canonicalize().map_err(|e| e.to_string())?;
    std::fs::create_dir(output).map_err(|e| e.to_string())?;
    let profile = Profile::new(true)?;
    let (app, events) = oxy_core::OxyApp::open(profile.paths())?;
    let services = Services::start(Arc::new(app), events, async_channel::bounded(1).0)?;
    let result = measure(&services, &path, output, full);
    if !services.core.shutdown(Duration::from_secs(5)) {
        return Err("Shutdown timed out".into());
    }
    println!("{result}");
    Ok(())
}
