//! Optional real GPU readback. Runs on the main thread with a virtual display.
pub(crate) mod camera;

use crate::{
    app::preview::{Photo, drawable},
    app::profile::Profile,
    app::services::{Request, Services},
    browsing::grid::Thumbnail,
    loupe::Loupe,
    loupe::full::{Tile, Update},
};
use gpui::{HeadlessAppContext, RenderImage, WindowHandle, div, prelude::*, px, size};
use gpui_kit::base::Root;
use image::{Rgba, RgbaImage};
use std::{sync::Arc, time::Duration};

struct Chart {
    image: Arc<RenderImage>,
    loupe: Loupe,
    crop: Option<(f32, f32)>,
}

fn sample(x: u32, y: u32) -> Rgba<u8> {
    if x.is_multiple_of(37) && y.is_multiple_of(19) {
        return Rgba([214, 110, 52, 128]);
    }
    Rgba([
        (x * 13) as u8,
        (y * 7) as u8,
        if (x + y).is_multiple_of(2) { 240 } else { 11 },
        255,
    ])
}

impl Render for Chart {
    fn render(
        &mut self,
        window: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        let scale = window.scale_factor();
        let size = self.loupe.size.unwrap();
        let viewport = window.viewport_size();
        let viewport = (f32::from(viewport.width), f32::from(viewport.height));
        if let Some((x, y)) = self.crop {
            self.loupe.offset = (
                (size.0 as f32 / scale - viewport.0) * 0.5 - x / scale,
                (size.1 as f32 / scale - viewport.1) * 0.5 - y / scale,
            );
        }
        let zoom = self.loupe.factor > 0.;
        // The calibration chart fills the test surface without desktop stage margins.
        let fit = (viewport.0 / size.0 as f32).min(viewport.1 / size.1 as f32) * scale;
        let (layer, _) = self
            .loupe
            .layer(Some(&self.image), size, zoom, viewport, scale, fit);
        div().flex().size_full().child(layer)
    }
}

fn chart(source: RgbaImage) -> Chart {
    let mut tiles = Vec::new();
    for y in (0..829).step_by(233) {
        for x in (0..1027).step_by(317) {
            let w = 317.min(1027 - x);
            let h = 233.min(829 - y);
            let image = drawable(image::imageops::crop_imm(&source, x, y, w, h).to_image());
            tiles.push(Tile { x, y, w, h, image });
        }
    }
    Chart {
        crop: Some((51., 35.)),
        image: drawable(source),
        loupe: Loupe {
            size: Some((1027, 829)),
            tiles,
            factor: 1.,
            done: true,
            ..Default::default()
        },
    }
}

fn gpu(source: RgbaImage) -> Result<(), String> {
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let win = cx
        .open_window(size(px(320.), px(256.)), |_, cx| {
            cx.new(|_| chart(source.clone()))
        })
        .map_err(|e| e.to_string())?;
    for complete in [false, true] {
        win.update(&mut cx, |chart, _, cx| {
            chart.loupe.done = complete;
            cx.notify();
        })
        .map_err(|e| e.to_string())?;
        for scale in [1., 1.25, 1.5, 2., 3., 1.] {
            cx.simulate_window_scale_factor_change(win.into(), scale);
            cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                .map_err(|e| e.to_string())?;
            let image = cx
                .capture_screenshot(win.into())
                .map_err(|e| e.to_string())?;
            let expected = ((320. * scale) as u32, (256. * scale) as u32);
            if image.dimensions() != expected {
                return Err(format!(
                    "DPI {scale}: {:?} expected {expected:?}",
                    image.dimensions()
                ));
            }
            let mut mismatches = 0;
            for (x, y, p) in image.enumerate_pixels() {
                let reference = *source.get_pixel(x + 51, y + 35);
                let matches = if reference[3] == 255 {
                    *p == reference
                } else {
                    p.0.iter()
                        .zip([121, 69, 41, 255])
                        .all(|(a, b)| a.abs_diff(b) <= 1)
                };
                if !matches {
                    if mismatches == 0 {
                        eprintln!("first mismatch {x},{y}: {p:?} expected {reference:?}");
                    }
                    mismatches += 1;
                }
            }
            println!(
                "complete={complete} scale={scale} pixels={expected:?} mismatches={mismatches}"
            );
            if mismatches != 0 {
                return Err("GPU pixel mismatch".into());
            }
        }
    }
    Ok(())
}

// A 7008 px portrait fitted to 480 px projects each 1024 px tile to
// 70.14 px. An unpainted column or row exposes the canvas or preview.
fn tile_coverage() -> Result<(), String> {
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let win = cx
        .open_window(size(px(444.), px(480.)), |_, cx| {
            cx.new(|_| {
                let image = drawable(RgbaImage::from_pixel(1024, 1024, Rgba([214, 110, 52, 128])));
                let mut tiles = Vec::new();
                for y in (0..7008).step_by(1024) {
                    for x in (0..4672).step_by(1024) {
                        tiles.push(Tile {
                            x,
                            y,
                            w: 1024.min(4672 - x),
                            h: 1024.min(7008 - y),
                            image: Arc::clone(&image),
                        });
                    }
                }
                Chart {
                    crop: None,
                    image: drawable(RgbaImage::from_pixel(8, 12, Rgba([0, 255, 0, 255]))),
                    loupe: Loupe {
                        tiles,
                        size: Some((4672, 7008)),
                        ..Default::default()
                    },
                }
            })
        })
        .map_err(|e| e.to_string())?;
    for (complete, factor) in [(false, 0.), (true, 0.), (false, 0.43), (true, 0.43)] {
        win.update(&mut cx, |chart, _, cx| {
            chart.loupe.done = complete;
            chart.loupe.factor = factor;
            if factor > 0. {
                chart.loupe.offset = (15.25, -20.5);
            }
            cx.notify();
        })
        .map_err(|e| e.to_string())?;
        for scale in [1., 1.25, 1.5, 2., 3.] {
            cx.simulate_window_scale_factor_change(win.into(), scale);
            cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                .map_err(|e| e.to_string())?;
            let image = cx
                .capture_screenshot(win.into())
                .map_err(|e| e.to_string())?;
            let left = (62. * scale).round() as u32;
            let right = left + (320. * scale) as u32;
            for (x, y, p) in image.enumerate_pixels() {
                let expected = if factor == 0. && !(left..right).contains(&x) {
                    [28, 28, 30, 255]
                } else {
                    [121, 69, 41, 255]
                };
                if p.0.iter().zip(expected).any(|(a, b)| a.abs_diff(b) > 1) {
                    return Err(format!(
                        "Tile coverage complete={complete} factor={factor} scale={scale} at {x},{y}: {p:?} expected {expected:?}"
                    ));
                }
            }
        }
        println!("Tile coverage complete={complete} factor={factor} scales=5 mismatches=0");
    }
    Ok(())
}

fn hif(services: &Services, path: &std::path::Path, native: bool) -> Result<RgbaImage, String> {
    let display = services.open(
        Request::new(if native { 1 } else { 2 }, path.to_owned()),
        Some(oxy_core::resources::service::LoupeOptions {
            display_sharpening: false,
            ..Default::default()
        }),
    );
    let rx = display.full.ok_or("Missing HIF delivery")?;
    let (frame, tiles) = full_frame(rx)?;
    if frame.dimensions() != (4672, 7008) {
        return Err("Unexpected HIF geometry".into());
    }
    let count = tiles.len();
    println!("HIF native={native} tiles={count}");
    display.base.recv_blocking().map_err(|e| e.to_string())??;
    if count != if native { 140 } else { 35 } {
        return Err("Unexpected Sony HIF delivery path".into());
    }
    Ok(frame)
}

/// Reconstruct independently of Loupe layout. Alpha zero is reserved for
/// pixels that have not yet been delivered by the opaque photo pipeline.
fn full_frame(rx: async_channel::Receiver<Update>) -> Result<(RgbaImage, Vec<Tile>), String> {
    let first = rx.recv_blocking().map_err(|e| e.to_string())?;
    collect_frame(first, rx)
}

fn collect_frame(
    first: Update,
    rx: async_channel::Receiver<Update>,
) -> Result<(RgbaImage, Vec<Tile>), String> {
    let mut initial = Some(first);
    let mut frame = RgbaImage::default();
    let mut tiles = Vec::new();
    loop {
        let update = match initial.take() {
            Some(value) => value,
            None => rx.recv_blocking().map_err(|e| e.to_string())?,
        };
        match update {
            Update::Paged(_) => return Err("Unexpected paged JPEG in tile stream".into()),
            Update::Begin(w, h) => {
                if frame.width() != 0 || w == 0 || h == 0 {
                    return Err("Invalid full frame start".into());
                }
                frame = RgbaImage::new(w, h);
            }
            Update::Pixels(tile) => {
                if tile.w == 0
                    || tile.h == 0
                    || tile.x.saturating_add(tile.w) > frame.width()
                    || tile.y.saturating_add(tile.h) > frame.height()
                {
                    return Err("Invalid full tile bounds".into());
                }
                let bytes = tile.image.as_bytes(0).ok_or("Missing full tile pixels")?;
                if bytes.len() != tile.w as usize * tile.h as usize * 4 {
                    return Err("Invalid full tile length".into());
                }
                for (i, bgra) in bytes.as_chunks::<4>().0.iter().enumerate() {
                    let p =
                        frame.get_pixel_mut(tile.x + i as u32 % tile.w, tile.y + i as u32 / tile.w);
                    if p[3] != 0 || bgra[3] != 255 {
                        return Err("Overlapping or nonopaque full tile".into());
                    }
                    *p = Rgba([bgra[2], bgra[1], bgra[0], 255]);
                }
                tiles.push(tile);
            }
            Update::Finished(done) => {
                done?;
                break;
            }
        }
    }
    if tiles.is_empty() || frame.pixels().any(|p| p[3] != 255) {
        return Err("Full tile coverage gap".into());
    }
    Ok((frame, tiles))
}

fn start_services(profile: &Profile) -> Result<Services, String> {
    let (app, events) = oxy_core::OxyApp::open(profile.paths())?;
    Services::start(Arc::new(app), events, async_channel::bounded(1).0)
}

fn hif_pair() -> Result<(RgbaImage, RgbaImage), String> {
    let profile = Profile::new(true)?;
    let services = start_services(&profile)?;
    let result = (|| {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/DSC00449.HIF")
            .canonicalize()
            .map_err(|e| e.to_string())?;
        let native = hif(&services, &path, true)?;
        // Keep the selection alive through the deferred JPEG cache write.
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(projection) = services.core.resource_service.cached_full_neighbor(
                &path,
                "quality-cache",
                false,
            )? {
                if let Some(resource) = projection.result.and_then(|r| r.resource) {
                    services.core.media_resources.release(&resource.resource_id);
                }
                break;
            }
            if std::time::Instant::now() >= deadline {
                return Err("HIF cache publication timed out".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok((hif(&services, &path, false)?, native))
    })();
    if !services.core.shutdown(Duration::from_secs(5)) {
        return Err("Shutdown timed out".into());
    }
    result
}

pub fn run() -> Result<(), String> {
    if let (Some(baseline), Some(output)) = (
        std::env::var_os("OXY_GPUI_BASELINE"),
        std::env::var_os("OXY_GPUI_SNAPSHOTS"),
    ) {
        let resolve = |dir| std::fs::canonicalize(dir).map_err(|e| e.to_string());
        if resolve(baseline)? == resolve(output)? {
            return Err("Use separate directories for GPUI baselines and snapshots".into());
        }
    }
    tile_coverage()?;
    gpu(RgbaImage::from_fn(1027, 829, sample))?;
    workspace()?;
    let (a, b) = hif_pair()?;
    for (path, frame) in [("artifact", &a), ("native", &b)] {
        println!("HIF GPU path={path} crop=1027x829");
        gpu(image::imageops::crop_imm(frame, 1823, 3089, 1027, 829).to_image())?;
    }
    let mut errors = [0u64; 3];
    let mut worst = [0u8; 3];
    for (p, q) in a.pixels().zip(b.pixels()) {
        for c in 0..3 {
            let delta = p[c].abs_diff(q[c]);
            errors[c] += u64::from(delta);
            worst[c] = worst[c].max(delta);
        }
    }
    let mean = errors.map(|e| e as f64 / (a.width() * a.height()) as f64);
    println!("HIF rgb_mae={mean:?} max={worst:?}");
    if mean.iter().any(|e| *e > 3.) {
        return Err("HIF paths diverge".into());
    }
    Ok(())
}

// Use the generated 100k fixture when supplied. Regular quality runs only
// need enough isolated files to leave a gap between two loaded pages.
fn paging_folder(profile: &Profile) -> Result<std::path::PathBuf, String> {
    if let Some(path) = std::env::var_os("OXY_GPUI_PAGING_FIXTURE") {
        return std::path::PathBuf::from(path)
            .canonicalize()
            .map_err(|e| e.to_string());
    }
    let folder = profile.paths().data_dir.join("paging");
    std::fs::create_dir(&folder).map_err(|e| e.to_string())?;
    let first = folder.join("IMG_000001.png");
    RgbaImage::from_fn(48, 32, sample)
        .save(&first)
        .map_err(|e| e.to_string())?;
    let bytes = std::fs::read(first).map_err(|e| e.to_string())?;
    for i in 2..=2200 {
        std::fs::write(folder.join(format!("IMG_{i:06}.png")), &bytes)
            .map_err(|e| e.to_string())?;
    }
    folder.canonicalize().map_err(|e| e.to_string())
}

// Metal clears the native view's pixels to show AppKit underneath. A deferred
// popup crossing that opening must stay opaque, just like the filmstrip menu.
#[cfg(target_os = "macos")]
fn video_overlay(cx: &mut HeadlessAppContext) -> Result<(), String> {
    use crate::loupe::video::{native_video_view, video_stage};

    struct Stage(gpui::NativeView);
    impl Render for Stage {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div()
                .size_full()
                .child(video_stage(
                    Some(self.0.clone()),
                    None,
                    div().size_full().occlude(),
                ))
                .child(gpui::deferred(
                    div()
                        .absolute()
                        .left(px(40.))
                        .top(px(40.))
                        .size(px(40.))
                        .bg(gpui::rgb(0xff0000)),
                ))
        }
    }

    let presentation = oxy_media::video::Presentation::new().map_err(|e| e.to_string())?;
    let win = cx
        .open_window(size(px(120.), px(120.)), |window, cx| {
            let view = native_video_view(&presentation, window, cx).unwrap();
            cx.new(|_| Stage(view))
        })
        .map_err(|e| e.to_string())?;
    assert!(presentation.embedded_view().is_err());
    for scale in [1., 2.] {
        cx.simulate_window_scale_factor_change(win.into(), scale);
        cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
            .map_err(|e| e.to_string())?;
        let image = cx
            .capture_screenshot(win.into())
            .map_err(|e| e.to_string())?;
        let center = image.get_pixel(image.width() / 2, image.height() / 2);
        assert_eq!(image.get_pixel(10, 10)[3], 0, "video opening is covered");
        assert_eq!(
            center.0,
            [255, 0, 0, 255],
            "popup behind video at scale {scale}"
        );
    }
    cx.update_window(win.into(), |_, window, _| window.remove_window())
        .map_err(|e| e.to_string())?;
    Ok(())
}

// Compare deterministic workspace states on the same host and font set.
// Runtime diagnostics, temporary paths and asynchronous media are excluded.
fn check_style_baseline(stage: &str, image: &RgbaImage) -> Result<(), String> {
    let Some(dir) = std::env::var_os("OXY_GPUI_BASELINE") else {
        return Ok(());
    };
    if !matches!(
        stage,
        "start"
            | "general"
            | "large-settings"
            | "settings"
            | "keys"
            | "about"
            | "chinese"
            | "narrow"
            | "compact"
            | "portrait"
            | "grid"
            | "folders-compact"
            | "folders"
            | "tags"
            | "tokens"
    ) {
        return Ok(());
    }
    let file = std::path::PathBuf::from(dir).join(format!("gpui-{stage}.png"));
    let expected = image::open(&file)
        .map_err(|e| format!("{}: {e}", file.display()))?
        .into_rgba8();
    if expected.dimensions() != image.dimensions() {
        return Err(format!(
            "{stage}: expected {:?}, got {:?}",
            expected.dimensions(),
            image.dimensions()
        ));
    }
    let changed = expected
        .enumerate_pixels()
        .zip(image.pixels())
        .filter(|&((x, y, a), b)| {
            // At 560 × 400 @2x, the filter bar's overlay scrollbar fades
            // in real time. Still compare the entire search popup above it.
            let fading_track = stage == "tokens"
                && (176..192).contains(&y)
                && ((400..516).contains(&x) || (996..1078).contains(&x));
            !fading_track && a != b
        })
        .count();
    if changed > 0 {
        return Err(format!(
            "{stage}: {changed} pixels differ from {}",
            file.display()
        ));
    }
    Ok(())
}

fn wait_for_view(
    cx: &mut HeadlessAppContext,
    win: gpui::AnyWindowHandle,
    model: &gpui::Entity<crate::Viewer>,
    label: &str,
    ready: fn(&crate::Viewer) -> bool,
) -> Result<(), String> {
    let deadline = std::time::Instant::now() + Duration::from_secs(12);
    loop {
        cx.run_until_parked();
        cx.update_window(win, |_, w, cx| w.draw(cx).clear(cx))
            .map_err(|e| e.to_string())?;
        if cx.update(|cx| ready(model.read(cx))) {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            return Err(format!("Workspace check timeout during {label}"));
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

#[derive(Default)]
pub(crate) struct Retirement {
    images: Vec<std::sync::Weak<RenderImage>>,
    captured: usize,
    result: Option<(Duration, usize)>,
}

impl Retirement {
    // The old directory remains active during the listing request. Include
    // thumbnails that arrived after Open, outside the measured clear time.
    pub(crate) fn capture(&mut self, grid: &crate::grid::Grid) -> std::time::Instant {
        assert!(self.result.is_none());
        let before = self.images.len();
        self.images.extend(
            grid.images
                .values()
                .flatten()
                .map(|t| Arc::downgrade(&t.image)),
        );
        self.captured = self.images.len() - before;
        std::time::Instant::now()
    }

    pub(crate) fn cleared(&mut self, elapsed: Duration) {
        // A retired drawable cannot become live again after its last Arc
        // drops. The count immediately after clearing includes earlier epochs.
        self.result = Some((elapsed, self.live()));
    }

    fn live(&mut self) -> usize {
        self.images.retain(|image| image.strong_count() > 0);
        self.images.len()
    }
}

// Both quality and short offscreen runs use the WebView folder-switch
// fixture. Alternate leaving early with draining the current folder.
// Each directory has a distinct red channel. Track only weak references.
pub(super) fn switch_folders(
    cx: &mut HeadlessAppContext,
    win: gpui::AnyWindowHandle,
    model: &gpui::Entity<crate::Viewer>,
    root: &std::path::Path,
) -> Result<usize, String> {
    use crate::browsing::library::Operation;
    const SWITCHES: u8 = 20;
    cx.update(|cx| model.update(cx, |v, _| v.retirement = Some(Box::default())));
    for step in 0..=SWITCHES {
        let folder = if step == 0 {
            root.to_owned()
        } else {
            root.join(step.to_string())
        };
        if !folder.is_dir() {
            return Err(format!(
                "Missing folder-switch fixture {}",
                folder.display()
            ));
        }
        let started = std::time::Instant::now();
        let at_open = cx.update(|cx| {
            model.update(cx, |v, cx| {
                let loaded = v.grid.images.values().flatten().count();
                v.browse(Operation::Open(folder.clone()), cx);
                loaded
            })
        });
        wait_for_view(cx, win, model, "switched folder thumbnail", |v| {
            !v.library.busy
                && v.session.len() == 96
                && v.grid.images.get(&0).is_some_and(Option::is_some)
        })?;
        let first = started.elapsed();
        if step % 2 == 0 {
            wait_for_view(cx, win, model, "switched folder drain", |v| {
                v.grid.images.len() == 96
            })?;
        }
        cx.update(|cx| {
            model.update(cx, |v, _| {
                assert_eq!(v.library.directory.as_ref(), Some(&folder));
                for (&index, thumbnail) in &v.grid.images {
                    assert_eq!(v.session.path(index).parent(), Some(folder.as_path()));
                    let pixels = thumbnail.as_ref().unwrap().image.as_bytes(0).unwrap();
                    assert_eq!(pixels[2], step * 10, "stale thumbnail in folder {step}");
                }
                let retired = v.retirement.as_mut().unwrap();
                let (clear, peak) = retired.result.take().expect("folder must be replaced");
                assert!(retired.captured >= at_open);
                assert!(step == 0 || at_open > 0);
                println!(
                    "folder_step={step} first_ms={:.2} elapsed_ms={:.2} loaded={} \
                     retired={} clear_us={} retired_peak={peak} at_open={at_open} captured={}",
                    first.as_secs_f64() * 1000.,
                    started.elapsed().as_secs_f64() * 1000.,
                    v.grid.images.len(),
                    retired.live(),
                    clear.as_micros(),
                    retired.captured,
                );
            });
        });
    }
    wait_for_view(cx, win, model, "folder leases", |v| {
        let stats = v.services.core.media_resources.stats();
        stats.ui_leased == 0 && stats.read_leased == 0
    })?;
    cx.update(|cx| {
        model.update(cx, |v, _| {
            assert_eq!(v.retirement.take().unwrap().live(), 0);
        });
    });
    Ok(usize::from(SWITCHES))
}

fn workspace_images(
    services: &Services,
    file: &std::path::Path,
) -> Result<(Photo, Thumbnail), String> {
    let photo = services
        .preview(Request::new(1, file.to_owned()))
        .recv_blocking()
        .map_err(|e| e.to_string())??;
    let thumbnail = crate::browsing::grid::thumbnail(
        &services.core,
        file.to_owned(),
        "quality-thumbnail".into(),
        oxy_core::contracts::PreviewPriority::Visible,
        || false,
    )?;
    Ok((photo, thumbnail))
}

fn open_viewer(
    cx: &mut HeadlessAppContext,
    services: Services,
    setup: impl FnOnce(&mut crate::Viewer),
) -> Result<(WindowHandle<Root>, gpui::Entity<crate::Viewer>), String> {
    let mut model = None;
    let win = cx
        .open_window(size(px(1040.), px(640.)), |window, cx| {
            let entity = cx.new(|cx| {
                let focus = cx.focus_handle();
                window.focus(&focus, cx);
                let mut viewer = crate::Viewer::new(services, Default::default(), focus, cx);
                setup(&mut viewer);
                viewer
            });
            model = Some(entity.clone());
            cx.new(|cx| Root::new(entity, window, cx))
        })
        .map_err(|e| e.to_string())?;
    Ok((win, model.unwrap()))
}

fn workspace() -> Result<(), String> {
    use crate::settings::Section;
    use crate::ui::tokens::Density;
    let profile = Profile::new(true)?;
    let data = profile.paths().data_dir;
    std::fs::create_dir_all(&data).map_err(|e| e.to_string())?;
    std::fs::write(
        data.join("input.toml"),
        r#"[actions]
panels = ["ui.toggleSidebar", "ui.toggleInspector"]
review = ["marking.rating4", "marking.colorGreen"]

[grid]
e = "actions.panels"
v = ["actions.review", "grid.moveRight"]
b = ["marking.rating5", "marking.colorGreen"]
"#,
    )
    .map_err(|e| e.to_string())?;
    let services = start_services(&profile)?;
    let app = Arc::clone(&services.core);
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(gpui_kit::assets::AllAssets),
        gpui_platform::current_headless_renderer,
    );
    cx.update(crate::ui::theme::init);
    cx.update(crate::shell::actions::install);
    #[cfg(target_os = "macos")]
    video_overlay(&mut cx)?;
    let settings = crate::settings::Settings::snapshot_settings(&app)?;
    let mut queues = Some(app.queue_diagnostics.collect(std::time::Instant::now())?);
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/DSC00529.ARW")
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let (photo, thumbnail) = workspace_images(&services, &file)?;
    let mut details = Some(app.metadata_service.details(file.clone())?.details);
    let mut loaded = Some(photo);
    let mut loading_inspector = None;
    let group = app
        .tags
        .create_custom_tag(None, "旅行")
        .map_err(|e| e.to_string())?;
    let tag = app
        .tags
        .create_custom_tag(Some(group.id), "海岸")
        .map_err(|e| e.to_string())?;
    let tags = app.tags.custom_tags().map_err(|e| e.to_string())?;
    let (win, model) = open_viewer(&mut cx, services, |view| view.settings = settings)?;
    let composed = win
        .update(&mut cx, |_, window, cx| {
            model.update(cx, |view, cx| {
                use gpui::EntityInputHandler;
                view.run(&crate::shell::actions::Command::Find, window, cx);
                view.input.as_ref().unwrap().update(cx, |state, cx| {
                    state.replace_and_mark_text_in_range(None, "hai", Some(3..3), window, cx);
                    state.replace_text_in_range(None, "海🌊", window, cx);
                    state.value() == "海🌊"
                        && state
                            .selected_text_range(false, window, cx)
                            .is_some_and(|s| s.range == (3..3))
                        && state.marked_text_range(window, cx).is_none()
                })
            })
        })
        .map_err(|e| e.to_string())?;
    win.update(&mut cx, |_, window, cx| {
        model.update(cx, |view, cx| {
            assert_eq!(view.session.query, "海🌊");
            view.run(&crate::shell::actions::Command::ClearFind, window, cx);
        });
    })
    .map_err(|e| e.to_string())?;
    cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
        .map_err(|e| e.to_string())?;
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        cx.run_until_parked();
        if cx.update(|cx| {
            model
                .read(cx)
                .management
                .tags
                .iter()
                .any(|t| t.id == tag.id)
        }) {
            break;
        }
        if std::time::Instant::now() >= deadline {
            return Err("Search did not load tags in an empty workspace".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if !composed {
        return Err("IME composition changed the wrong range".into());
    }
    let mut standard_center = None;
    for (stage, width, height, scale) in [
        ("start", 1040., 640., 1.),
        ("density-compact", 1040., 640., 1.),
        ("density-comfortable", 1040., 640., 1.),
        ("general", 1200., 720., 1.),
        ("large-settings", 560., 400., 1.),
        ("settings", 560., 400., 2.),
        ("media", 860., 620., 1.),
        ("library", 860., 620., 1.),
        ("apps", 860., 620., 1.),
        ("keys", 840., 560., 1.),
        ("about", 720., 480., 1.),
        ("chinese", 920., 632., 1.25),
        ("queues", 920., 632., 1.),
        ("actions", 680., 480., 1.5),
        ("camera-loading", 1200., 720., 1.),
        ("camera", 1200., 720., 1.),
        ("narrow", 680., 480., 1.),
        ("compact", 560., 400., 1.),
        ("portrait", 900., 540., 1.),
        ("grid", 1200., 720., 1.),
        ("folders-compact", 560., 400., 1.5),
        ("folders", 1200., 720., 1.),
        ("tags", 1200., 720., 1.),
        ("result", 1200., 720., 1.),
        ("mixed", 1200., 720., 1.),
        ("filters", 1200., 720., 1.),
        ("move-tag", 1120., 720., 1.),
        ("search", 960., 540., 1.25),
        ("tokens", 560., 400., 2.),
        ("guide-grid", 1040., 640., 1.),
        ("guide-loupe", 1040., 640., 1.),
        ("guide-inspector", 1040., 640., 1.),
        ("filmstrip", 1080., 640., 1.),
        ("tag-filter", 1200., 720., 1.),
        ("import", 1080., 888., 1.),
        ("removals", 560., 400., 1.),
    ] {
        win.update(&mut cx, |_, window, cx| {
            model.update(cx, |view, cx| {
                window.resize(size(px(width), px(height)));
                view.settings.open = matches!(
                    stage,
                    "general"
                        | "queues"
                        | "large-settings"
                        | "settings"
                        | "keys"
                        | "about"
                        | "media"
                        | "library"
                        | "apps"
                );
                view.settings.page = match stage {
                    "settings" => Section::Display,
                    "media" => Section::Media,
                    "library" => Section::Library,
                    "apps" => Section::Apps,
                    "keys" => Section::Shortcuts,
                    "about" => Section::About,
                    _ => Section::General,
                };
                view.layout.density = match stage {
                    "density-compact" => Density::Compact,
                    "density-comfortable" => Density::Comfortable,
                    _ => Density::Standard,
                };
                view.layout.chinese = !matches!(
                    stage,
                    "start"
                        | "density-compact"
                        | "density-comfortable"
                        | "compact"
                        | "large-settings"
                );
                view.layout.font_percent = match stage {
                    "folders-compact" => 175,
                    "narrow" | "compact" | "large-settings" => 125,
                    "portrait" => 90,
                    _ => 100,
                };
                crate::ui::theme::set_font_percent(cx, view.layout.font_percent);
                view.layout.portrait = stage == "portrait";
                view.operations.open = stage == "actions";
                if stage == "queues" {
                    view.dashboard =
                        crate::diagnostics::dashboard::Dashboard::snapshot(queues.take().unwrap());
                }
                if view.settings.open || view.operations.open {
                    window.focus(&view.modal_focus, cx);
                } else if !view.editing() {
                    window.focus(&view.focus, cx);
                }
                if stage == "actions" {
                    let chart = profile.paths().data_dir.join("chart.png");
                    let index = view.session.add(vec![chart]).unwrap();
                    view.session.selected = Some(index);
                    view.grid.selected.insert(index);
                    view.grid.images.insert(
                        index,
                        Some(crate::browsing::grid::Thumbnail {
                            image: drawable(RgbaImage::from_fn(160, 120, sample)),
                            display_size: None,
                        }),
                    );
                    view.management.cursor = 1;
                }
                if stage == "camera-loading" {
                    // Restore the default changed by the Display switch test.
                    view.layout.wheel_zoom = true;
                    let index = view.session.add(vec![file.clone()]).unwrap();
                    view.grid.images.insert(index, Some(thumbnail.clone()));
                    view.grid.select(&view.session.visible, index, false, false);
                    view.session.selected = Some(index);
                    view.details = details.take().map(Ok);
                    view.management.cursor = 2;
                }
                if stage == "camera" {
                    view.photo = loaded.take();
                    // Render the preview with real metadata. Full delivery is tested separately.
                    view.loupe.started = Some(std::time::Instant::now());
                }
                view.grid.shown = matches!(
                    stage,
                    "start"
                        | "density-compact"
                        | "density-comfortable"
                        | "chinese"
                        | "folders-compact"
                        | "folders"
                        | "tags"
                        | "tag-filter"
                        | "import"
                        | "result"
                        | "compact"
                        | "portrait"
                        | "grid"
                        | "mixed"
                        | "filters"
                        | "search"
                        | "tokens"
                        | "guide-grid"
                        | "guide-loupe"
                );
                use crate::{shell::actions::Command, shell::guidance::Guide};
                match stage {
                    "removals" => {
                        // Only non-existent paths in the isolated profile are eligible.
                        view.clear_folder(cx);
                        view.library = Default::default();
                        view.management.set_tags(tags.clone());
                        let data = profile.paths().data_dir;
                        view.session
                            .append(vec![data.join("undo-a.jpg"), data.join("undo-b.jpg")]);
                        view.grid.select(&view.session.visible, 0, false, false);
                        view.session.selected = Some(0);
                    }
                    "tag-filter" => {
                        view.clear_folder(cx);
                        view.library = Default::default();
                        view.layout.sidebar = true;
                        view.layout.guide = Guide::Done;
                    }
                    "filmstrip" => {
                        view.layout.guide = Guide::Done;
                        view.management.set_tags(tags.clone());
                        view.session.marks[0].tags = vec![tag.id];
                        for i in 2..20 {
                            view.session
                                .push(format!("DSC{i:05}.ARW").into(), Default::default());
                            view.grid.images.insert(i, Some(thumbnail.clone()));
                        }
                        view.management.cursor = view.session.len();
                    }
                    "folders" | "folders-compact" => {
                        view.library.roots = vec![
                            "Field Notes".into(),
                            "Archive".into(),
                            "A long folder name for testing path truncation".into(),
                        ];
                        view.library.directory = Some("Field Notes".into());
                        view.library.nodes = vec![
                            (0, "Field Notes".into(), true, true),
                            (1, "Field Notes/Portraits".into(), true, true),
                            (2, "Field Notes/Portraits/Studio".into(), false, false),
                            (1, "Field Notes/Trips".into(), false, true),
                        ];
                    }
                    "tags" => {
                        view.library = Default::default();
                        view.catalog.sample_tree();
                    }
                    "result" => {
                        view.catalog = Default::default();
                        view.operations.notice = Some("2 photos exported".into());
                    }
                    "mixed" => {
                        view.library = Default::default();
                        view.management.set_tags(tags.clone());
                        view.session.marks[1].tags = vec![tag.id];
                        view.session.marks[1].rating = 4;
                        view.run(&Command::All, window, cx);
                        assert!(view.grid.summary(&view.session).partial(tag.id));
                    }
                    "filters" => view.show_filters = true,
                    "move-tag" => {
                        view.show_filters = false;
                        view.open_tag_picker(window, cx);
                        view.run(
                            &Command::Edit(crate::inspector::management::Manage::MoveTag(tag.id)),
                            window,
                            cx,
                        );
                    }
                    "search" => {
                        view.run(&Command::Find, window, cx);
                        view.filter("DSC #海".into());
                        view.focus_editor(window, cx);
                        assert_eq!(view.suggestions(), [tag.id]);
                        assert_eq!(view.session.visible, [1]);
                    }
                    "tokens" => {
                        assert_eq!(view.session.query, "DSC");
                        assert_eq!(view.session.filters.tags, [tag.id]);
                        view.filter("DSC #".into());
                        view.focus_editor(window, cx);
                    }
                    "guide-grid" => {
                        view.run(&Command::ClearFind, window, cx);
                        assert!(view.finding && view.session.filters.tags.is_empty());
                        view.run(&Command::Escape, window, cx);
                        view.library.session = Some("snapshot".into());
                        view.layout.guide = view.layout.guide.imported();
                        assert_eq!(view.layout.guide, Guide::Grid);
                    }
                    "guide-loupe" | "guide-inspector" => {
                        let before = (
                            view.grid.shown,
                            view.session.selected,
                            view.layout.inspector,
                        );
                        view.run(&Command::Guide(view.layout.guide.next()), window, cx);
                        assert_eq!(
                            before,
                            (
                                view.grid.shown,
                                view.session.selected,
                                view.layout.inspector
                            ),
                            "Advancing a hint must leave the current photo and panels alone"
                        );
                    }
                    _ => {}
                }
                cx.notify();
            });
        })
        .map_err(|e| e.to_string())?;
        cx.simulate_window_scale_factor_change(win.into(), scale);
        cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
            .map_err(|e| e.to_string())?;
        cx.update_window(win.into(), |_, window, cx| {
            let percent = model.read(cx).layout.font_percent;
            assert_eq!(
                window.rem_size(),
                px(16. * f32::from(percent) / 100.),
                "{stage} text scale"
            );
        })
        .map_err(|e| e.to_string())?;
        if stage == "result" {
            use gpui_kit::component::WindowExt;
            cx.update_window(win.into(), |_, window, cx| {
                window.draw(cx).clear(cx);
                assert!(model.read(cx).operations.notice.is_none());
                assert_eq!(window.notifications(cx).len(), 1);
            })
            .map_err(|e| e.to_string())?;
            // Capture the steady toast after Kit's 400 ms entry transition.
            cx.advance_clock(Duration::from_millis(450));
            cx.run_until_parked();
            cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                .map_err(|e| e.to_string())?;
        }
        let image = cx
            .capture_screenshot(win.into())
            .map_err(|e| e.to_string())?;
        println!("workspace={stage} pixels={:?}", image.dimensions());
        if image.dimensions() != ((width * scale) as u32, (height * scale) as u32)
            || image.pixels().all(|p| p[0] < 100)
        {
            return Err(format!("Invalid {stage} frame"));
        }
        if let Some(dir) = std::env::var_os("OXY_GPUI_SNAPSHOTS") {
            image
                .save(std::path::PathBuf::from(dir).join(format!("gpui-{stage}.png")))
                .map_err(|e| e.to_string())?;
        }
        check_style_baseline(stage, &image)?;
        // Measure the selected sidebar row away from text, badges and rounded ends.
        let selected = match stage {
            "start" => Some(8..38),
            "density-compact" => Some(6..32),
            "density-comfortable" => Some(10..44),
            _ => None,
        };
        if let Some(rows) = selected {
            // At 1040 × 640 the center lies between the 240 px sidebar and
            // 266 px inspector. Only the surrounding panels can change density.
            let center = image::imageops::crop_imm(&image, 240, 0, 534, 640).to_image();
            if stage == "start" {
                standard_center = Some(center);
            } else {
                assert!(
                    standard_center.as_ref() == Some(&center),
                    "{stage} changed the toolbar, canvas or status bar"
                );
            }
            let background = image.get_pixel(130, 0);
            for y in 0..50 {
                assert_eq!(
                    image.get_pixel(130, y) != background,
                    rows.contains(&y),
                    "{stage} sidebar at y={y}"
                );
            }
        }
        if stage == "settings" || stage == "actions" {
            for key in ["tab", "tab", "shift-tab", "shift-tab", "shift-tab"] {
                cx.update_window(win.into(), |_, window, cx| {
                    window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
                })
                .map_err(|e| e.to_string())?;
                cx.update_window(win.into(), |_, window, cx| {
                    let view = model.read(cx);
                    assert!(
                        view.modal_focus.contains_focused(window, cx),
                        "Focus escaped {stage} on {key}"
                    );
                })
                .map_err(|e| e.to_string())?;
            }
        }
        // Use logical coordinates even on a scaled backing store.
        let send = |cx: &mut HeadlessAppContext, event| -> Result<(), String> {
            cx.update_window(win.into(), |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .map_err(|e| e.to_string())?;
            cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                .map_err(|e| e.to_string())
        };
        let gesture = |cx: &mut HeadlessAppContext,
                       x: f32,
                       y: f32,
                       target: Option<f32>,
                       click_count: usize,
                       modifiers: gpui::Modifiers|
         -> Result<(), String> {
            use gpui::{
                MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, point,
            };
            let mut send = |event| send(cx, event);
            let movement = |x, pressed_button| {
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: point(px(x), px(y)),
                    pressed_button,
                    ..Default::default()
                })
            };
            send(PlatformInput::MouseDown(MouseDownEvent {
                position: point(px(x), px(y)),
                button: MouseButton::Left,
                click_count,
                modifiers,
                ..Default::default()
            }))?;
            if let Some(end) = target {
                // The first move starts a GPUI drag once the threshold is crossed.
                for pos in [(x + end) / 2., end] {
                    send(movement(pos, Some(MouseButton::Left)))?;
                }
            }
            send(PlatformInput::MouseUp(MouseUpEvent {
                position: point(px(target.unwrap_or(x)), px(y)),
                button: MouseButton::Left,
                click_count,
                modifiers,
            }))?;
            if target.is_some() {
                send(movement(x, None))?;
            }
            Ok(())
        };
        let pointer = |cx: &mut HeadlessAppContext, x, y, target, count| {
            gesture(cx, x, y, target, count, gpui::Modifiers::default())
        };
        let click = |cx: &mut HeadlessAppContext, x, y| pointer(cx, x, y, None, 1);
        let context_menu = |cx: &mut HeadlessAppContext, x, y| -> Result<(), String> {
            let position = gpui::point(px(x), px(y));
            send(
                cx,
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    position,
                    button: gpui::MouseButton::Right,
                    click_count: 1,
                    ..Default::default()
                }),
            )?;
            send(
                cx,
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    position,
                    button: gpui::MouseButton::Right,
                    click_count: 1,
                    ..Default::default()
                }),
            )?;
            cx.advance_clock(Duration::from_millis(250));
            cx.run_until_parked();
            Ok(())
        };
        let press = |cx: &mut HeadlessAppContext, key: &'static str| -> Result<(), String> {
            cx.update_window(win.into(), |_, window, cx| {
                let keystroke = gpui::Keystroke::parse(key).unwrap();
                window.dispatch_keystroke(keystroke.clone(), cx);
                window.dispatch_event(
                    gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                    cx,
                );
            })
            .map_err(|e| e.to_string())?;
            cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                .map_err(|e| e.to_string())
        };
        let capture = |cx: &mut HeadlessAppContext, name: &str| -> Result<(), String> {
            if let Some(dir) = std::env::var_os("OXY_GPUI_SNAPSHOTS") {
                cx.capture_screenshot(win.into())
                    .map_err(|e| e.to_string())?
                    .save(std::path::PathBuf::from(dir).join(format!("gpui-{name}.png")))
                    .map_err(|e| e.to_string())?;
            }
            Ok(())
        };
        // Record real pointer transitions separately. A synthesized click alone
        // misses both hover-only paint and a stale highlight after leaving.
        let move_to = |cx: &mut HeadlessAppContext, x, y| {
            send(
                cx,
                gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                    position: gpui::point(px(x), px(y)),
                    ..Default::default()
                }),
            )
        };
        let probe = |cx: &mut HeadlessAppContext, name: &str, x, y| -> Result<(), String> {
            let position = gpui::point(px(x), px(y));
            let before = cx.update(|cx| {
                let v = model.read(cx);
                (
                    v.catalog.active,
                    v.grid.focused_folder,
                    v.session.selected,
                    v.session.filters.minimum,
                    v.session.filters.colors.len(),
                    v.catalog.selected_tag_path().map(str::to_owned),
                )
            });
            move_to(cx, x, y)?;
            capture(cx, &format!("{name}-hover"))?;
            send(
                cx,
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    position,
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                }),
            )?;
            capture(cx, &format!("{name}-down"))?;
            cx.update(|cx| {
                let v = model.read(cx);
                assert_eq!(
                    before,
                    (
                        v.catalog.active,
                        v.grid.focused_folder,
                        v.session.selected,
                        v.session.filters.minimum,
                        v.session.filters.colors.len(),
                        v.catalog.selected_tag_path().map(str::to_owned)
                    ),
                    "{name} committed before release"
                );
            });
            send(
                cx,
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    position,
                    button: gpui::MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                }),
            )?;
            capture(cx, &format!("{name}-click"))?;
            move_to(cx, 250., 502.)?;
            capture(cx, &format!("{name}-leave"))
        };
        if stage == "actions" {
            // HeadlessAppContext uses an isolated clipboard.
            click(&mut cx, 396., 145.)?;
            cx.update(|cx| {
                assert_eq!(
                    cx.read_from_clipboard()
                        .and_then(|item| item.text())
                        .as_deref(),
                    Some("chart.png")
                );
                assert!(!model.read(cx).operations.open);
            });
        }
        if stage == "queues" {
            press(&mut cx, "escape")?;
            cx.update(|cx| assert!(!model.read(cx).dashboard.open));
        }
        let wait = |cx: &mut HeadlessAppContext, label: &str, ready: fn(&crate::Viewer) -> bool| {
            wait_for_view(cx, win.into(), &model, label, ready)
        };
        if stage == "removals" {
            use crate::operations::deferred::Removal;
            press(&mut cx, "delete")?;
            send(
                &mut cx,
                gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                    keystroke: gpui::Keystroke::parse("delete").unwrap(),
                    is_held: true,
                    prefer_character_input: false,
                }),
            )?;
            cx.update(|cx| {
                let v = model.read(cx);
                assert_eq!(v.session.visible, [1]);
                assert!(!v.picking && !v.operations.busy);
            });
            press(&mut cx, "cmd-backspace")?;
            cx.update(|cx| {
                model.update(cx, |v, cx| {
                    assert!(v.session.visible.is_empty());
                    let photo = v.session.path(0).to_path_buf();
                    v.defer_removal(Removal::Assignment(tag.id, photo.clone()), cx);
                    assert!(v.removing_tag(tag.id, Some(&photo)));
                    assert!(!v.removing_tag(tag.id, None));
                });
            });
            cx.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
                .map_err(|e| e.to_string())?;
            capture(&mut cx, "undo-stack")?;
            // Undo the middle photo, then the tag, then the first photo.
            click(&mut cx, width - 44., height - 116.)?;
            cx.update(|cx| assert_eq!(model.read(cx).session.visible, [1]));
            click(&mut cx, width - 44., height - 60.)?;
            cx.update(|cx| {
                let v = model.read(cx);
                assert!(!v.removing_tag(tag.id, Some(v.session.path(0))) && !v.management.saving);
            });
            click(&mut cx, width - 44., height - 60.)?;
            cx.update(|cx| {
                let v = model.read(cx);
                assert_eq!(v.session.visible, [0, 1]);
                assert!(v.session.hidden.is_empty() && !v.operations.busy);
            });

            // A stale impact must fail safely and replace Undo with a persistent error.
            let viewport = size(px(width), px(height));
            cx.update(|cx| {
                model.update(cx, |v, cx| {
                    assert!(v.removal_toasts(viewport, cx).is_none());
                    let stale = oxy_core::contracts::TagDeleteImpact {
                        tag_count: 0,
                        asset_count: 0,
                    };
                    v.defer_removal(Removal::Vocabulary(group.clone(), stale), cx);
                });
            });
            cx.run_until_parked();
            cx.advance_clock(Duration::from_millis(2999));
            cx.run_until_parked();
            cx.update(|cx| assert!(model.read(cx).removing_tag(group.id, None)));
            cx.advance_clock(Duration::from_millis(1));
            wait(&mut cx, "tag deletion failure", |v| !v.management.saving)?;
            cx.advance_clock(Duration::from_secs(4));
            cx.run_until_parked();
            cx.update(|cx| {
                let v = model.read(cx);
                assert!(!v.removing_tag(group.id, None));
                assert!(v.removal_toasts(viewport, cx).is_some());
            });
            capture(&mut cx, "removal-failure")?;
            click(&mut cx, width - 44., height - 60.)?;
            cx.update(|cx| assert!(model.read(cx).removal_toasts(viewport, cx).is_none()));
        }
        if stage == "import" {
            let root = profile.paths().data_dir.join("photos");
            std::fs::create_dir_all(root.join("Trips/Heath")).map_err(|e| e.to_string())?;
            let root = root.canonicalize().map_err(|e| e.to_string())?;
            for asset in ["DSC00449.HIF", "DSC00529.ARW"] {
                std::fs::copy(file.with_file_name(asset), root.join(asset))
                    .map_err(|e| e.to_string())?;
            }
            cx.update(|cx| {
                model.update(cx, |v, cx| {
                    v.layout.sort = oxy_core::contracts::AssetSort::Name;
                    v.layout.direction = oxy_core::contracts::SortDirection::Ascending;
                    v.import_paths(vec![root.clone()], cx);
                });
            });
            wait(&mut cx, "registration", |v| {
                !v.picking
                    && !v.library.busy
                    && v.session.len() == 2
                    && v.grid.images.values().flatten().count() == 2
            })?;
            cx.update(|cx| {
                let v = model.read(cx);
                assert_eq!(v.library.directory.as_ref(), Some(&root));
                assert!(v.session.selected.is_none());
                assert_eq!(v.session.path(1), root.join("DSC00529.ARW"));
            });
            capture(&mut cx, "imported")?;
            click(&mut cx, 108., 94.)?;
            cx.update(|cx| {
                use gpui_kit::component::scroll::ScrollbarHandle;
                let view = model.read(cx);
                assert!(view.folder_search.input.is_some());
                let tree = view.library.outline.as_ref().unwrap().scroll(cx);
                assert_eq!(tree.viewport_bounds().origin.y, px(106. + 2. + 29. + 7.));
            });
            capture(&mut cx, "folder-search")?;
            win.update(&mut cx, |_, window, cx| {
                use gpui::EntityInputHandler;
                let input = model.read(cx).folder_search.input.clone().unwrap();
                input.update(cx, |s, cx| {
                    s.replace_text_in_range(None, "Heath", window, cx);
                });
            })
            .map_err(|e| e.to_string())?;
            // Drive virtual time through the input debounce and any index poll.
            // The real core worker can finish either side of the first search.
            let deadline = std::time::Instant::now() + Duration::from_secs(12);
            loop {
                cx.run_until_parked();
                cx.advance_clock(Duration::from_millis(100));
                cx.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
                    .map_err(|e| e.to_string())?;
                if cx.update(|cx| model.read(cx).folder_search.first_ready_path().is_some()) {
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    capture(&mut cx, "folder-timeout")?;
                    return Err(cx.update(|cx| {
                        let v = model.read(cx);
                        format!(
                            "Folder search timed out for {:?} in {:?}, error {:?}",
                            v.folder_search.query,
                            v.library.roots,
                            v.folder_search.error()
                        )
                    }));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            cx.update(|cx| {
                model.update(cx, |v, cx| {
                    v.refresh_folder_search(cx);
                    assert_eq!(
                        v.folder_search.first_ready_path(),
                        Some(root.join("Trips/Heath").as_path())
                    );
                });
            });
            capture(&mut cx, "folder-result")?;
            // Copy each row's relative path before navigating to it. Neither the
            // match nor its parent is the current directory when right-clicked.
            let editor = cx.update(|cx| model.read(cx).folder_search.input.clone().unwrap());
            for (y, directory) in [(189., "Trips/Heath"), (159., "Trips")] {
                let current = cx.update(|cx| model.read(cx).library.directory.clone());
                context_menu(&mut cx, 108., y)?;
                press(&mut cx, "down")?;
                press(&mut cx, "enter")?;
                cx.update(|cx| {
                    let copied = cx
                        .read_from_clipboard()
                        .and_then(|item| item.text())
                        .unwrap();
                    assert_eq!(
                        std::path::Path::new(&copied),
                        std::path::Path::new(directory)
                    );
                    let v = model.read(cx);
                    assert_eq!(v.library.directory, current);
                    assert_eq!(v.folder_search.query, "Heath");
                });
                click(&mut cx, 108., y)?;
                wait(&mut cx, "filtered folder navigation", |v| !v.library.busy)?;
                cx.update(|cx| {
                    let v = model.read(cx);
                    assert_eq!(v.library.directory.as_ref(), Some(&root.join(directory)));
                    assert_eq!(v.folder_search.input.as_ref(), Some(&editor));
                    assert_eq!(v.folder_search.query, "Heath");
                    assert_eq!(
                        v.folder_search.first_ready_path(),
                        Some(root.join("Trips/Heath").as_path())
                    );
                });
            }
            press(&mut cx, "escape")?;
            cx.update(|cx| {
                model.update(cx, |v, cx| {
                    assert!(v.folder_search.input.is_none());
                    assert!(v.folder_search.query.is_empty());
                    v.browse(Operation::Open(root.clone()), cx);
                });
            });
            wait(&mut cx, "return to imported grid", |v| {
                !v.library.busy && v.grid.images.values().flatten().count() == 2
            })?;
            cx.update_window(win.into(), |_, window, cx| {
                model.update(cx, |v, cx| {
                    v.run(&crate::shell::actions::Command::DismissImports, window, cx);
                });
            })
            .map_err(|e| e.to_string())?;
            probe(&mut cx, "card", 532., 174.)?;
            wait(&mut cx, "RAW grid details", |v| {
                v.session.selected == Some(1) && matches!(v.details, Some(Ok(_)))
            })?;
            cx.update(|cx| {
                let v = model.read(cx);
                assert!(v.photo.is_none() && v.grid.deferred_preview.is_some());
            });
            capture(&mut cx, "native-grid")?;
            let selection = cx.update(|cx| model.read(cx).count);
            click(&mut cx, 592., 74.)?;
            wait(&mut cx, "empty color filter", |v| {
                v.session.visible.is_empty()
            })?;
            for key in ["space", "enter"] {
                press(&mut cx, key)?;
                cx.update(|cx| {
                    let v = model.read(cx);
                    assert!(v.grid.shown && v.grid.active_photo(&v.session).is_none());
                    assert_eq!(v.count, selection);
                    assert!(v.grid.deferred_preview.is_some());
                });
            }
            capture(&mut cx, "empty-color-filter")?;
            click(&mut cx, 592., 74.)?;
            wait(&mut cx, "restore selection", |v| {
                v.session.visible.len() == 2
                    && v.grid.active_photo(&v.session) == Some(v.session.path(1))
            })?;
            pointer(&mut cx, 532., 174., None, 2)?;
            wait(&mut cx, "RAW full", |v| !v.grid.shown && v.loupe.done)?;
            cx.update(|cx| assert!(model.read(cx).loupe.error.is_none()));
            cx.update(|cx| {
                let v = model.read(cx);
                assert_eq!(v.loupe.size, Some((4672, 7008)));
                assert_eq!(v.zoom_label(), "8%");
                assert_eq!(v.loupe.origin.1, 28.);
            });
            capture(&mut cx, "native-loupe")?;
            probe(&mut cx, "strip", 310., 790.)?;
            let hif_layout = cx.update(|cx| {
                let v = model.read(cx);
                assert_eq!(v.session.selected, Some(0));
                if v.photo.is_none() && v.details.is_none() {
                    assert_eq!(v.zoom_label(), v.layout.text("Fit"));
                }
                (v.loupe.origin, v.loupe.ratio)
            });
            press(&mut cx, "right")?;
            // Return to the HIF, reselect it and switch to the grid before
            // the asynchronous Full receiver can merge even its first tile.
            let active = cx
                .update_window(win.into(), |_, window, cx| {
                    let keystroke = gpui::Keystroke::parse("left").unwrap();
                    window.dispatch_keystroke(keystroke.clone(), cx);
                    window.dispatch_event(
                        gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                        cx,
                    );
                    model.update(cx, |v, cx| {
                        assert_eq!(v.session.selected, Some(0));
                        assert!(v.loupe.started.is_some() && !v.loupe.done);
                        let active = v.count;
                        v.run(&Command::Select(0), window, cx);
                        assert_eq!(v.count, active);
                        v.run(&Command::Grid, window, cx);
                        active
                    })
                })
                .map_err(|e| e.to_string())?;
            wait(&mut cx, "Full behind grid", |v| {
                v.grid.shown && v.loupe.done
            })?;
            cx.update(|cx| assert!(model.read(cx).loupe.deferred_neighbors));
            // This profile binds E to the panels action.
            press(&mut cx, "enter")?;
            cx.update(|cx| {
                let v = model.read(cx);
                assert!(!v.grid.shown, "Loupe did not reopen after Full");
                assert_eq!(v.count, active);
                assert_eq!(v.session.selected, Some(0));
                assert!(!v.loupe.deferred_neighbors);
            });
            wait(&mut cx, "HIF preview", |v| {
                v.photo.is_some() && matches!(v.details, Some(Ok(_)))
            })?;
            cx.update(|cx| {
                let v = model.read(cx);
                assert_eq!(v.zoom_label(), "8%");
                assert_eq!((v.loupe.origin, v.loupe.ratio), hif_layout);
            });
            wait(&mut cx, "HIF full", |v| v.loupe.done)?;
            cx.update(|cx| {
                let v = model.read(cx);
                assert_eq!(v.loupe.size, Some((4672, 7008)));
                assert_eq!((v.loupe.origin, v.loupe.ratio), hif_layout);
            });
            capture(&mut cx, "native-hif")?;
            let first = cx.update(|cx| {
                let v = model.read(cx);
                Arc::downgrade(&v.loupe.tiles[0].image)
            });
            press(
                &mut cx,
                if cfg!(target_os = "macos") {
                    "cmd-1"
                } else {
                    "ctrl-1"
                },
            )?;
            click(&mut cx, 310., 790.)?;
            cx.update(|cx| {
                let v = model.read(cx);
                assert!(v.zoom && v.loupe.done);
                assert_eq!(v.count, active);
                assert!(first.ptr_eq(&Arc::downgrade(&v.loupe.tiles[0].image)));
            });
            press(
                &mut cx,
                if cfg!(target_os = "macos") {
                    "cmd-0"
                } else {
                    "ctrl-0"
                },
            )?;
            if let Some(clip) = std::env::var_os("OXY_GPUI_VIDEO_FIXTURE") {
                // Both selected replies must land behind the player. Neither
                // reply should submit the next photo until playback closes.
                let selection = cx.update(|cx| {
                    model.update(cx, |v, cx| {
                        v.load(0, cx);
                        assert!(v.loupe.started.is_some() && !v.loupe.done);
                        v.open_video(clip.into(), cx);
                        assert!(v.video.is_some() && !v.gallery_video);
                        v.count
                    })
                });
                wait(&mut cx, "HIF behind video", |v| {
                    v.loupe.done && matches!(v.details, Some(Ok(_)))
                })?;
                let tile = cx.update(|cx| {
                    let v = model.read(cx);
                    assert!(v.loupe.deferred_neighbors && v.loupe.deferred_details);
                    Arc::downgrade(&v.loupe.tiles[0].image)
                });
                press(&mut cx, "escape")?;
                wait(&mut cx, "return from video", |v| v.video.is_none())?;
                cx.update(|cx| {
                    let v = model.read(cx);
                    assert_eq!(v.count, selection);
                    assert!(!v.loupe.deferred_neighbors && !v.loupe.deferred_details);
                    assert!(tile.ptr_eq(&Arc::downgrade(&v.loupe.tiles[0].image)));
                });
            }
            press(&mut cx, "g")?;
            cx.update(|cx| assert!(model.read(cx).grid.shown));
            // Only the imported copies may receive writes.
            cx.update(|cx| {
                assert_eq!(
                    model.read(cx).session.current(),
                    Some(root.join("DSC00449.HIF").as_path())
                );
            });
            probe(&mut cx, "mark", 959., 443.)?;
            wait(&mut cx, "rating", |v| {
                !v.management.saving && v.session.marks[0].rating == 5
            })?;
            press(&mut cx, "6")?;
            wait(&mut cx, "keyboard color", |v| {
                !v.management.saving && v.grid.summary(&v.session).colored("Red")
            })?;
            capture(&mut cx, "native-color")?;
            click(&mut cx, 979., 469.)?;
            wait(&mut cx, "inspector clear color", |v| {
                !v.management.saving && !v.grid.summary(&v.session).has_color
            })?;
            cx.update(|cx| {
                let v = model.read(cx);
                assert!(v.session.marks[1].color.is_none());
                assert_eq!(v.session.marks[0].rating, 5);
            });
            // Moving the selection cancels the old details request. Consume
            // the same background projections as the production window.
            let changes = cx.update(|cx| {
                model.update(cx, |view, cx| {
                    let updates = view.services.changes.clone();
                    cx.spawn(async move |this, cx| {
                        while updates.recv().await.is_ok() {
                            if this.update(cx, crate::Viewer::apply_changes).is_err() {
                                break;
                            }
                        }
                    })
                })
            });
            press(&mut cx, "v")?;
            cx.update(|cx| assert_eq!(model.read(cx).session.selected, Some(1)));
            wait(&mut cx, "combined file binding", |v| {
                v.session.selected == Some(1)
                    && !v.management.saving
                    && v.session.marks[0].rating == 4
                    && v.session.marks[0]
                        .color
                        .as_deref()
                        .is_some_and(|c| c.eq_ignore_ascii_case("green"))
            })?;
            cx.update(|cx| assert!(model.read(cx).session.marks[1].color.is_none()));
            press(&mut cx, "left")?;
            press(&mut cx, "b")?;
            wait(&mut cx, "restore imported marks", |v| {
                !v.management.saving
                    && v.session.marks[0].rating == 5
                    && !v.grid.summary(&v.session).has_color
            })?;
            drop(changes);
            capture(&mut cx, "native-rated")?;
            probe(&mut cx, "stars", 482., 74.)?;
            wait(&mut cx, "rating filter", |v| {
                v.session.filters.minimum == 5 && v.session.visible == [0]
            })?;
            capture(&mut cx, "native-filtered")?;
            let filled = |cx: &mut HeadlessAppContext| -> Result<Vec<bool>, String> {
                let image = cx
                    .capture_screenshot(win.into())
                    .map_err(|e| e.to_string())?;
                Ok((0..5)
                    .map(|star| {
                        let x = 402 + star * 20;
                        (x - 6..=x + 6).any(|px| {
                            (68..80).any(|py| {
                                let [r, g, b, _] = image.get_pixel(px, py).0;
                                r > 220 && (100..200).contains(&g) && b < 65
                            })
                        })
                    })
                    .collect())
            };
            assert_eq!(filled(&mut cx)?, [true; 5]);
            move_to(&mut cx, 422., 74.)?;
            capture(&mut cx, "stars-lower")?;
            assert_eq!(filled(&mut cx)?, [true, true, false, false, false]);
            move_to(&mut cx, 250., 502.)?;
            cx.update(|cx| assert_eq!(model.read(cx).session.filters.minimum, 5));
            capture(&mut cx, "stars-restored")?;
            assert_eq!(filled(&mut cx)?, [true; 5]);
            click(&mut cx, 482., 74.)?;
            wait(&mut cx, "clear filter", |v| {
                v.session.filters.minimum == 0 && v.session.visible.len() == 2
            })?;
            // Bind a wheel direction and prove it works before testing picker isolation.
            let wheel = || {
                gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                    position: gpui::point(px(716.), px(594.)),
                    delta: gpui::ScrollDelta::Lines(gpui::point(0., -1.)),
                    ..Default::default()
                })
            };
            cx.update(|cx| {
                model.update(cx, |v, cx| {
                    v.bindings
                        .capture_alternate(crate::shell::actions::Command::Edit(
                            crate::inspector::management::Manage::Color(Some("Red")),
                        ));
                    cx.notify();
                });
            });
            cx.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
                .map_err(|e| e.to_string())?;
            send(&mut cx, wheel())?;
            cx.update(|cx| assert!(model.read(cx).bindings.capture.is_none()));
            send(&mut cx, wheel())?;
            wait(&mut cx, "wheel color", |v| {
                !v.management.saving && v.grid.summary(&v.session).colored("Red")
            })?;
            press(&mut cx, "6")?;
            wait(&mut cx, "keyboard clear color", |v| {
                !v.management.saving && !v.grid.summary(&v.session).has_color
            })?;
            // Exercise assignment and hierarchical creation only on the imported copy.
            cx.update(|cx| {
                model.update(cx, |v, _| {
                    v.layout.tag_order = crate::inspector::management::TagOrder::Tree;
                });
            });
            move_to(&mut cx, width - 48., 520.)?;
            click(&mut cx, width - 48., 520.)?;
            wait(&mut cx, "picker", |v| {
                v.management
                    .picker
                    .as_ref()
                    .is_some_and(|p| p.candidate_count() == 2)
            })?;
            send(&mut cx, wheel())?;
            cx.update(|cx| {
                let v = model.read(cx);
                assert!(v.management.picker.is_some());
                assert!(!v.management.saving && !v.grid.summary(&v.session).has_color);
            });
            capture(&mut cx, "tag-before-assign")?;
            click(&mut cx, width - 292., 594.)?;
            wait(&mut cx, "assignment", |v| {
                !v.management.saving && v.session.marks[0].tags.len() == 1
            })?;
            capture(&mut cx, "tag-after-assign")?;
            click(&mut cx, width - 260., 554.)?;
            win.update(&mut cx, |_, window, cx| {
                use gpui::EntityInputHandler;
                let search = model
                    .read(cx)
                    .management
                    .picker
                    .as_ref()
                    .unwrap()
                    .search
                    .clone();
                search.update(cx, |s, cx| {
                    s.replace_text_in_range(None, "旅行 / 山景", window, cx);
                });
            })
            .map_err(|e| e.to_string())?;
            move_to(&mut cx, width - 106., 554.)?;
            capture(&mut cx, "tag-before-create")?;
            click(&mut cx, width - 106., 554.)?;
            wait(&mut cx, "creation", |v| {
                !v.management.saving && v.session.marks[0].tags.len() == 2
            })?;
            cx.update(|cx| {
                let v = model.read(cx);
                let picker = v.management.picker.as_ref().unwrap();
                assert!(picker.search.read(cx).value().is_empty());
                assert_eq!(picker.candidate_count(), 3);
                assert!(v.session.marks[1].tags.is_empty());
                assert!(
                    v.management
                        .tags
                        .iter()
                        .any(|t| t.path == "旅行|山景" && Some(t.id) == v.management.last_tag)
                );
            });
            capture(&mut cx, "tag-after-create")?;
            press(&mut cx, "escape")?;
            // A context menu must not change the underlying photo on dismissal.
            context_menu(&mut cx, 532., 174.)?;
            capture(&mut cx, "photo-menu")?;
            press(&mut cx, "escape")?;
            cx.update(|cx| assert_eq!(model.read(cx).session.selected, Some(0)));
            context_menu(&mut cx, 91., 182.)?;
            capture(&mut cx, "folder-menu")?;
            press(&mut cx, "escape")?;
            cx.advance_clock(Duration::from_millis(400));
            cx.run_until_parked();
            cx.update_window(win.into(), |_, w, cx| {
                w.draw(cx).clear(cx);
                assert!(
                    model.read(cx).focus.contains_focused(w, cx),
                    "Folder menu should restore workspace focus"
                );
            })
            .map_err(|e| e.to_string())?;
            // Remove only the test volume's mount point, keeping its registration.
            let drive = root.with_file_name("detached");
            let parked = root.with_file_name("parked");
            std::fs::create_dir(&drive).map_err(|e| e.to_string())?;
            let roots = app.library_service.add_root(&drive)?;
            let removed = roots.iter().position(|r| r == &drive).unwrap();
            std::fs::rename(&drive, &parked).map_err(|e| e.to_string())?;
            cx.update(|cx| {
                model.update(cx, |v, cx| {
                    v.library.roots = roots;
                    v.check_roots(cx);
                });
            });
            wait(&mut cx, "offline root", |v| {
                v.roots.offline_counts() == (1, 0)
            })?;
            capture(&mut cx, "offline")?;
            cx.update(|cx| {
                model.update(cx, |v, cx| v.retry_root(removed, cx));
            });
            wait(&mut cx, "retry offline", |v| {
                !v.library.busy && v.roots.offline_counts() == (1, 1)
            })?;
            cx.update(|cx| {
                let v = model.read(cx);
                assert_eq!(v.library.directory.as_ref(), Some(&root));
                assert_eq!(v.session.selected, Some(0));
            });
            capture(&mut cx, "offline-retry")?;
            std::fs::rename(parked, drive).map_err(|e| e.to_string())?;
            cx.update(|cx| {
                model.update(cx, crate::Viewer::check_roots);
            });
            wait(&mut cx, "root reconnected", |v| {
                v.roots.offline_counts() == (0, 0)
            })?;
            cx.update(|cx| assert!(model.read(cx).library.notice.is_none()));
            capture(&mut cx, "reconnected")?;

            use crate::{browsing::library::Operation, workspace::slots::FIRST_PAGE};
            let folder = paging_folder(&profile)?;
            cx.update(|cx| {
                model.update(cx, |v, cx| v.browse(Operation::Open(folder.clone()), cx));
            });
            wait(&mut cx, "first page before jump", |v| {
                !v.library.busy && v.snapshot_grid() && v.session.prefix() == FIRST_PAGE
            })?;
            let target = cx.update(|cx| {
                model.update(cx, |v, cx| {
                    let target = v.library.total * 9 / 10;
                    assert!(!v.session.loaded(target));
                    v.grid.reveal(target);
                    cx.notify();
                    target
                })
            });
            let jump = std::time::Instant::now();
            cx.update_window(win.into(), |_, window, cx| {
                window.draw(cx).clear(cx);
                let v = model.read(cx);
                assert!(
                    v.grid.viewport.contains(&target),
                    "{:?} should include {target}",
                    v.grid.viewport
                );
                assert!(v.grid_photo(target).is_none());
                window.simulate_next_frame(cx);
            })
            .map_err(|e| e.to_string())?;
            wait(&mut cx, "distant viewport", |v| {
                !v.library.busy
                    && !v.grid.visible.is_empty()
                    && v.session.tiles()[v.grid.visible.clone()]
                        .iter()
                        .all(|i| v.grid.images.get(i).is_some_and(Option::is_some))
            })?;
            let (x, y) = cx.update(|cx| {
                let v = model.read(cx);
                assert_eq!(v.session.prefix(), FIRST_PAGE);
                assert_eq!(v.grid_photo(target), Some(target));
                println!(
                    "viewport_jump_ms={:.2} target={target} total={} loaded={}",
                    jump.elapsed().as_secs_f64() * 1000.,
                    v.library.total,
                    v.session.len()
                );
                let scroll = v.grid.scroll.0.borrow();
                let bounds = scroll.base_handle.bounds();
                let height = f32::from(scroll.last_item_size.unwrap().contents.height)
                    / v.library.total.div_ceil(v.grid.columns) as f32;
                let cols = v.grid.columns;
                (
                    f32::from(bounds.left())
                        + ((target % cols) as f32 + 0.5) * f32::from(bounds.size.width)
                            / cols as f32,
                    f32::from(bounds.top() + scroll.base_handle.offset().y)
                        + ((target / cols) as f32 + 0.5) * height,
                )
            });
            click(&mut cx, x, y)?;
            let target_path = folder.join(format!("IMG_{:06}.png", target + 1));
            cx.update(|cx| {
                let v = model.read(cx);
                assert_eq!(v.session.current(), Some(target_path.as_path()));
                assert_eq!(v.grid.targets(&v.session), [target_path]);
            });
            capture(&mut cx, "viewport-jump")?;

            use crate::{shell::actions::Command, workspace::slots::NEXT_PAGE};
            let edge = FIRST_PAGE + (target - FIRST_PAGE) / NEXT_PAGE * NEXT_PAGE;
            // Range selection in the native grid covers loaded photos only.
            // Set an anchor on the first page without scrolling away from
            // the distant tile, then exercise the real Shift-click handler.
            let anchor = FIRST_PAGE - 1;
            cx.update(|cx| {
                model.update(cx, |v, cx| {
                    v.grid.select(v.session.tiles(), anchor, false, false);
                    v.load(anchor, cx);
                });
            });
            gesture(
                &mut cx,
                x,
                y,
                None,
                1,
                gpui::Modifiers {
                    shift: true,
                    ..Default::default()
                },
            )?;
            cx.update(|cx| {
                model.update(cx, |v, cx| {
                    assert_eq!(v.session.selected, Some(target));
                    assert!(!v.session.loaded(edge - 1));
                    let expected = std::iter::once(anchor)
                        .chain(edge..=target)
                        .map(|i| folder.join(format!("IMG_{:06}.png", i + 1)))
                        .collect::<Vec<_>>();
                    assert_eq!(v.grid.targets(&v.session), expected);
                    v.filter(format!("IMG_{:06}", target + 1));
                    assert_eq!(v.grid.targets(&v.session), &expected[expected.len() - 1..]);
                    v.filter(String::new());
                    assert_eq!(v.grid.targets(&v.session), expected);
                    println!(
                        "shift_loaded={} anchor={anchor} target={target}",
                        expected.len()
                    );
                    cx.notify();
                });
            });

            // Exercise the actual arrow bindings at three disjoint page edges.
            // No simulated frame is delivered until the pending choice is checked.
            for step in 0..3 {
                let first = edge - step * NEXT_PAGE;
                let superseded = step == 2;
                cx.update_window(win.into(), |_, window, cx| {
                    model.update(cx, |v, cx| {
                        v.run(&Command::Select(first), window, cx);
                        if step == 1 {
                            v.run(&Command::Loupe, window, cx);
                        }
                    });
                    window.draw(cx).clear(cx);
                    let v = model.read(cx);
                    assert_eq!(v.grid.shown, step == 0);
                    assert_eq!(v.session.selected, Some(first));
                    assert!(!v.session.loaded(first - 1));
                    assert!(v.grid.viewport.contains(&first));
                    assert_eq!(v.session.tiles()[v.grid.visible.start], first);
                })
                .map_err(|e| e.to_string())?;
                let started = std::time::Instant::now();
                press(&mut cx, "left")?;
                press(&mut cx, "left")?;
                cx.update_window(win.into(), |_, window, cx| {
                    let v = model.read(cx);
                    assert!(v.grid.pending_step.is_some());
                    assert_eq!(v.session.selected, Some(first));
                    assert_eq!(
                        v.grid.targets(&v.session),
                        [v.session.path(first).to_owned()]
                    );
                    window.simulate_next_frame(cx);
                    if superseded {
                        model.update(cx, |v, cx| v.run(&Command::Select(first + 1), window, cx));
                    }
                })
                .map_err(|e| e.to_string())?;
                wait(&mut cx, "navigation across missing page", |v| {
                    !v.library.busy
                        && v.grid.pending_step.is_none()
                        && v.session
                            .selected
                            .is_some_and(|i| v.grid.images.get(&i).is_some_and(Option::is_some))
                })?;
                let expected = if superseded { first + 1 } else { first - 2 };
                cx.update(|cx| {
                    let v = model.read(cx);
                    assert!(v.session.loaded(first - 2));
                    assert_eq!(v.session.selected, Some(expected));
                    let path = folder.join(format!("IMG_{:06}.png", expected + 1));
                    assert_eq!(v.grid.targets(&v.session), [path]);
                    assert!(v.grid.viewport.contains(&expected));
                    println!("page_step_ms={:.2} grid={} superseded={superseded} index={expected} loaded={}",
                        started.elapsed().as_secs_f64() * 1000., v.grid.shown, v.session.len());
                });
                if step == 1 {
                    capture(&mut cx, "filmstrip-page")?;
                }
            }
            press(&mut cx, "escape")?;

            if let Some(root) = std::env::var_os("OXY_GPUI_SWITCH_FIXTURE") {
                let root = std::fs::canonicalize(root).map_err(|e| e.to_string())?;
                switch_folders(&mut cx, win.into(), &model, &root)?;
            }
        }
        if stage == "tag-filter" {
            use crate::browsing::library::Operation;
            let root = profile.paths().data_dir.join("tag-photos");
            std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
            let root = root.canonicalize().map_err(|e| e.to_string())?;
            let coast = root.join("Coast");
            std::fs::create_dir(&coast).map_err(|e| e.to_string())?;
            let camera = coast.join("DSC00449.HIF");
            std::fs::copy(file.with_file_name("DSC00449.HIF"), &camera)
                .map_err(|e| e.to_string())?;
            for name in ["trip.png", "untagged.png", "other.png"] {
                RgbaImage::from_fn(160, 120, sample)
                    .save(root.join(name))
                    .map_err(|e| e.to_string())?;
            }
            let roots = app.library_service.add_root(&root)?;
            // Commit the nested snapshot, then leave the ordinary browser on its parent.
            // No thumbnail or metadata from the child is allowed to hide an admission bug.
            crate::browsing::library::page(
                &app,
                Operation::Resume(root.clone(), coast.clone()),
                128,
                Default::default(),
            )?;
            for (path, id) in [(camera.clone(), tag.id), (root.join("trip.png"), group.id)] {
                app.tags
                    .set_asset_tag(&[path], id, true)
                    .map_err(|e| e.to_string())?;
            }
            cx.update(|cx| {
                model.update(cx, |v, cx| {
                    v.library.roots = roots;
                    v.browse(Operation::Open(root.clone()), cx);
                });
            });
            let check_grid = |cx: &mut HeadlessAppContext,
                              active,
                              folders,
                              count|
             -> Result<(), String> {
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                loop {
                    cx.run_until_parked();
                    cx.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
                        .map_err(|e| e.to_string())?;
                    let ready = cx.update(|cx| {
                        let v = model.read(cx);
                        assert_eq!(v.catalog.active, active);
                        if active {
                            assert_eq!(v.browse_count(), 3);
                        }
                        v.grid.shown
                            && v.grid.folders.len() == folders
                            && v.session.visible.len() == count
                            && v.grid.images.values().flatten().count() == count
                    });
                    if ready {
                        break;
                    }
                    if std::time::Instant::now() >= deadline {
                        return Err(format!(
                            "Expected {folders} folders and {count} thumbnails in tag mode {active}"
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Ok(())
            };
            check_grid(&mut cx, false, 0, 3)?;
            capture(&mut cx, "browse-root")?;
            probe(&mut cx, "tab", 75., 56.)?;
            check_grid(&mut cx, true, 2, 0)?;
            cx.update(|cx| assert_eq!(model.read(cx).catalog.photo_count(), Some(2)));
            capture(&mut cx, "tag-home")?;
            click(&mut cx, 29., 168.)?;
            probe(&mut cx, "tree", 89., 196.)?;
            check_grid(&mut cx, true, 1, 0)?;
            cx.update(|cx| {
                let view = model.read(cx);
                assert_eq!(view.grid.folders[0].path, coast);
                assert_eq!(view.catalog.selected_tag_path(), Some("旅行|海岸"));
                assert_eq!(view.grid.requests, 0);
            });
            capture(&mut cx, "tag-folders")?;
            probe(&mut cx, "folder", 342., 210.)?;
            cx.update(|cx| assert_eq!(model.read(cx).grid.focused_folder, Some(0)));
            press(&mut cx, "space")?;
            check_grid(&mut cx, true, 0, 1)?;
            cx.update(|cx| assert_eq!(model.read(cx).session.path(0), camera));
            click(&mut cx, 89., 196.)?;
            check_grid(&mut cx, true, 1, 0)?;
            click(&mut cx, 342., 210.)?;
            cx.update(|cx| assert_eq!(model.read(cx).grid.focused_folder, Some(0)));
            press(&mut cx, "enter")?;
            check_grid(&mut cx, true, 0, 1)?;
            cx.update(|cx| assert_eq!(model.read(cx).session.path(0), camera));
            capture(&mut cx, "tag-selected")?;
            click(&mut cx, 342., 210.)?;
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                cx.run_until_parked();
                if cx.update(|cx| {
                    let v = model.read(cx);
                    v.grid.deferred_preview.is_some() && matches!(v.details, Some(Ok(_)))
                }) {
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    return Err("Tag selection did not load its inspector".into());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            capture(&mut cx, "tag-detail")?;
            let selection = cx.update(|cx| model.read(cx).count);
            press(&mut cx, "enter")?;
            cx.update(|cx| {
                let v = model.read(cx);
                assert!(!v.grid.shown && v.grid.deferred_preview.is_none());
                assert_eq!(
                    v.count, selection,
                    "opening a grid selection must retain its details"
                );
                assert!(matches!(v.details, Some(Ok(_))));
            });
            press(&mut cx, "g")?;
            // Locate must recover the clicked photo even when its root was parked.
            cx.update_window(win.into(), |_, window, cx| {
                model.update(cx, |view, cx| {
                    view.run(
                        &crate::shell::actions::Command::Catalog(
                            crate::browsing::catalog::Browse::Locate,
                        ),
                        window,
                        cx,
                    );
                });
            })
            .map_err(|e| e.to_string())?;
            check_grid(&mut cx, false, 0, 1)?;
            cx.update(|cx| assert_eq!(model.read(cx).session.current(), Some(camera.as_path())));
            capture(&mut cx, "located")?;
            cx.update(|cx| {
                model.update(cx, |v, cx| {
                    v.browse(Operation::Open(root.clone()), cx);
                });
            });
            check_grid(&mut cx, false, 0, 3)?;
            click(&mut cx, 75., 56.)?;
            check_grid(&mut cx, true, 0, 1)?;
            click(&mut cx, 85., 168.)?;
            check_grid(&mut cx, true, 2, 0)?;
            click(&mut cx, 899., 110.)?;
            cx.advance_clock(Duration::from_millis(250));
            cx.run_until_parked();
            capture(&mut cx, "tag-layout")?;
            click(&mut cx, 893., 170.)?;
            check_grid(&mut cx, true, 1, 0)?;
            click(&mut cx, 342., 210.)?;
            pointer(&mut cx, 342., 210., None, 2)?;
            check_grid(&mut cx, true, 1, 1)?;
            capture(&mut cx, "tag-mixed")?;
            press(&mut cx, "right")?;
            cx.update(|cx| assert_eq!(model.read(cx).grid.focused_folder, Some(0)));
            press(&mut cx, "right")?;
            cx.update(|cx| {
                assert_eq!(
                    model.read(cx).session.current(),
                    Some(root.join("trip.png").as_path())
                );
            });
            click(&mut cx, 261., 112.)?;
            check_grid(&mut cx, true, 1, 0)?;
            click(&mut cx, 75., 23.)?;
            check_grid(&mut cx, false, 0, 3)?;
            cx.update(|cx| assert_eq!(model.read(cx).library.directory.as_ref(), Some(&root)));
            click(&mut cx, 75., 56.)?;
            check_grid(&mut cx, true, 1, 0)?;
            click(&mut cx, 190., 650.)?;
            let deadline = std::time::Instant::now() + Duration::from_secs(12);
            loop {
                cx.run_until_parked();
                let status = app.tag_scan.status();
                if status.processed > 0 && !status.running {
                    assert_eq!(status.failed, 0);
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    return Err(format!("Scan did not finish: {status:?}"));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            cx.update_window(win.into(), |_, w, cx| w.draw(cx).clear(cx))
                .map_err(|e| e.to_string())?;
            capture(&mut cx, "tag-scan")?;
            click(&mut cx, 75., 23.)?;
            check_grid(&mut cx, false, 0, 3)?;
            cx.update(|cx| assert_eq!(model.read(cx).library.directory.as_ref(), Some(&root)));
        }
        if matches!(stage, "folders" | "folders-compact" | "tags") {
            use gpui_kit::component::scroll::ScrollbarHandle;
            // Tauri layout in logical pixels, including the 175% text fixture.
            let (scroll, x, y, rows) = cx.update(|cx| {
                let view = model.read(cx);
                match stage {
                    "tags" => (
                        view.catalog.tree_scroll(cx),
                        15.,
                        155.,
                        view.catalog.visible_nodes(),
                    ),
                    _ => {
                        let outline = view.library.outline.as_ref().unwrap();
                        let (x, y) = if stage == "folders-compact" {
                            (8., 110.)
                        } else {
                            (12., 106.)
                        };
                        (outline.scroll(cx), x, y, outline.rows.len())
                    }
                }
            });
            assert_eq!(
                scroll.viewport_bounds().origin,
                gpui::point(px(x), px(y)),
                "{stage} origin"
            );
            let state = scroll.0.borrow();
            assert_eq!(
                state.last_item_size.as_ref().unwrap().contents.height,
                px(30. * rows as f32),
                "{stage} row height"
            );
        }
        if stage == "folders-compact" {
            // The last action must remain reachable at 175% text without activating it.
            context_menu(&mut cx, 91., 125.)?;
            press(&mut cx, "up")?;
            capture(&mut cx, "folder-menu-large")?;
            let menu = cx
                .capture_screenshot(win.into())
                .map_err(|e| e.to_string())?;
            // Both the trash icon and its label should paint in the danger color
            // over the neutral sidebar, even if the menu shifts up to fit.
            for lane in [100..134, 140..188] {
                assert!(
                    menu.enumerate_pixels().any(|(x, _, pixel)| {
                        let [r, g, b, _] = pixel.0;
                        lane.contains(&((x as f32 / scale) as u32)) && r > 200 && g < 175 && b < 175
                    }),
                    "Missing destructive menu content in {lane:?}"
                );
            }
            press(&mut cx, "escape")?;
        }
        if stage == "tags" {
            cx.update(|cx| {
                let catalog = &model.read(cx).catalog;
                assert_eq!(catalog.visible_nodes(), 3);
                assert_eq!(catalog.photo_count(), Some(2));
            });
            click(&mut cx, 29., 168.)?;
            cx.update(|cx| assert_eq!(model.read(cx).catalog.visible_nodes(), 2));
            // Focus the tree in its leading inset, outside both Kit buttons.
            // A disclosure must not send the next arrow key to the photo grid.
            click(&mut cx, 16., 170.)?;
            press(&mut cx, "down")?;
            press(&mut cx, "right")?;
            cx.update(|cx| assert_eq!(model.read(cx).catalog.visible_nodes(), 3));
            capture(&mut cx, "tag-tree-focus")?;
            press(&mut cx, "left")?;
            cx.update(|cx| assert_eq!(model.read(cx).catalog.visible_nodes(), 2));
        }
        if stage == "result" {
            use gpui_kit::component::WindowExt;
            cx.update_window(win.into(), |_, window, cx| window.clear_notifications(cx))
                .map_err(|e| e.to_string())?;
            cx.advance_clock(Duration::from_millis(300));
            cx.run_until_parked();
            cx.update_window(win.into(), |_, window, cx| {
                assert!(window.notifications(cx).is_empty());
            })
            .map_err(|e| e.to_string())?;
        }
        if stage == "folders" {
            use gpui_kit::component::{
                ActiveTheme, Theme,
                scroll::{ScrollbarHandle, ScrollbarMode},
            };
            let folders =
                cx.update(|cx| model.read(cx).library.outline.as_ref().unwrap().scroll(cx));
            let viewport = folders.viewport_bounds();
            let x = f32::from(viewport.origin.x) as u32;
            let y = f32::from(viewport.origin.y) as u32;
            // Sample the blank leading inset, away from glyphs and antialiased edges.
            let height = f32::from(Density::Standard.sidebar_row()) as u32;
            let center = y + height / 2;
            let selected = image.get_pixel(x + 4, center);
            let rest = image.get_pixel(x + 4, center + height);
            assert_eq!(image.get_pixel(x, y), rest, "rounded selection corner");
            move_to(&mut cx, (x + 80) as f32, (center + height) as f32)?;
            let hover = cx
                .capture_screenshot(win.into())
                .map_err(|e| e.to_string())?;
            let fill = hover.get_pixel(x + 4, center + height);
            // Hover should be halfway between the sidebar and selection, allowing
            // for rounding when the GPU composites into an 8-bit surface.
            let midpoint = u16::from(rest[0]) + u16::from(selected[0]);
            assert!(
                rest[0] < fill[0] && (2 * u16::from(fill[0])).abs_diff(midpoint) <= 2,
                "distinct row fills"
            );
            assert_eq!(hover.get_pixel(x + 4, center), selected);
            capture(&mut cx, "folders-hover")?;
            move_to(&mut cx, 300., 400.)?;
            let leave = cx
                .capture_screenshot(win.into())
                .map_err(|e| e.to_string())?;
            assert_eq!(leave.get_pixel(x + 4, center + height), rest);
            assert_eq!(leave.get_pixel(x + 4, center), selected);

            // Force a visible track for the click, independent of OS auto-hide.
            let mode = cx.update(|cx| {
                let mode = cx.theme().scrollbar_mode;
                Theme::set_scrollbar_mode(ScrollbarMode::Always, cx);
                model.update(cx, |view, cx| {
                    view.library
                        .roots
                        .extend((0..40).map(|i| format!("Album {i}").into()));
                    cx.notify();
                });
                mode
            });
            cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                .map_err(|e| e.to_string())?;
            assert_eq!(folders.is_scrolled_to_end(), Some(false));
            let viewport = folders.viewport_bounds();
            click(
                &mut cx,
                f32::from(viewport.right()) - 8.,
                f32::from(viewport.bottom()) - 8.,
            )?;
            assert_eq!(
                folders.is_scrolled_to_end(),
                Some(true),
                "folder scrollbar track"
            );
            cx.update(|cx| Theme::set_scrollbar_mode(mode, cx));
        }
        if stage == "filmstrip" {
            use gpui::{PlatformInput, ScrollDelta, ScrollEvent, point};
            // Start an actual ARW Full before dispatching the wheel events.
            // Keep the receiver pending until the headless executor runs.
            let (active, started, zoom) = cx.update(|cx| {
                model.update(cx, |view, cx| {
                    assert_eq!(view.session.current(), Some(file.as_path()));
                    view.load(1, cx);
                    let started = std::time::Instant::now();
                    let updates = view.services.full_with(view.loupe_options(), None);
                    view.receive_full(started, updates, cx);
                    assert!(!view.loupe.done);
                    (view.count, started, view.loupe.factor)
                })
            });
            let mut scroll = |delta| -> Result<_, String> {
                send(
                    &mut cx,
                    PlatformInput::Scroll(ScrollEvent {
                        position: point(px(527.), px(554.)),
                        delta,
                        ..Default::default()
                    }),
                )?;
                Ok(cx.update(|cx| {
                    let view = model.read(cx);
                    assert_eq!(view.session.selected, Some(1));
                    assert_eq!(view.count, active);
                    assert_eq!(view.loupe.started, Some(started));
                    assert_eq!(view.loupe.factor, zoom);
                    view.grid.visible.clone()
                }))
            };
            let right = scroll(ScrollDelta::Lines(point(0., -20.)))?;
            assert!(
                right.start > 0 && right.len() < 10,
                "wheel over filmstrip: {right:?}"
            );
            assert_eq!(scroll(ScrollDelta::Lines(point(0., 20.)))?.start, 0);
            assert!(scroll(ScrollDelta::Pixels(point(px(0.), px(-300.))))?.start > 0);
            assert_eq!(
                scroll(ScrollDelta::Pixels(point(px(300.), px(0.))))?.start,
                0
            );
            let end = scroll(ScrollDelta::Lines(point(0., -300.)))?;
            assert_eq!(end.end, 20);
            wait(&mut cx, "Full during independent filmstrip scroll", |v| {
                v.loupe.done
            })?;
            cx.update(|cx| {
                let view = model.read(cx);
                assert_eq!(view.count, active);
                assert_eq!(view.loupe.started, Some(started));
                assert!(view.loupe.error.is_none() && !view.loupe.tiles.is_empty());
            });
            // The former next-button area now belongs to the last thumbnail.
            click(&mut cx, 745., 554.)?;
            cx.update(|cx| assert_eq!(model.read(cx).session.selected, Some(19)));
            press(&mut cx, "left")?;
            cx.update(|cx| assert_eq!(model.read(cx).session.selected, Some(18)));
            press(&mut cx, "right")?;
            cx.update(|cx| assert_eq!(model.read(cx).session.selected, Some(19)));
            // Navigate and dispatch to the still-drawn stage before a new
            // layout. The incoming loupe has neither dimensions nor pixels.
            cx.update_window(win.into(), |_, window, cx| {
                let view = model.read(cx);
                let left = view
                    .layout
                    .columns(window.viewport_size().width.into())
                    .left;
                let (w, h) = view.loupe.viewport;
                assert!(w > 160. && h > 120.);
                let position = point(
                    px(left + w / 2. + 80.),
                    px(crate::ui::tokens::HEADER + h / 2. - 60.),
                );
                model.update(cx, |view, cx| view.load(18, cx));
                window.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position,
                        delta: ScrollDelta::Lines(point(0., 4.)),
                        ..Default::default()
                    }),
                    cx,
                );
                let view = model.read(cx);
                assert!(view.zoom && view.photo.is_none());
                assert_eq!(view.loupe.zoom_anchor, (80., -60.));
            })
            .map_err(|e| e.to_string())?;
        }
        if stage == "filmstrip"
            && let Some(path) = std::env::var_os("OXY_GPUI_STANDALONE_JPEG")
        {
            use crate::shell::actions::Command;
            let path = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
            win.update(&mut cx, |_, window, cx| {
                model.update(cx, |view, cx| {
                    view.clear_folder(cx);
                    view.library = Default::default();
                    view.grid.shown = false;
                    view.add(vec![path], cx);
                    view.run(&Command::Actual, window, cx);
                });
            })
            .map_err(|e| e.to_string())?;
            wait(&mut cx, "Standalone JPEG", |view| {
                view.photo.is_some() && view.loupe.done
            })?;
            let (id, tile) = cx.update(|cx| {
                let view = model.read(cx);
                assert!(view.zoom && view.loupe.error.is_none());
                assert!(view.loupe.original && view.loupe.interim.is_none());
                (view.count, Arc::downgrade(&view.loupe.tiles[0].image))
            });
            for (command, zoom) in [(Command::Fit, false), (Command::Actual, true)] {
                let pan = cx
                    .update_window(win.into(), |_, window, cx| {
                        model.update(cx, |view, cx| view.run(&command, window, cx));
                        // Send the pan to the Fit layer before Actual draws.
                        let loupe = &model.read(cx).loupe;
                        let width = loupe.size.unwrap().0 as f32 / window.scale_factor();
                        if zoom && width >= loupe.viewport.0 + 16. {
                            window.dispatch_event(
                                gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                                    position: gpui::point(px(480.), px(280.)),
                                    delta: gpui::ScrollDelta::Pixels(gpui::point(px(8.), px(0.))),
                                    touch_phase: gpui::TouchPhase::Started,
                                    ..Default::default()
                                }),
                                cx,
                            );
                            8.
                        } else {
                            0.
                        }
                    })
                    .map_err(|e| e.to_string())?;
                cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                    .map_err(|e| e.to_string())?;
                cx.update(|cx| {
                    let view = model.read(cx);
                    assert_eq!((view.count, view.zoom), (id, zoom));
                    assert_eq!(view.loupe.offset, (pan, 0.));
                    assert!(tile.ptr_eq(&Arc::downgrade(&view.loupe.tiles[0].image)));
                });
            }
        }
        if stage == "camera-loading" {
            // A selected thumbnail and EXIF can arrive before the large preview.
            loading_inspector =
                Some(image::imageops::crop_imm(&image, 940, 10, 250, 450).to_image());
            click(&mut cx, 589., 549.)?;
            cx.update(|cx| {
                let view = model.read(cx);
                assert!(view.photo.is_none() && view.zoom && view.loupe.ratio > view.loupe.fit);
            });
            press(&mut cx, "-")?;
            cx.update(|cx| {
                let view = model.read(cx);
                assert!((view.loupe.ratio - view.loupe.fit).abs() < 0.0001);
            });
            press(&mut cx, "space")?;
            cx.update(|cx| assert_eq!(model.read(cx).loupe.factor, 0.2));
            press(&mut cx, "space")?;
            cx.update(|cx| assert_eq!(model.read(cx).loupe.factor, 1.));
        }
        if stage == "camera" {
            let inspector = image::imageops::crop_imm(&image, 940, 10, 250, 450).to_image();
            assert!(
                loading_inspector.take().as_ref() == Some(&inspector),
                "EXIF panel changed when the preview arrived"
            );
            cx.update(|cx| assert!(model.read(cx).zoom, "preview reset pending zoom"));
            let before = cx.update(|cx| model.read(cx).loupe.offset.0);
            // Drag from the centered portrait thumbnail, not the panel padding.
            pointer(&mut cx, 837., 455., Some(847.), 1)?;
            cx.update(|cx| {
                let view = model.read(cx);
                assert!(
                    view.loupe.offset.0 < before - 100.,
                    "Navigator did not pan the magnified photo in the expected direction"
                );
                assert_eq!(view.session.selected, Some(1));
            });
            // Compare the zoom readout itself, away from the trigger and the
            // panel. An open popover must keep its parent toolbar painted.
            let readout = |cx: &mut HeadlessAppContext| -> Result<_, String> {
                let frame = cx
                    .capture_screenshot(win.into())
                    .map_err(|e| e.to_string())?;
                Ok(image::imageops::crop_imm(&frame, 535, 540, 40, 18).to_image())
            };
            let shown = readout(&mut cx)?;
            move_to(&mut cx, 655., 549.)?;
            click(&mut cx, 655., 549.)?;
            click(&mut cx, 800., 442.)?;
            cx.update(|cx| assert!(model.read(cx).layout.auto_hide));
            move_to(&mut cx, 730., 539.)?;
            click(&mut cx, 730., 539.)?;
            cx.update(|cx| {
                assert_eq!(
                    model.read(cx).layout.navigator_corner,
                    crate::loupe::Corner::TopLeft
                );
            });
            assert!(
                readout(&mut cx)? == shown,
                "Toolbar disappeared over its settings"
            );
            capture(&mut cx, "loupe-options")?;
            press(&mut cx, "escape")?;
            cx.update(|cx| assert!(model.read(cx).zoom, "Escape reached the photo"));
            move_to(&mut cx, 440., 320.)?;
            assert!(
                readout(&mut cx)? != shown,
                "Toolbar remained visible after dismissal"
            );
            // Approach from the filmstrip and cross the zoom-in button in both
            // directions. The toolbar must stay visible over its children too.
            for (x, y) in [
                (592., 569.),
                (592., 549.),
                (592., 521.),
                (592., 549.),
                (627., 549.),
                (655., 549.),
            ] {
                move_to(&mut cx, x, y)?;
                assert!(readout(&mut cx)? == shown, "Toolbar hidden at ({x}, {y})");
            }
            click(&mut cx, 655., 549.)?;
            move_to(&mut cx, 800., 442.)?;
            assert!(
                readout(&mut cx)? == shown,
                "Toolbar disappeared on entering the panel"
            );
            click(&mut cx, 800., 442.)?;
            click(&mut cx, 875., 539.)?;
            click(&mut cx, 440., 320.)?;
            cx.update(|cx| {
                let view = model.read(cx);
                assert!(!view.layout.auto_hide);
                assert_eq!(
                    view.layout.navigator_corner,
                    crate::loupe::Corner::BottomRight
                );
            });
            press(&mut cx, "space")?;
        }
        if stage == "guide-inspector" {
            let scroll = |cx: &mut HeadlessAppContext, x, y| -> Result<(), String> {
                send(
                    cx,
                    gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                        position: gpui::point(px(480.), px(280.)),
                        delta: gpui::ScrollDelta::Pixels(gpui::point(px(x), px(y))),
                        touch_phase: gpui::TouchPhase::Started,
                        ..Default::default()
                    }),
                )
            };
            scroll(&mut cx, 1., 600.)?;
            let enlarged = cx.update(|cx| model.read(cx).loupe.factor);
            scroll(&mut cx, 0., -100.)?;
            let offset = cx.update(|cx| {
                let view = model.read(cx);
                assert!(
                    view.zoom && view.loupe.factor > view.loupe.fit,
                    "pixel wheel zoom in"
                );
                assert!(view.loupe.factor < enlarged, "pixel wheel zoom out");
                view.loupe.offset
            });
            pointer(&mut cx, 480., 280., Some(430.), 1)?;
            cx.update(|cx| {
                let view = model.read(cx);
                assert!(view.loupe.offset.0 < offset.0, "drag pans the zoomed photo");
                assert_eq!(view.session.selected, Some(1));
            });
            // The synthetic chart has no file. Even when preview decoding
            // fails, the independent details lane must settle for this selection.
            scroll(&mut cx, 80., 0.)?;
            cx.update(|cx| assert_eq!(model.read(cx).session.selected, Some(1)));
            press(&mut cx, "left")?;
            cx.update(|cx| {
                let view = model.read(cx);
                assert_eq!(view.session.selected, Some(0));
                assert!(view.photo.is_none() && view.details.is_none());
            });
            let start = std::time::Instant::now();
            loop {
                cx.run_until_parked();
                if cx.update(|cx| {
                    let view = model.read(cx);
                    view.error.is_some() && matches!(view.details, Some(Err(_))) && !view.can_zoom()
                }) {
                    break;
                }
                if start.elapsed() > Duration::from_secs(5) {
                    return Err("Missing photo left the preview or inspector pending".into());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            press(&mut cx, "right")?;
            cx.update(|cx| assert_eq!(model.read(cx).session.selected, Some(1)));
        }
        if stage == "general" {
            probe(&mut cx, "pref", 200., 156.)?;
            cx.update(|cx| assert_eq!(model.read(cx).settings.page, Section::Display));
            // Hit the padded track, drag the thumb and then use the keyboard.
            // Each action must reach the same live preference, even at the limits.
            let bounds = cx.update(|cx| model.read(cx).settings.slider_bounds(cx));
            assert_eq!(bounds.size.height, px(4.));
            let y = f32::from(bounds.center().y);
            let x = f32::from(bounds.center().x);
            let end = f32::from(bounds.right());
            click(&mut cx, x, y + 8.)?;
            cx.update(|cx| assert_eq!(model.read(cx).layout.sensitivity, 225));
            pointer(&mut cx, x, y, Some(end), 1)?;
            cx.update(|cx| assert_eq!(model.read(cx).layout.sensitivity, 400));
            for (key, value) in [("left", 375), ("home", 50), ("right", 75), ("end", 400)] {
                press(&mut cx, key)?;
                cx.update(|cx| assert_eq!(model.read(cx).layout.sensitivity, value, "{key}"));
            }
            click(&mut cx, x, y)?;
            press(&mut cx, "left")?;
            capture(&mut cx, "zoom-slider")?;
            press(&mut cx, "tab")?;
            capture(&mut cx, "switch-focus")?;
            let before = cx.update(|cx| model.read(cx).layout.wheel_zoom);
            press(&mut cx, "space")?;
            cx.update(|cx| assert_ne!(model.read(cx).layout.wheel_zoom, before));
            click(&mut cx, f32::from(bounds.left()) - 40., y + 44.)?;
            cx.update(|cx| assert_eq!(model.read(cx).layout.wheel_zoom, before));
            let opacity = cx.update(|cx| model.read(cx).settings.opacity_bounds(cx));
            click(
                &mut cx,
                f32::from(opacity.center().x),
                f32::from(opacity.center().y),
            )?;
            cx.update(|cx| assert_eq!(model.read(cx).layout.video_controls_opacity, 55));
            press(&mut cx, "right")?;
            cx.update(|cx| assert_eq!(model.read(cx).layout.video_controls_opacity, 56));
            click(&mut cx, 200., 129.)?;
            cx.update(|cx| assert_eq!(model.read(cx).settings.page, Section::General));
            click(&mut cx, 1038., 352.)?;
            cx.update(|cx| assert_eq!(model.read(cx).layout.font_percent, 125));
            press(&mut cx, "down")?;
            cx.update(|cx| assert_eq!(model.read(cx).layout.font_percent, 100));
            click(&mut cx, 200., 129.)?;
            press(&mut cx, "down")?;
            cx.update(|cx| assert_eq!(model.read(cx).settings.page, Section::General));
            press(&mut cx, "enter")?;
            cx.update(|cx| assert_eq!(model.read(cx).settings.page, Section::Display));
            click(&mut cx, 35., 30.)?;
            cx.update_window(win.into(), |_, window, cx| {
                let view = model.read(cx);
                assert!(view.settings.open && view.modal_focus.contains_focused(window, cx));
            })
            .map_err(|e| e.to_string())?;
            press(&mut cx, "escape")?;
            cx.update(|cx| assert!(!model.read(cx).settings.open));
        }
        if stage == "media" {
            let initial = cx.update(|cx| model.read(cx).layout.prefetch);
            let bounds = cx.update(|cx| model.read(cx).settings.slider_bounds(cx));
            let y = f32::from(bounds.center().y);
            click(&mut cx, f32::from(bounds.center().x), y)?;
            cx.update(|cx| assert_eq!(model.read(cx).layout.prefetch, 10));
            press(&mut cx, "right")?;
            cx.update(|cx| assert_eq!(model.read(cx).layout.prefetch, 11));
            capture(&mut cx, "prefetch-slider")?;
            press(&mut cx, "home")?;
            cx.update(|cx| assert_eq!(model.read(cx).layout.prefetch, 0));
            for _ in 0..initial {
                press(&mut cx, "right")?;
            }
            cx.update(|cx| assert!(model.read(cx).settings.cache_limit_valid()));
            click(&mut cx, 690., 312.)?;
            press(
                &mut cx,
                if cfg!(target_os = "macos") {
                    "cmd-a"
                } else {
                    "ctrl-a"
                },
            )?;
            press(&mut cx, "backspace")?;
            cx.update(|cx| assert!(!model.read(cx).settings.cache_limit_valid()));
            capture(&mut cx, "cache-invalid")?;
            press(
                &mut cx,
                if cfg!(target_os = "macos") {
                    "cmd-z"
                } else {
                    "ctrl-z"
                },
            )?;
            cx.update(|cx| assert!(model.read(cx).settings.cache_limit_valid()));
        }
        if stage == "keys" {
            let first_slot = (580., 239.);
            probe(&mut cx, "key", first_slot.0, first_slot.1)?;
            cx.update(|cx| assert_eq!(model.read(cx).bindings.capture, Some((0, 0))));
            click(&mut cx, first_slot.0, first_slot.1)?;
            cx.update(|cx| assert!(model.read(cx).bindings.capture.is_none()));
            click(&mut cx, first_slot.0, first_slot.1)?;
            press(&mut cx, "right")?;
            cx.update(|cx| assert!(model.read(cx).bindings.capture.is_none()));
            capture(&mut cx, "shortcut-conflict")?;
            click(&mut cx, first_slot.0, first_slot.1)?;
            cx.update(|cx| assert_eq!(model.read(cx).bindings.capture, Some((0, 0))));
            press(&mut cx, "escape")?;
            cx.update(|cx| {
                let view = model.read(cx);
                assert!(view.bindings.capture.is_none() && view.settings.open);
            });
        }
        if stage == "large-settings" {
            click(&mut cx, 145., 310.)?;
            cx.update(|cx| assert!(model.read(cx).layout.chinese, "language click"));
            press(&mut cx, "right")?;
            cx.update(|cx| assert!(!model.read(cx).layout.chinese, "language arrow"));
        }
        if stage == "compact" {
            let initial = cx.update(|cx| std::mem::discriminant(&model.read(cx).layout.direction));
            click(&mut cx, 555., 74.)?;
            if let Some(dir) = std::env::var_os("OXY_GPUI_SNAPSHOTS") {
                cx.capture_screenshot(win.into())
                    .map_err(|e| e.to_string())?
                    .save(std::path::PathBuf::from(dir).join("gpui-compact-menu.png"))
                    .map_err(|e| e.to_string())?;
            }
            // Up wraps to the last menu item, the compact reverse-order action.
            for key in ["up", "enter"] {
                cx.update_window(win.into(), |_, window, cx| {
                    window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
                })
                .map_err(|e| e.to_string())?;
            }
            cx.update(|cx| {
                assert_ne!(
                    std::mem::discriminant(&model.read(cx).layout.direction),
                    initial
                );
            });
        } else if stage == "grid" {
            let file = data.join("input.toml");
            let original = std::fs::read_to_string(&file).map_err(|e| e.to_string())?;
            let changes = cx.update(|cx| {
                model.update(cx, |view, cx| {
                    let updates = view.services.changes.clone();
                    cx.spawn(async move |this, cx| {
                        while updates.recv().await.is_ok() {
                            if this.update(cx, crate::Viewer::apply_changes).is_err() {
                                break;
                            }
                        }
                    })
                })
            });
            std::fs::write(&file, "[grid]\ne = false\nv = 'invalid'").map_err(|e| e.to_string())?;
            wait(&mut cx, "rejected shortcuts", |v| {
                !v.input_config.issues.is_empty()
            })?;
            // The valid-looking e = false must not replace the previous bindings.
            // Override the built-in Loupe action, then restore both panels.
            for visible in [false, true] {
                press(&mut cx, "e")?;
                cx.update(|cx| {
                    let v = model.read(cx);
                    assert!(v.grid.shown);
                    assert_eq!((v.layout.sidebar, v.layout.inspector), (visible, visible));
                });
            }
            std::fs::write(&file, "[grid]\np = 'ui.toggleSidebar'").map_err(|e| e.to_string())?;
            wait(&mut cx, "new shortcuts", |v| {
                v.input_config.issues.is_empty() && v.input_config.bindings.len() == 1
            })?;
            for visible in [false, true] {
                press(&mut cx, "p")?;
                cx.update(|cx| assert_eq!(model.read(cx).layout.sidebar, visible));
            }
            std::fs::write(&file, original).map_err(|e| e.to_string())?;
            wait(&mut cx, "restored shortcuts", |v| {
                v.input_config.bindings.len() == 3
            })?;
            drop(changes);
            // The first photo is not selected. Copy its path through the Kit menu,
            // skipping the separator after Open with, without changing selection.
            cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new())));
            context_menu(&mut cx, 320., 174.)?;
            press(&mut cx, "down")?;
            capture(&mut cx, "photo-menu-apps")?;
            press(&mut cx, "down")?;
            capture(&mut cx, "photo-menu-copy")?;
            press(&mut cx, "enter")?;
            cx.update(|cx| {
                assert_eq!(
                    cx.read_from_clipboard()
                        .and_then(|item| item.text())
                        .as_deref(),
                    Some("chart.png")
                );
                assert_eq!(model.read(cx).session.selected, Some(1));
            });
            probe(&mut cx, "mode", 870., 26.)?;
            cx.update(|cx| assert!(!model.read(cx).grid.shown, "Loupe button"));
            click(&mut cx, 842., 26.)?;
            cx.update(|cx| assert!(model.read(cx).grid.shown, "Grid button"));
            // Clicking the third star twice sets then clears the filter.
            click(&mut cx, 562., 74.)?;
            cx.update(|cx| assert_eq!(model.read(cx).session.filters.minimum, 3));
            click(&mut cx, 562., 74.)?;
            cx.update(|cx| assert_eq!(model.read(cx).session.filters.minimum, 0));
            // Toggling filters must not edit the selected photo.
            for (x, colors, flags) in [(632., 1, 0), (789., 1, 1), (632., 0, 1), (789., 0, 0)] {
                if colors == 1 && flags == 0 {
                    probe(&mut cx, "color", x, 74.)?;
                } else if colors == 1 && flags == 1 {
                    probe(&mut cx, "flag", x, 74.)?;
                } else {
                    click(&mut cx, x, 74.)?;
                }
                cx.update(|cx| {
                    let view = model.read(cx);
                    let filters = &view.session.filters;
                    assert_eq!((filters.colors.len(), filters.picks.len()), (colors, flags));
                    assert!(!view.management.saving);
                });
            }
            for (start, end, expected) in [
                (240., 286., (286., 266.)),
                (286., 240., (240., 266.)),
                (934., 888., (240., 312.)),
                (888., 934., (240., 266.)),
            ] {
                pointer(&mut cx, start, 200., Some(end), 1)?;
                cx.update(|cx| {
                    let cols = model.read(cx).layout.columns(width);
                    assert_eq!(
                        (cols.left, cols.right),
                        expected,
                        "divider {start} to {end}"
                    );
                });
            }
        } else if stage == "settings" {
            // Shift-Tab reveals the lower controls. A wheel over the page
            // should restore its heading without moving the compact tabs.
            cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                .map_err(|e| e.to_string())?;
            let focused = cx
                .capture_screenshot(win.into())
                .map_err(|e| e.to_string())?;
            let heading =
                |frame: &RgbaImage| image::imageops::crop_imm(frame, 48, 290, 250, 80).to_image();
            assert!(
                heading(&focused) != heading(&image),
                "Tab did not reveal the focused setting"
            );
            send(
                &mut cx,
                gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                    position: gpui::point(px(280.), px(250.)),
                    delta: gpui::ScrollDelta::Lines(gpui::point(0., 30.)),
                    ..Default::default()
                }),
            )?;
            let restored = cx
                .capture_screenshot(win.into())
                .map_err(|e| e.to_string())?;
            assert!(
                heading(&restored) == heading(&image),
                "Wheel did not restore the settings heading"
            );
            let tabs =
                |frame: &RgbaImage| image::imageops::crop_imm(frame, 40, 150, 1030, 100).to_image();
            assert!(
                tabs(&focused) == tabs(&restored),
                "Scrolling moved the settings tabs"
            );
            click(&mut cx, 498., 270.)?;
            click(&mut cx, 179., 96.)?;
            cx.update(|cx| {
                let view = model.read(cx);
                assert!(
                    !view.layout.wheel_zoom,
                    "Kit switch did not change zoom preference"
                );
                assert_eq!(
                    view.settings.page,
                    Section::Media,
                    "Kit tab did not open Media"
                );
            });
        }
        if stage == "settings" {
            cx.update_window(win.into(), |_, window, cx| {
                assert!(
                    model.read(cx).modal_focus.contains_focused(window, cx),
                    "Page change lost modal focus"
                );
            })
            .map_err(|e| e.to_string())?;
            // Base tabs move focus separately from activating a page.
            for (key, expected) in [
                ("left", Section::Media),
                ("enter", Section::Display),
                ("end", Section::Display),
                ("space", Section::About),
                ("home", Section::About),
                ("enter", Section::General),
            ] {
                press(&mut cx, key)?;
                cx.update(|cx| {
                    assert_eq!(model.read(cx).settings.page, expected, "settings tab {key}");
                });
            }
        }
        if matches!(stage, "settings" | "keys" | "actions") {
            cx.update_window(win.into(), |_, window, cx| {
                window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
            })
            .map_err(|e| e.to_string())?;
            cx.update_window(win.into(), |_, window, cx| {
                let view = model.read(cx);
                assert!(
                    !view.settings.open && !view.operations.open,
                    "Escape did not close {stage}"
                );
                assert!(
                    view.focus.is_focused(window),
                    "Escape should return focus to the workspace"
                );
            })
            .map_err(|e| e.to_string())?;
        }
        if stage == "mixed" {
            use crate::inspector::management::TagOrder;
            move_to(&mut cx, width - 48., 535.)?;
            capture(&mut cx, "quick-add")?;
            click(&mut cx, width - 48., 535.)?;
            cx.update(|cx| assert!(model.read(cx).management.picker.is_some()));
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                cx.run_until_parked();
                if cx.update(|cx| {
                    model
                        .read(cx)
                        .management
                        .picker
                        .as_ref()
                        .unwrap()
                        .candidate_count()
                        == 2
                }) {
                    break;
                }
                if std::time::Instant::now() >= deadline {
                    return Err("Tag picker failed to load".into());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            move_to(&mut cx, 982., 640.)?;
            capture(&mut cx, "tag-editor")?;
            cx.update_window(win.into(), |_, window, cx| {
                let picker = model.read(cx).management.picker.as_ref().unwrap();
                assert!(gpui::Focusable::focus_handle(&picker.search, cx).is_focused(window));
            })
            .map_err(|e| e.to_string())?;
            click(&mut cx, width - 61., 570.)?;
            capture(&mut cx, "tag-settings")?;
            click(&mut cx, 1034., 603.)?;
            cx.run_until_parked();
            cx.update(|cx| {
                assert_eq!(model.read(cx).layout.tag_order, TagOrder::Recent);
                assert!(model.read(cx).management.picker.is_some());
            });
            move_to(&mut cx, width - 33., 639.)?;
            capture(&mut cx, "tag-recent")?;
            click(&mut cx, width - 33., 639.)?;
            capture(&mut cx, "tag-menu")?;
            press(&mut cx, "escape")?;
            cx.update(|cx| assert!(model.read(cx).management.picker.is_some()));
            win.update(&mut cx, |_, window, cx| {
                use gpui::EntityInputHandler;
                let input = model
                    .read(cx)
                    .management
                    .picker
                    .as_ref()
                    .unwrap()
                    .search
                    .clone();
                input.update(cx, |s, cx| {
                    s.replace_text_in_range(None, "旅行 / 山景", window, cx);
                });
            })
            .map_err(|e| e.to_string())?;
            cx.run_until_parked();
            move_to(&mut cx, 966., 570.)?;
            capture(&mut cx, "tag-create")?;
            cx.update(|cx| {
                let view = model.read(cx);
                assert_eq!(
                    view.management
                        .picker
                        .as_ref()
                        .unwrap()
                        .search
                        .read(cx)
                        .value(),
                    "旅行 / 山景"
                );
                assert_eq!(
                    view.management.picker.as_ref().unwrap().candidate_count(),
                    0
                );
            });
            press(&mut cx, "escape")?;
            cx.update(|cx| assert!(model.read(cx).management.picker.is_none()));
        }
        if stage == "filters" {
            for active in [true, false] {
                click(&mut cx, 26., 650.)?;
                cx.update(|cx| {
                    assert_eq!(
                        model.read(cx).session.filters.tags.contains(&tag.id),
                        active
                    );
                });
            }
        }
        if stage == "tokens" {
            win.update(&mut cx, |_, w, cx| {
                model.update(cx, |v, cx| {
                    v.filter(String::new());
                    v.focus_editor(w, cx);
                });
            })
            .map_err(|e| e.to_string())?;
            press(&mut cx, "backspace")?;
            cx.update(|cx| {
                let v = model.read(cx);
                assert_eq!(v.management.search.pending_token, Some(tag.id));
                assert_eq!(v.session.filters.tags, [tag.id]);
            });
            press(&mut cx, "backspace")?;
            cx.update(|cx| assert!(model.read(cx).session.filters.tags.is_empty()));
        }
        if stage == "search" || stage == "move-tag" {
            if stage == "search" {
                click(&mut cx, 425., 103.)?;
                cx.update(|cx| assert_eq!(model.read(cx).session.filters.tags, [tag.id]));
                win.update(&mut cx, |_, window, cx| {
                    model.update(cx, |v, cx| {
                        v.search_tag(tag.id);
                        v.filter("DSC #海".into());
                        v.focus_editor(window, cx);
                        cx.notify();
                    });
                })
                .map_err(|e| e.to_string())?;
                cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                    .map_err(|e| e.to_string())?;
                press(&mut cx, "enter")?;
                cx.update(|cx| assert!(model.read(cx).session.filters.tags.is_empty()));
                press(&mut cx, "down")?;
            }
            let key = if stage == "search" { "enter" } else { "escape" };
            cx.update_window(win.into(), |_, window, cx| {
                window.dispatch_keystroke(gpui::Keystroke::parse(key).unwrap(), cx);
            })
            .map_err(|e| e.to_string())?;
            cx.update(|cx| {
                let view = model.read(cx);
                assert!(
                    view.management.picker.is_none(),
                    "Escape did not cancel tag editing"
                );
                if stage == "search" {
                    assert_eq!(
                        view.session.filters.tags,
                        [tag.id],
                        "Enter did not accept the tag"
                    );
                }
            });
        }
    }
    drop(model);
    drop(cx);
    if !app.shutdown(Duration::from_secs(4)) {
        return Err("Workspace shutdown timed out".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a Metal device"]
    fn grid_releases_the_hidden_fit_texture_under_pressure() -> Result<(), String> {
        use crate::shell::actions::Command;
        use oxy_core::resources::neighbors::MemoryPressure::{Critical, Normal, Warning};

        let _registry = crate::app::services::isolate_preview_registry();
        let profile = Profile::new(true)?;
        let services = start_services(&profile)?;
        let app = Arc::clone(&services.core);
        // Force a separate Fit and Full without filling the inactive texture budget.
        let path = profile.paths().data_dir.join("fit.jpg");
        image::RgbImage::from_fn(4608, 1024, |x, y| {
            image::Rgb([(x / 19) as u8, (y / 5) as u8, 91])
        })
        .save(&path)
        .map_err(|e| e.to_string())?;
        let (photo, thumbnail) = workspace_images(&services, &path)?;
        let fit = photo.image.id;
        let renderer = gpui_platform::current_headless_renderer()
            .map_err(|e| e.to_string())?
            .ok_or("Missing Metal renderer")?;
        let atlas = renderer.sprite_atlas();
        let texture_bytes = |image_id| {
            let key = gpui::RenderImageParams {
                image_id,
                frame_index: 0,
            }
            .into();
            // Look up the actual mapping without creating one on a miss.
            atlas
                .get_or_insert_with(key, &mut || Ok(None))
                .unwrap()
                .map_or(0, |tile| atlas.texture_bytes(tile.texture_id))
        };
        let renderer = std::cell::RefCell::new(Some(renderer));
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(gpui::NoopTextSystem),
            Arc::new(gpui_kit::assets::AllAssets),
            move || Ok(renderer.take()),
        );
        cx.update(crate::ui::theme::init);
        cx.update(crate::shell::actions::install);
        let (win, model) = open_viewer(&mut cx, services, |view| {
            view.layout.guide = crate::shell::guidance::Guide::Done;
            view.count = 1;
            view.session.selected = view.session.add(vec![path]);
            view.grid.select(&view.session.visible, 0, false, false);
            view.grid.images.insert(0, Some(thumbnail));
            view.grid.shown = false;
            view.management.cursor = 1;
            view.photo = Some(photo);
        })?;
        wait_for_view(&mut cx, win.into(), &model, "Full", |v| v.loupe.done)?;
        let tile_ids =
            |v: &crate::Viewer| v.loupe.tiles.iter().map(|t| t.image.id).collect::<Vec<_>>();
        let tiles = cx.update(|cx| tile_ids(model.read(cx)));
        assert_eq!(tiles.len(), 5);
        assert!(tiles.iter().all(|&id| texture_bytes(id) > 0));
        let before = texture_bytes(fit);
        assert!(before > 0);
        let pixels = cx.capture_screenshot(win.into()).unwrap();
        let step = |cx: &mut HeadlessAppContext, command, level| {
            win.update(cx, |_, window, cx| {
                model.update(cx, |view, cx| {
                    view.services.warm.pressure_changed(level);
                    view.run(&command, window, cx);
                });
            })
            .unwrap();
            cx.update_window(win.into(), |_, window, cx| window.draw(cx).clear(cx))
                .unwrap();
        };
        step(&mut cx, Command::Grid, Warning);
        assert_eq!(texture_bytes(fit), before);
        step(&mut cx, Command::Grid, Critical);
        let hidden = texture_bytes(fit);
        assert!(tiles.iter().all(|&id| texture_bytes(id) > 0));
        let retired = cx.update(|cx| {
            let view = model.read(cx);
            assert!(view.grid.shown);
            view.loupe.retired_fit_texture
        });
        step(&mut cx, Command::Loupe, Normal);
        let returned = texture_bytes(fit);
        cx.update(|cx| {
            let view = model.read(cx);
            assert_eq!(view.session.selected, Some(0));
            assert_eq!(view.count, 1);
            assert_eq!(view.photo.as_ref().unwrap().image.id, fit);
            assert!(!view.grid.shown && view.loupe.done && view.loupe.error.is_none());
            assert_eq!(tile_ids(view), tiles);
        });
        assert!(tiles.iter().all(|&id| texture_bytes(id) > 0));
        assert!(
            pixels == cx.capture_screenshot(win.into()).unwrap(),
            "Loupe pixels changed"
        );
        eprintln!("Grid Fit texture bytes warning={before} critical={hidden} returned={returned}");
        drop(model);
        drop(cx);
        assert!(app.shutdown(Duration::from_secs(4)));
        assert_eq!(hidden, 0);
        assert_eq!(returned, 0);
        assert_eq!(retired, Some(fit));
        Ok(())
    }

    fn pixel(x: u32) -> Update {
        Update::Pixels(Tile {
            x,
            y: 0,
            w: 1,
            h: 1,
            image: drawable(RgbaImage::from_pixel(1, 1, Rgba([x as u8, 32, 196, 255]))),
        })
    }

    fn collect(updates: Vec<Update>) -> Result<RgbaImage, String> {
        let (tx, rx) = async_channel::unbounded();
        for update in updates {
            tx.try_send(update).unwrap();
        }
        tx.try_send(Update::Finished(Ok(()))).unwrap();
        full_frame(rx).map(|(frame, _)| frame)
    }

    #[test]
    fn detail_reassembles_out_of_order_tiles_and_rejects_invalid_coverage() {
        let frame = collect(vec![Update::Begin(2, 1), pixel(1), pixel(0)]).unwrap();
        assert_eq!(frame.as_raw(), &[0, 32, 196, 255, 1, 32, 196, 255]);
        for updates in [
            vec![Update::Begin(2, 1), pixel(0)],
            vec![Update::Begin(1, 1), pixel(0), pixel(0)],
            vec![Update::Begin(1, 1), pixel(1)],
            vec![Update::Begin(1, 1), Update::Begin(1, 1), pixel(0)],
            vec![pixel(0)],
            vec![],
        ] {
            assert!(collect(updates).is_err());
        }
    }
}
