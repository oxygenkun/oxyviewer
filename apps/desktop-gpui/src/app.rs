//! Start and stop the native window and route selected-photo updates.
#[cfg(target_os = "macos")]
mod memory_pressure;
pub(crate) mod preview;
pub(crate) mod profile;
pub(crate) mod services;

use crate::{
    Viewer,
    browsing::{
        grid,
        library::{self, Library},
    },
    diagnostics::perf,
    shell::actions,
    ui::theme,
    workspace::{Layout, Session},
};
use gpui::{
    App, Bounds, Context, FocusHandle, PathPromptOptions, QuitMode, ScrollStrategy,
    UniformListScrollHandle, Window, WindowBounds, WindowOptions, prelude::*, px, size,
};
use oxy_core::{
    OxyApp,
    contracts::{AssetKind, MetadataProjection},
    resources::diagnostics::LoupeStage,
};

use profile::Profile;
use services::{Request, Services};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

// Image delivery can run several channel batches before the next draw.
// The first change must wake the window immediately. The same draw sees
// all later changes, even when they come from a different image layer.
#[derive(Default)]
pub(crate) struct ImageRefresh {
    pending: bool,
}

impl ImageRefresh {
    pub(crate) fn begin_frame(&mut self) {
        self.pending = false;
    }

    fn request(&mut self) -> bool {
        !std::mem::replace(&mut self.pending, true)
    }
}

impl Viewer {
    pub(crate) fn image_changed(&mut self, cx: &mut Context<Self>) {
        if self.image_refresh.request() {
            cx.notify();
        }
    }

    pub(crate) fn new(
        services: Services,
        layout: Layout,
        focus: FocusHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        let input_config = services.core.input_config.snapshot();
        crate::shell::bindings::install(&input_config, cx);
        Self {
            input_config,
            services,
            #[cfg(any(debug_assertions, feature = "quality-check"))]
            dashboard: Default::default(),
            operations: Default::default(),
            settings: Default::default(),
            catalog: Default::default(),
            bindings: Default::default(),
            history: Default::default(),
            roots: Default::default(),
            imports: Default::default(),
            folder_search: Default::default(),
            probe: None,
            #[cfg(feature = "quality-check")]
            retirement: None,
            grid: grid::Grid {
                size: layout.thumb_size,
                ..Default::default()
            },
            management: Default::default(),
            library: Library {
                roots: Vec::new(),
                ..Library::default()
            },
            metadata: None,
            details: None,
            paths: VecDeque::new(),
            zoom_probe: None,
            smoke: false,
            closing: None,
            full_smoke: false,
            smoke_watch: None,
            video: None,
            gallery_video: false,
            loupe: Default::default(),
            count: 0,
            backward: false,
            focus,
            modal_focus: cx.focus_handle(),
            session: Session::default(),
            scroll: UniformListScrollHandle::new(),
            layout,
            finding: false,
            input: Default::default(),
            picking: false,
            shortcuts: false,
            show_filters: false,
            photo: None,
            error: None,
            measure: None,
            image_refresh: Default::default(),
            zoom: false,
            previous: std::sync::Weak::new(),
        }
    }

    pub(crate) fn open(&mut self, folder: bool, cx: &mut Context<Self>) {
        self.picking = true;
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: !folder,
            prompt: Some(if folder { "Add to library" } else { "Open" }.into()),
        });
        cx.spawn(async move |this, cx| {
            let choice = selection.await;
            let _ = this.update(cx, |viewer, cx| {
                viewer.picking = false;
                cx.notify();
                match choice {
                    Ok(Ok(Some(paths))) if folder => {
                        viewer.import_paths(paths, cx);
                    }
                    Ok(Ok(Some(paths))) => {
                        viewer.open_photos(paths, cx);
                    }
                    Ok(Ok(None)) => {}
                    _ => {
                        viewer.error = Some("Could not open the file picker".into());
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn open_photos(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.len() == 1 && oxy_media::video::is_video_candidate(&paths[0]) {
            self.open_video(paths[0].clone(), cx);
            return;
        }
        if self.session.len() == 0 {
            self.grid.shown = paths.len() > 1;
        }
        if self.library.directory.is_some() || self.catalog.active {
            self.catalog.leave();
            self.library = Library {
                roots: std::mem::take(&mut self.library.roots),
                generation: self.library.generation + 1,
                ..Default::default()
            };
            self.clear_folder(cx);
            self.grid.shown = paths.len() > 1;
        }
        self.add(paths, cx);
    }
    pub(crate) fn add(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if let Some(index) = self.session.add(paths) {
            self.grid.select(&self.session.visible, index, false, false);
            self.load(index, cx);
        }
    }

    pub(crate) fn load(&mut self, index: usize, cx: &mut Context<Self>) {
        self.count += 1;
        let id = self.count;
        LoupeStage::Selected.record(id);
        if self.smoke {
            self.watch_sample(cx);
        }
        if self.library.restore.is_some() {
            self.library.restore = None;
            self.library.pending_paths.clear();
        }
        self.management.draft = None;
        if self.session.selected != Some(index) {
            self.management.picker = None;
            self.management.tag_hint = None;
            self.management.fields_open = false;
        }
        self.management.dirty.insert(index);
        if let Some(old) = self.session.selected
            && old != index
        {
            self.backward = index < old;
        }
        self.grid.focused_folder = None;
        self.session.selected = Some(index);
        let path = self.session.path(index).to_owned();
        if let Some(row) = self.session.position() {
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
        self.error = None;
        self.metadata = None;
        self.details = None;
        self.reset_loupe(cx);
        self.measure = None;
        if let Some(old) = self.photo.take() {
            self.previous = Arc::downgrade(&old.image);
            cx.drop_image(old.image, None);
        }
        cx.notify();
        let request = Request::new(id, path);
        self.grid.deferred_preview = None;
        if self.grid.shown && !self.smoke {
            self.services.select_grid(request.clone());
            self.grid.deferred_preview = Some(request.clone());
        } else {
            self.request_preview(request.clone(), cx);
        }
        if !oxy_media::video::is_video_candidate(&request.path) {
            self.request_details(request, cx);
        }
        if !self.smoke {
            self.focus_thumbnail(index, cx);
        }
    }

    pub(crate) fn request_preview(&mut self, request: Request, cx: &mut Context<Self>) {
        if oxy_media::video::is_video_candidate(&request.path) {
            let path = request.path.clone();
            self.services.select_grid(request);
            self.start_video(path, true, cx);
            return;
        }
        let started = Instant::now();
        let id = request.id;
        let options = (!self.smoke || self.full_smoke).then(|| self.loupe_options());
        let display = self.services.open(request, options);
        let mut parallel = display.full.is_some();
        if let Some(updates) = display.full {
            self.receive_full(started, updates, cx);
        }
        cx.spawn(async move |this, cx| {
            if let Some(page) = display.page
                && let Ok(page) = page.recv().await
            {
                let live = this.update(cx, |viewer, cx| {
                    if viewer.count != id {
                        return false;
                    }
                    match page {
                        preview::EarlyPage::Interim {
                            image,
                            size,
                            original,
                        } => {
                            if viewer.loupe_base().is_none() {
                                viewer.loupe.size = Some(size);
                                viewer.loupe.interim = Some(image);
                                viewer.loupe.original = original;
                                parallel = original;
                                viewer.image_changed(cx);
                            }
                        }
                        preview::EarlyPage::Paged { source, interim } => {
                            viewer.loupe.started = Some(started);
                            viewer.loupe.set_page(source);
                            if viewer.loupe_base().is_none() {
                                viewer.loupe.interim = interim;
                            }
                            LoupeStage::PageSourceMerged.record(id);
                            viewer.image_changed(cx);
                        }
                        preview::EarlyPage::Original => {
                            viewer.loupe.original = true;
                            parallel = true;
                            // Input may have arrived before validation. Wake
                            // the stage only when it can paint the thumbnail.
                            if viewer.zoom && viewer.loupe_base().is_some() {
                                viewer.image_changed(cx);
                            }
                        }
                        preview::EarlyPage::Raw(hint) => {
                            viewer.loupe.raw_zoom = Some(hint);
                            if viewer.loupe.waiting_for_detail(viewer.zoom)
                                && viewer.loupe_base().is_some()
                            {
                                viewer.image_changed(cx);
                            }
                        }
                        preview::EarlyPage::Prefetched => {
                            // No pixels changed. Let the next normal draw
                            // consume the hint without forcing a second draw.
                            viewer.loupe.prefetched = true;
                            parallel = true;
                        }
                    }
                    true
                });
                if !matches!(live, Ok(true)) {
                    return;
                }
            }
            while let Ok(result) = display.base.recv().await {
                let live = this.update(cx, |viewer, cx| {
                    if viewer.count != id {
                        return false;
                    }
                    viewer.loupe.raw_zoom = None;
                    match result {
                        Ok(photo) => {
                            // Full tiles stay on top. An earlier base can finish
                            // conversion late, after a larger one was delivered.
                            if parallel
                                && viewer.photo.as_ref().is_some_and(|current| {
                                    current.size.0.max(current.size.1)
                                        >= photo.size.0.max(photo.size.1)
                                        || (viewer.loupe.done
                                            && viewer.loupe.paged.is_none()
                                            && viewer.loupe.error.is_none())
                                })
                            {
                                return true;
                            }
                            viewer.release_interim(cx);
                            if let Some(old) = viewer.photo.replace(photo) {
                                cx.drop_image(old.image, None);
                            } else {
                                LoupeStage::BaseReady.record(id);
                                viewer.measure = Some(started);
                            }
                            viewer.error = None;
                            viewer.loupe.base_error = None;
                            viewer.image_changed(cx);
                        }
                        Err(error)
                            if viewer.loupe.started.is_some()
                                && !viewer.smoke
                                && (parallel
                                    || viewer.session.current().and_then(AssetKind::from_path)
                                        == Some(AssetKind::Raw)) =>
                        {
                            // A failed base must not hide independent full tiles.
                            if viewer.photo.is_none() {
                                viewer.loupe.base_error = Some(error);
                                if viewer.loupe.error.is_some() {
                                    viewer.error = viewer.loupe.base_error.take();
                                }
                            }
                            viewer.image_changed(cx);
                        }
                        Err(error) => {
                            if viewer.loupe.paged.is_some() || viewer.loupe.interim.is_some() {
                                viewer.reset_loupe(cx);
                            }
                            viewer.failed(error, cx);
                        }
                    }
                    true
                });
                if !matches!(live, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn request_details(&mut self, request: Request, cx: &mut Context<Self>) {
        let id = request.id;
        let started = self.smoke.then(Instant::now);
        let rx = self.services.details(request);
        self.management.slow_details = false;
        self.management.details_task = Some(cx.spawn(async move |this, cx| {
            use gpui::FutureExt;
            // Start the read immediately. Only delay the indicator, keeping
            // the same receiver alive across the timer.
            let mut reply = std::pin::pin!(rx.recv());
            let result = match reply
                .as_mut()
                .with_timeout(Duration::from_millis(120), cx.background_executor())
                .await
            {
                Ok(result) => result,
                Err(_) => {
                    let _ = this.update(cx, |viewer, cx| {
                        if viewer.count == id && viewer.details.is_none() {
                            viewer.management.slow_details = true;
                            cx.notify();
                        }
                    });
                    reply.await
                }
            }
            .unwrap_or_else(|_| Err("Metadata worker stopped".into()));
            let _ = this.update(cx, |viewer, cx| {
                if viewer.count != id {
                    return;
                }
                if let Some(started) = started {
                    println!(
                        "selection={id} details_ms={:.2}",
                        started.elapsed().as_secs_f64() * 1000.
                    );
                }
                viewer.management.slow_details = false;
                viewer.details = Some(result.map(|result| {
                    viewer.project(id, result.metadata_projection);
                    if let Some(index) = viewer.session.selected {
                        viewer.session.marks[index].file = Some((&result.details.asset).into());
                    }
                    viewer.preload_neighbor_details();
                    result.details
                }));
                cx.notify();
            });
        }));
    }

    pub(crate) fn preload_neighbor_details(&mut self) {
        if self.smoke || self.layout.prefetch == 0 {
            return;
        }
        if self.video.is_some() {
            self.loupe.deferred_details = true;
            return;
        }
        let paths =
            self.session
                .detail_neighbors(self.grid.shown, self.backward, self.layout.prefetch);
        self.services.preload_details(self.count, paths);
    }

    pub(crate) fn project(&mut self, id: usize, value: MetadataProjection) -> bool {
        if id != self.count
            || self.session.current() != Some(value.path.as_path())
            || self
                .metadata
                .as_ref()
                .is_some_and(|old| old.state_revision >= value.state_revision)
        {
            return false;
        }
        self.session.project(&value);
        self.metadata = Some(value);
        true
    }

    pub(crate) fn failed(&mut self, error: String, cx: &mut Context<Self>) {
        eprintln!("Preview failed: {error}");
        self.error = Some(error);
        cx.notify();
        if self.smoke {
            cx.quit();
        }
    }

    pub(crate) fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing.is_some() {
            return;
        }
        self.closing = Some(false);
        self.grid.close_thumbnail_replies();
        // Remove the window immediately but keep the event loop alive for the
        // join. GPUI's on_app_quit budget is too short for in-flight native work.
        cx.set_quit_mode(QuitMode::Explicit);
        let app = Arc::clone(&self.services.core);
        let stopped = cx.background_spawn(async move { app.shutdown(Duration::from_secs(3)) });
        cx.spawn(async move |this, cx| {
            let joined = stopped.await;
            let _ = this.update(cx, |view, _| view.closing = Some(joined));
            cx.update(|cx| cx.quit());
        })
        .detach();
        window.remove_window();
    }
}

pub fn run() -> Result<(), String> {
    let mut paths: VecDeque<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    #[cfg(feature = "quality-check")]
    if paths.front().is_some_and(|p| p.as_os_str() == "--quality") {
        return crate::diagnostics::quality::run();
    }
    #[cfg(feature = "quality-check")]
    if paths
        .front()
        .is_some_and(|p| p.as_os_str() == "--camera-metadata")
    {
        paths.pop_front();
        return crate::diagnostics::quality::camera::metadata_batch(paths.make_contiguous());
    }
    #[cfg(feature = "quality-check")]
    if paths.front().is_some_and(|p| {
        p.as_os_str() == "--camera-quality" || p.as_os_str() == "--camera-quality-full"
    }) {
        let [mode, path, output] = paths.make_contiguous() else {
            return Err("Expected a photo and a new output directory".into());
        };
        return crate::diagnostics::quality::camera::run(
            path,
            output,
            mode.as_os_str() == "--camera-quality-full",
        );
    }
    let rapid = paths
        .front()
        .is_some_and(|p| p.as_os_str() == "--perf-rapid");
    let zoom_probe = rapid
        || paths
            .front()
            .is_some_and(|p| p.as_os_str() == "--perf-zoom");
    if zoom_probe {
        paths.pop_front();
        if paths.is_empty() {
            return Err("Expected photo paths".into());
        }
    }
    if zoom_probe
        && paths
            .front()
            .is_some_and(|p| p.as_os_str() == "--offscreen")
    {
        #[cfg(feature = "quality-check")]
        {
            paths.pop_front();
            return crate::diagnostics::offscreen::run(paths, rapid);
        }
        #[cfg(not(feature = "quality-check"))]
        return Err("Offscreen replay requires the quality-check feature".into());
    }
    let full_smoke = paths
        .front()
        .is_some_and(|p| p.as_os_str() == "--smoke-full");
    let smoke = full_smoke
        || paths
            .front()
            .is_some_and(|path| path.as_os_str() == "--smoke");
    if smoke {
        paths.pop_front();
    }
    let temporary = !smoke
        && paths
            .front()
            .is_some_and(|p| p.as_os_str() == "--temporary");
    if temporary {
        paths.pop_front();
    }
    if (smoke && paths.is_empty())
        || paths
            .iter()
            .any(|p| p.as_os_str() == "--smoke" || p.as_os_str() == "--temporary")
    {
        return Err("Usage: oxyviewer-gpui [--temporary] [--folder directory | photo ...] | --smoke[-full] photo ...".into());
    }
    let perf = paths
        .front()
        .is_some_and(|p| p.as_os_str() == "--perf-grid" || p.as_os_str() == "--perf-scroll");
    let scroll_probe = paths
        .front()
        .is_some_and(|p| p.as_os_str() == "--perf-scroll");
    let folder = if !smoke && (perf || paths.front().is_some_and(|p| p.as_os_str() == "--folder")) {
        paths.pop_front();
        let offscreen = scroll_probe
            && paths
                .front()
                .is_some_and(|p| p.as_os_str() == "--offscreen");
        if offscreen {
            paths.pop_front();
        }
        let root = paths
            .pop_front()
            .ok_or("Expected a folder")?
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if !paths.is_empty() || !root.is_dir() {
            return Err("Expected exactly one folder".into());
        }
        if offscreen {
            #[cfg(feature = "quality-check")]
            return crate::diagnostics::offscreen::scroll(root);
            #[cfg(not(feature = "quality-check"))]
            return Err("Offscreen replay requires the quality-check feature".into());
        }
        Some(root)
    } else {
        None
    };
    let paths = paths
        .into_iter()
        .map(std::path::absolute)
        .collect::<Result<VecDeque<_>, _>>()
        .map_err(|e| e.to_string())?;
    let profile = Profile::new(smoke || temporary || perf || zoom_probe)?;
    let (app, events) = OxyApp::open(profile.paths())?;
    let app = Arc::new(app);
    let layout = profile.preferences();
    let writable = layout.is_ok();
    let (layout, bindings, history) = layout.unwrap_or_else(|e| {
        eprintln!("Could not read panel settings, leaving the file untouched: {e}");
        Default::default()
    });
    let roots = app.library_service.roots()?;
    let (updates, rx) = async_channel::bounded(1);
    let services = Services::start(Arc::clone(&app), events, updates).inspect_err(|_| {
        app.shutdown(Duration::from_secs(2));
    })?;
    #[cfg(target_os = "macos")]
    let _pressure = {
        let warm = services.warm.clone();
        memory_pressure::Monitor::start(move |level| warm.pressure_changed(level))
    };
    // libmpv can embed into an XID, including under XWayland. Preserve
    // Wayland-only desktop startup when an X server is unavailable.
    #[cfg(target_os = "linux")]
    let application = {
        let mut environment = gpui::GraphicalEnvironment::detect();
        if environment
            .x11_display
            .as_ref()
            .is_some_and(|name| !name.is_empty())
            && environment.wayland_display.is_some()
            && std::env::var_os("GDK_BACKEND").is_none()
        {
            environment.wayland_display = None;
            gpui_platform::linux(gpui::WindowingModes::X11)
                .with_windowing(gpui::WindowingRequest::Windowed(environment))
        } else {
            gpui_platform::application()
        }
    };
    #[cfg(not(target_os = "linux"))]
    let application = gpui_platform::application();
    application
        .with_assets(gpui_kit::assets::AllAssets)
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            // Keep the single window model available even when its last window
            // has already been removed by the platform's close button.
            let model = std::rc::Rc::new(std::cell::OnceCell::<gpui::Entity<Viewer>>::new());
            let closing = std::rc::Rc::clone(&model);
            let mut shutdown = Some((app, profile));
            cx.on_app_quit(move |cx| {
                let state = shutdown.take();
                let stopped = closing.get().and_then(|entity| entity.read(cx).closing);
                let final_layout = closing.get().map(|entity| {
                    let v = entity.read(cx);
                    (v.layout, v.bindings.clone(), v.history.clone())
                });
                cx.background_spawn(async move {
                    if let Some((app, profile)) = state {
                        if writable
                            && let Some((layout, bindings, history)) = final_layout
                            && let Err(e) = profile.save(layout, bindings, history)
                        {
                            eprintln!("Could not save panel settings: {e}");
                        }
                        let joined =
                            stopped.unwrap_or_else(|| app.shutdown(Duration::from_millis(150)));
                        // A replay that missed the deadline can still show which
                        // producers started without returning. Do not wait again.
                        if let Some(trace) = app.queue_diagnostics.preview_trace() {
                            eprint!("{trace}");
                            if !joined {
                                eprintln!("preview_trace event=shutdown_timeout");
                            }
                        }
                        if joined {
                            drop(app);
                            println!("core stopped");
                        } else {
                            eprintln!("Core shutdown timed out");
                            profile.retain();
                        }
                    }
                })
            })
            .detach();
            if smoke && cx.text_system().all_font_names().is_empty() {
                eprintln!("GPUI has no platform fonts");
                cx.quit();
                return;
            }
            theme::init(cx);
            theme::set_font_percent(cx, layout.font_percent);
            theme::language(layout.chinese);
            actions::install(cx);
            actions::menus(cx, layout);
            let bounds = Bounds::centered(None, size(px(1200.), px(720.)), cx);
            let opening = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(560.), px(400.))),
                    ..Default::default()
                },
                cx,
                move |window, cx| {
                    window.set_window_title("OxyViewer · GPUI");
                    let focus = cx.focus_handle();
                    window.focus(&focus, cx);
                    let probe_window = &mut *window;
                    let entity = cx.new(move |cx: &mut Context<Viewer>| {
                        let mut view = Viewer::new(services, layout, focus, cx);
                        view.library.roots = roots;
                        view.bindings = bindings;
                        view.history = history;
                        view.smoke = smoke;
                        view.full_smoke = full_smoke;
                        if !smoke && !temporary && !perf && !zoom_probe {
                            cx.spawn(async move |this, cx| {
                                cx.background_executor()
                                    .timer(Duration::from_secs(60))
                                    .await;
                                let _ = this.update(cx, |view, cx| {
                                    if view.layout.auto_updates {
                                        view.check_updates(false, cx);
                                    }
                                });
                            })
                            .detach();
                        }
                        view.paths = paths;
                        view.probe = perf.then(|| perf::GridProbe::new(scroll_probe));
                        let initial: Vec<_> = if zoom_probe {
                            let paths = view.paths.iter().cloned().collect();
                            view.paths.pop_front();
                            view.zoom_probe = Some(crate::loupe::probe::ZoomProbe::new(rapid));
                            paths
                        } else if smoke {
                            view.paths.pop_front().into_iter().collect()
                        } else {
                            view.paths.drain(..).collect()
                        };
                        cx.spawn(async move |this, cx| {
                            while let Ok((id, value)) = rx.recv().await {
                                if this
                                    .update(cx, |viewer, cx| {
                                        if viewer.project(id, value) {
                                            cx.notify();
                                        }
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        })
                        .detach();
                        if !smoke && !perf {
                            view.run_worker(
                                "gpui-tag-status",
                                |core| core.tags.tag_sync_status().map_err(|e| e.to_string()),
                                |view, result, _| {
                                    if view.management.sync.is_none() {
                                        view.management.sync = result.ok();
                                    }
                                },
                                cx,
                            );
                        }
                        let changes = view.services.changes.clone();
                        cx.spawn(async move |this, cx| {
                            while changes.recv().await.is_ok() {
                                if this.update(cx, Viewer::apply_changes).is_err() {
                                    break;
                                }
                            }
                        })
                        .detach();
                        if !smoke && !perf {
                            view.check_roots(cx);
                        }
                        if let Some(dir) = folder {
                            view.browse(library::Operation::Open(dir), cx);
                        } else if initial.is_empty() {
                            view.grid.shown = true;
                            view.resume_library(cx);
                        } else {
                            view.grid.shown = false;
                            if !smoke
                                && initial.len() == 1
                                && oxy_media::video::is_video_candidate(&initial[0])
                            {
                                view.grid.shown = true;
                                view.open_video(initial[0].clone(), cx);
                                return view;
                            }
                            view.add(initial, cx);
                            if zoom_probe {
                                view.replay_zoom(probe_window, cx);
                            }
                        }
                        view
                    });
                    let viewer = entity.downgrade();
                    window.on_window_should_close(cx, move |window, cx| {
                        viewer
                            .update(cx, |v, cx| v.close_window(window, cx))
                            .is_err()
                    });
                    let _ = model.set(entity.clone());
                    entity
                },
            );
            cx.spawn(async move |cx| {
                if let Err(error) = opening.await {
                    eprintln!("Could not open GPUI window: {error}");
                    cx.update(|cx| cx.quit());
                }
            })
            .detach();
            cx.activate(true);
        });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::ImageRefresh;

    #[test]
    fn image_batches_wake_once_until_render_starts() {
        let mut refresh = ImageRefresh::default();
        for _ in 0..2 {
            assert!(refresh.request());
            for _ in 0..24 {
                assert!(!refresh.request());
            }
            refresh.begin_frame();
        }
    }
}
