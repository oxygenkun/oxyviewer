//! Exercise real browsing and Loupe workers without a display.
//! Synthetic frame delivery must never be mixed with window budgets.
mod scan;

use crate::{
    Viewer,
    app::{profile::Profile, services::Services},
    browsing::library::Operation,
    loupe::{probe::ZoomProbe, video::replay::Playback},
};
use gpui::{
    HeadlessAppContext, ImageId, PlatformAtlas, RenderImage, RenderImageParams, prelude::*, px,
    size,
};
use std::{
    cell::OnceCell,
    collections::{HashSet, VecDeque},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

fn unique_bytes(seen: &mut HashSet<ImageId>, image: &RenderImage) -> usize {
    if seen.insert(image.id) {
        image.as_bytes(0).unwrap().len()
    } else {
        0
    }
}

#[derive(Default, Debug, PartialEq)]
struct AtlasUsage {
    images: usize,
    textures: usize,
    bytes: usize,
}

fn atlas_usage(atlas: &dyn PlatformAtlas, ids: &HashSet<ImageId>) -> Result<AtlasUsage, String> {
    let mut textures = HashSet::new();
    let mut images = 0;
    for &image_id in ids {
        let key = RenderImageParams {
            image_id,
            frame_index: 0,
        }
        .into();
        // A miss must never upload an image just to measure it.
        if let Some(tile) = atlas
            .get_or_insert_with(key, &mut || Ok(None))
            .map_err(|e| e.to_string())?
        {
            images += 1;
            textures.insert(tile.texture_id);
        }
    }
    Ok(AtlasUsage {
        images,
        textures: textures.len(),
        bytes: textures.into_iter().map(|id| atlas.texture_bytes(id)).sum(),
    })
}

// GPUI doesn't expose the renderer's device. Only attribute allocations when
// there is exactly one choice, without selecting a GPU or creating a renderer.
#[cfg(target_os = "macos")]
fn metal_probe(enabled: bool) -> impl Fn() -> Option<usize> {
    use objc2_metal::{MTLCopyAllDevices, MTLDevice};

    let device = enabled
        .then(|| MTLCopyAllDevices())
        .filter(|devices| devices.len() == 1)
        .and_then(|devices| devices.firstObject());
    move || device.as_ref().map(|device| device.currentAllocatedSize())
}

#[cfg(not(target_os = "macos"))]
fn metal_probe(_: bool) -> impl Fn() -> Option<usize> {
    || None
}

fn sample(
    view: &Viewer,
    atlas: Option<&dyn PlatformAtlas>,
    metal_bytes: Option<usize>,
) -> Result<(), String> {
    use std::fmt::Write;

    let mut seen = HashSet::new();
    let mut bytes = |image: &RenderImage| unique_bytes(&mut seen, image);
    let photo = view.photo.as_ref().map_or(0, |p| bytes(&p.image));
    let interim = view.loupe.interim.as_deref().map_or(0, &mut bytes);
    let tiles: usize = view.loupe.tiles.iter().map(|t| bytes(&t.image)).sum();
    let grid: usize = view
        .grid
        .images
        .values()
        .flatten()
        .map(|t| bytes(&t.image))
        .sum();
    let sample = view.services.warm.try_retained_sample();
    let sampled_at = sample.map_or_else(std::time::Instant::now, |(_, time)| time);
    let mut line = format!("offscreen={}", view.count);
    if let Some(((recent, neighbors), _)) = sample {
        write!(line, " recent={recent} neighbors={neighbors}").unwrap();
    } else {
        line.push_str(" warm_busy=true");
    }
    write!(
        line,
        " grid={grid} photo={photo} tiles={tiles} interim={interim}"
    )
    .unwrap();
    if let Some(atlas) = atlas {
        let AtlasUsage {
            images,
            textures,
            bytes,
        } = atlas_usage(atlas, &seen)?;
        write!(
            line,
            " atlas_images={images} atlas_textures={textures} atlas_bytes={bytes}"
        )
        .unwrap();
    }
    if let Some(bytes) = metal_bytes {
        write!(line, " metal_bytes={bytes}").unwrap();
    }
    if let Some(us) = view
        .services
        .core
        .queue_diagnostics
        .preview_trace_timestamp_us(sampled_at)
    {
        write!(line, " trace_us={us}").unwrap();
    }
    println!("{line}");
    Ok(())
}

pub(crate) fn run(paths: VecDeque<PathBuf>, rapid: bool) -> Result<(), String> {
    if paths.is_empty()
        || paths
            .iter()
            .any(|p| oxy_media::video::is_video_candidate(p))
    {
        return Err("Expected photo paths for offscreen replay".into());
    }
    let paths = paths
        .into_iter()
        .map(std::path::absolute)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    replay(Replay::Zoom { paths, rapid })
}

pub(crate) fn scroll(root: PathBuf) -> Result<(), String> {
    replay(Replay::Scroll(root))
}

enum Replay {
    Zoom { paths: Vec<PathBuf>, rapid: bool },
    Scroll(PathBuf),
}

enum ScrollSetup {
    Skip,
    Folders,
    CheckFolders,
    Refresh,
    Wait(usize),
    Interrupt,
    Recover(usize),
    Jump,
    Hold {
        target: usize,
        frames: usize,
        requests: usize,
    },
    Released {
        target: usize,
        start: Instant,
    },
}

impl ScrollSetup {
    fn pending(
        &mut self,
        v: &mut Viewer,
        root: &std::path::Path,
        cx: &mut gpui::Context<Viewer>,
    ) -> Result<bool, String> {
        match *self {
            Self::Skip => return Ok(false),
            Self::Folders => {
                if !v.library.busy && !v.grid.viewport.is_empty() {
                    // A folder-only first screen and a row shared with photos.
                    // These cards are never opened or added to the session.
                    let count = v.grid.columns * (v.grid.max_rows + 1) + 1;
                    v.grid.folders = (0..count)
                        .map(|i| {
                            let name = format!("Folder {i}");
                            oxy_core::contracts::TagBrowseFolder {
                                path: root.join(&name),
                                root: root.to_owned(),
                                relative_path: name.clone(),
                                name,
                                count: 1,
                            }
                        })
                        .collect();
                    v.grid.reveal_slot(0);
                    *self = Self::CheckFolders;
                    cx.notify();
                }
            }
            Self::CheckFolders => {
                if !v.grid.viewport.is_empty() || v.grid.folders.is_empty() {
                    return Err("Expected only folder cards before the jump".into());
                }
                println!("folder_cards={} visible_photos=0", v.grid.folders.len());
                *self = Self::Skip;
                return Ok(false);
            }
            Self::Jump => {
                if !v.library.busy && !v.grid.viewport.is_empty() {
                    let target = v.library.total - 1;
                    if !v.snapshot_grid() || v.session.loaded(target) {
                        return Err("Expected a multi-page snapshot".into());
                    }
                    v.grid.reveal(target);
                    *self = Self::Hold {
                        target,
                        frames: 0,
                        requests: 0,
                    };
                    cx.notify();
                }
            }
            Self::Hold {
                target,
                frames,
                requests,
            } => {
                if !v.grid.viewport.contains(&target) || !v.grid.visible.is_empty() {
                    return Err("Expected a viewport entirely beyond the loaded prefix".into());
                }
                let pending = v.grid.requests - v.grid.images.len();
                if frames > 0 && v.grid.requests > requests && pending > 1 {
                    return Err("New requests filled reserved slots during the gap".into());
                }
                // Hold new pages for eight frames, without blocking the reader
                // or the thumbnail workers. Count new starts separately from
                // old calls that return during the hold.
                if frames < 8 {
                    *self = Self::Hold {
                        target,
                        frames: frames + 1,
                        requests: if frames == 0 {
                            v.grid.requests
                        } else {
                            requests
                        },
                    };
                    cx.notify();
                } else {
                    println!(
                        "gap_requests={} pending={pending} loaded={}",
                        v.grid.requests - requests,
                        v.session.len()
                    );
                    v.probe.as_mut().unwrap().scroll = true;
                    *self = Self::Released {
                        target,
                        start: Instant::now(),
                    };
                    cx.notify();
                }
            }
            Self::Released { target, start } => {
                if let Some(image) = v.grid.images.get(&target) {
                    if image.is_none() {
                        return Err("Last photo failed after resuming paging".into());
                    }
                    println!("last_photo_ms={:.2}", start.elapsed().as_secs_f64() * 1000.);
                    *self = Self::Skip;
                }
            }
            Self::Interrupt => {
                if let Some(id) = v.library.session.clone() {
                    if !v.library.paging {
                        let next = v.next_folder_page().ok_or("Expected a multi-page folder")?;
                        v.browse(Operation::More(next), cx);
                    }
                    // A photo cannot contain a subdirectory. Queue two rejected
                    // destinations before the outstanding page can be applied.
                    let photo = v.session.path(0).to_owned();
                    let generation = v.library.generation;
                    for name in ["one", "two"] {
                        v.browse(Operation::Directory(id.clone(), photo.join(name)), cx);
                    }
                    if v.library.generation != generation + 2 {
                        return Err("Expected both navigations to supersede the page".into());
                    }
                    *self = Self::Recover(v.grid.epoch);
                }
            }
            Self::Recover(epoch) => {
                if v.grid.epoch != epoch || v.library.directory.as_deref() != Some(root) {
                    return Err("Rejected navigation replaced the original folder".into());
                }
                if !v.library.busy {
                    if v.library.next.is_none() && v.session.prefix() != v.library.total {
                        return Err(format!(
                            "Lost page after rejected navigation: prefix={} total={}",
                            v.session.prefix(),
                            v.library.total
                        ));
                    }
                    if v.session.prefix() == v.library.total {
                        if v.library.notice.is_none() {
                            return Err("Missing failed navigation notice".into());
                        }
                        println!("recovered_prefix={}", v.session.prefix());
                        *self = Self::Skip;
                    }
                }
            }
            Self::Refresh => {
                if let Some(session) = v.library.session.clone()
                    && !v.library.busy
                {
                    v.session.filter("__oxy_no_such_photo__".into());
                    *self = Self::Wait(v.grid.epoch);
                    v.browse(Operation::Refresh(session, root.to_owned()), cx);
                }
            }
            Self::Wait(epoch) if v.grid.epoch != epoch => {
                if !v.session.tiles().is_empty() {
                    return Err("Expected no visible photos during refresh".into());
                }
                if v.grid_warmed() {
                    println!(
                        "empty_filter_warmed={} summaries={}",
                        v.grid.images.len(),
                        v.management.cursor
                    );
                    v.session.filter(String::new());
                    *self = Self::Skip;
                    cx.notify();
                }
            }
            Self::Wait(_) => {}
        }
        Ok(true)
    }
}

#[cfg(target_os = "macos")]
fn dispatch_video_surfaces() {
    use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
    // The headless GPUI clock does not dispatch native presentations. After
    // three queued IOSurfaces the renderer would have no slot for the seek.
    // SAFETY: The default mode is a process-lifetime Core Foundation constant.
    let mode = unsafe { kCFRunLoopDefaultMode };
    CFRunLoop::run_in_mode(mode, 0., false);
}

fn replay(mode: Replay) -> Result<(), String> {
    let profile = Profile::new(true)?;
    let workload = scan::Workload::prepare(&mode, &profile)?;
    let mut clip = std::env::var_os("OXY_GPUI_ZOOM_VIDEO");
    #[cfg(target_os = "macos")]
    let plays_video = clip.is_some();
    if clip.is_some()
        && (workload.is_none()
            || std::env::var_os("OXY_GPUI_PAN").is_some()
            || !matches!(&mode, Replay::Zoom { paths, .. }
                if paths.len() >= 2 && paths[0] != paths[1]))
    {
        return Err("OXY_GPUI_ZOOM_VIDEO needs OXY_GPUI_ZOOM_SCAN and two distinct initial photos without pan".into());
    }
    let (app, events) = oxy_core::OxyApp::open(profile.paths())?;
    let app = Arc::new(app);
    let result: Result<usize, String> = (|| {
        let progress = workload.as_ref().map(|w| Arc::clone(&w.events));
        let events = events.into_iter().inspect(move |event| {
            if let Some(progress) = &progress {
                progress.observe(event);
            }
        });
        let (updates, rx) = async_channel::bounded(1);
        let metadata = workload.as_ref().map(|_| rx);
        let services = Services::start(Arc::clone(&app), events, updates)?;
        // Offscreen replay bypasses the native window bootstrap. Keep the
        // system subscription alive for this run, including background work.
        #[cfg(target_os = "macos")]
        let _pressure = services.monitor_offscreen_pressure();
        let track_atlas = std::env::var_os("OXY_GPUI_ATLAS").as_deref() == Some("1".as_ref());
        let atlas = Rc::new(OnceCell::new());
        let captured = Rc::clone(&atlas);
        let mut cx = HeadlessAppContext::with_platform(
            gpui_platform::current_platform(true).text_system(),
            Arc::new(gpui_kit::assets::AllAssets),
            move || {
                let renderer = gpui_platform::current_headless_renderer()?;
                if track_atlas && let Some(renderer) = &renderer {
                    captured.get_or_init(|| renderer.sprite_atlas());
                }
                Ok(renderer)
            },
        );
        cx.update(crate::ui::theme::init);
        cx.update(crate::shell::actions::install);
        let jump = std::env::var("OXY_GPUI_JUMP");
        let switch = jump.as_deref() == Ok("switch");
        let mut setup = match jump.as_deref() {
            Ok("folders") => ScrollSetup::Folders,
            Ok("filtered") => ScrollSetup::Refresh,
            Ok("interrupted") => ScrollSetup::Interrupt,
            Ok("gap") => ScrollSetup::Jump,
            _ => ScrollSetup::Skip,
        };
        let mut model = None;
        let win = cx
            .open_window(size(px(1040.), px(640.)), |window, cx| {
                let entity = cx.new(|cx| {
                    let focus = cx.focus_handle();
                    window.focus(&focus, cx);
                    let mut v = Viewer::new(services, Default::default(), focus, cx);
                    // Replay both window receivers for all three scan modes,
                    // including the control without a background worker.
                    if let Some(rx) = metadata {
                        v.management.scan_delivery = Some(Default::default());
                        Viewer::receive_metadata(rx, cx);
                        v.receive_changes(cx).detach();
                    }
                    match &mode {
                        Replay::Zoom { .. } => v.grid.shown = false,
                        Replay::Scroll(_) if switch => {}
                        Replay::Scroll(root) => {
                            let mut probe = super::perf::GridProbe::offscreen();
                            probe.scroll = !matches!(setup, ScrollSetup::Jump);
                            v.probe = Some(probe);
                            v.browse(Operation::Open(root.clone()), cx);
                        }
                    }
                    v
                });
                model = Some(entity.clone());
                cx.new(|cx| gpui_kit::base::Root::new(entity, window, cx))
            })
            .map_err(|e| e.to_string())?;
        let atlas = atlas.get().map(Arc::as_ref);
        if track_atlas && atlas.is_none() {
            return Err("Atlas measurement requires a headless renderer".into());
        }
        let metal_bytes = metal_probe(track_atlas);
        let model = model.unwrap();
        if switch && let Replay::Scroll(root) = &mode {
            return super::quality::switch_folders(&mut cx, win.into(), &model, root);
        }
        let period = Duration::from_secs_f64(1. / 60.);
        let mut first = true;
        let began = Instant::now();
        let mut left = None;
        if let Some(workload) = &workload {
            workload.start(&app)?;
        }
        let mut checked = false;
        let mut count = 0;
        let mut selections = 0;
        loop {
            let start = Instant::now();
            #[cfg(target_os = "macos")]
            if plays_video {
                dispatch_video_surfaces();
            }
            if !first {
                cx.advance_clock(period);
                cx.run_until_parked();
            }
            let done = cx
                .update_window(win.into(), |_, window, cx| {
                    if !first {
                        window.draw(cx).clear(cx);
                        window.simulate_next_frame(cx);
                    }
                    // Keep dispatching events during the drain without selecting
                    // another photo or adding frames to the zoom measurements.
                    if left.is_some() {
                        return Ok(true);
                    }
                    model.update(cx, |v, cx| match &mode {
                        Replay::Scroll(root) => {
                            count = v.session.len();
                            if v.library.failed.is_some()
                                || (!v.library.busy && count == 0)
                                || began.elapsed() >= Duration::from_secs(80)
                            {
                                return Err(format!(
                                    "Grid replay failed: assets={count} retained={} summaries={} notice={:?}",
                                    v.grid.images.len(), v.management.cursor, v.library.notice
                                ));
                            }
                            if first || setup.pending(v, root, cx)? {
                                return Ok(false);
                            }
                            // Fail a bad jump once warming drains, without scanning
                            // the folder on every frame or waiting for the watchdog.
                            if !checked && v.grid_warmed() {
                                if v.grid.images.values().any(Option::is_none) {
                                    return Err("Grid replay had failed thumbnails".into());
                                }
                                checked = true;
                            }
                            let done = v.step_scroll(window, cx);
                            // Avoid walking the retained directory on every scroll frame.
                            if done && atlas.is_some() {
                                sample(v, atlas, metal_bytes())?;
                            }
                            if done && v.grid.requests != count {
                                return Err(format!(
                                    "Grid replay repeated thumbnails: assets={count} requests={}",
                                    v.grid.requests
                                ));
                            }
                            Ok(done)
                        }
                        Replay::Zoom { paths, rapid } => {
                            // Keep opening the headless window outside the first
                            // Select → Actual interval, just like subsequent steps.
                            if first {
                                println!("offscreen_zoom_start=after_open");
                                v.paths = paths.iter().skip(1).cloned().collect();
                                let mut probe = ZoomProbe::new(*rapid);
                                probe.playback = clip.take().map(|path| Playback::new(path.into(), began));
                                v.zoom_probe = Some(probe);
                                v.add(paths.clone(), cx);
                            }
                            // Consecutive clicks on one photo advance the replay
                            // without opening a new media selection.
                            if count + v.paths.len() < paths.len() {
                                if count == 0 || paths[count] != paths[count - 1] {
                                    selections += 1;
                                }
                                count += 1;
                            }
                            let index = v.session.selected.ok_or("Lost selection")?;
                            if v.count == 0
                                || v.count != selections
                                || count + v.paths.len() != paths.len()
                                || v.session.path(index) != paths[count - 1]
                            {
                                return Err("Unexpected photo in replay".to_string());
                            }
                            sample(v, atlas, metal_bytes())?;
                            v.step_zoom(window, cx)
                        }
                    })
                })
                .map_err(|e| e.to_string())??;
            if let Some(workload) = &workload {
                if done && left.is_none() {
                    // The drain may deliver more changes. Freeze the counts
                    // once, at the same boundary as foreground time.
                    let at = Instant::now();
                    let delivered = cx
                        .update(|cx| model.read(cx).management.scan_delivery)
                        .ok_or("Missing scan delivery counters")?;
                    left = Some((at, delivered));
                }
                if workload.finished(began, left)? {
                    break Ok(count);
                }
            } else if done {
                break Ok(count);
            }
            first = false;
            std::thread::sleep(period.saturating_sub(start.elapsed()));
        }
    })();
    let joined = app.shutdown(Duration::from_secs(3));
    #[cfg(target_os = "macos")]
    if plays_video {
        dispatch_video_surfaces();
    }
    if let Some(trace) = app.queue_diagnostics.preview_trace() {
        eprint!("{trace}");
    }
    let count = result?;
    if !joined {
        return Err("Offscreen replay shutdown timed out".into());
    }
    if let Some(workload) = workload {
        workload.close()?;
    }
    let stats = app.media_resources.stats();
    if stats.ui_leased != 0 || stats.read_leased != 0 {
        return Err(format!(
            "Unreleased UI or read leases: {}/{}",
            stats.ui_leased, stats.read_leased
        ));
    }
    println!("offscreen_finished={count} leases=0 reads=0");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atlas_sampling_never_populates_missing_or_retired_images() {
        use gpui::{DevicePixels, HeadlessAtlas};
        let atlas = HeadlessAtlas::default();
        let ids = HashSet::from([ImageId(3), ImageId(5)]);
        let key = |image_id| {
            RenderImageParams {
                image_id,
                frame_index: 0,
            }
            .into()
        };
        atlas
            .get_or_insert_with(key(ImageId(3)), &mut || {
                Ok(Some((
                    size(DevicePixels(3), DevicePixels(5)),
                    vec![0; 60].into(),
                )))
            })
            .unwrap();
        assert_eq!(
            atlas_usage(&atlas, &ids).unwrap(),
            AtlasUsage {
                images: 1,
                textures: 1,
                bytes: 60
            }
        );
        assert!(!atlas.contains(&key(ImageId(5))));
        atlas.remove(&key(ImageId(3)));
        assert_eq!(atlas_usage(&atlas, &ids).unwrap(), AtlasUsage::default());
        assert!(!atlas.contains(&key(ImageId(3))));
    }

    #[test]
    fn shared_drawables_count_once_per_sample_even_across_owners() {
        let image = || {
            Arc::new(RenderImage::new([image::Frame::new(
                image::RgbaImage::new(3, 5),
            )]))
        };
        let photo = image();
        let grid = Arc::clone(&photo);
        let mut seen = HashSet::new();
        let mut bytes = |image: &RenderImage| unique_bytes(&mut seen, image);
        assert_eq!(bytes(&photo), 60);
        assert_eq!(bytes(&grid), 0);
        assert_eq!(bytes(&image()), 60);
        assert_eq!(unique_bytes(&mut HashSet::new(), &grid), 60);
    }
}
