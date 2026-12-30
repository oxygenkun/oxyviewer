//! Start and stop the native window and route selected-photo updates.
#[cfg(target_os = "macos")]
mod memory_pressure;
#[cfg(windows)]
#[path = "app/windows_pressure.rs"]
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

// Image layers share one wakeup until render starts. In the grid, metadata
// and progress can share it too. Results themselves are applied immediately.
#[derive(Default)]
pub(crate) struct DeliveryRefresh {
    pending: bool,
}

impl DeliveryRefresh {
    pub(crate) fn begin_frame(&mut self) {
        self.pending = false;
    }

    fn request(&mut self) -> bool {
        !std::mem::replace(&mut self.pending, true)
    }
}

impl Viewer {
    pub(crate) fn notify_delivery(&mut self, cx: &mut Context<Self>) {
        if self.delivery_refresh.request() {
            cx.notify();
        }
    }

    fn notify_preview(&mut self, cx: &mut Context<Self>) {
        // Escape redraws the latest base and zoom hints. Errors and Full
        // completion still use their own wakeups for cleanup while hidden.
        if self.video.is_none() || self.gallery_video {
            self.notify_delivery(cx);
        }
    }

    pub(crate) fn notify_metadata(&mut self, cx: &mut Context<Self>) {
        // Standalone playback hides the entire workspace. Leaving the player
        // redraws it with the metadata already applied by the caller.
        if self.video.is_some() && !self.gallery_video {
            return;
        }
        if self.grid.shown {
            self.notify_delivery(cx);
        } else {
            // Keep loupe wakeups independent while Full can claim a neighbor.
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
        #[cfg(any(target_os = "macos", windows))]
        {
            let pressure = services.thumbnail_pressure.clone();
            cx.spawn(async move |this, cx| {
                while let Ok(level) = pressure.recv().await {
                    if this
                        .update(cx, |view, cx| {
                            let resume = view.grid.thumbnails.memory_pressure(level);
                            oxy_core::resources::diagnostics::PressureEvent::Grid(level).record();
                            if resume
                                && view.closing.is_none()
                                && !view.services.core.runtime.is_stopping()
                            {
                                view.pump(cx);
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        }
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
            delivery_refresh: Default::default(),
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
            self.recheck_deferred_marks();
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
                                viewer.notify_preview(cx);
                            }
                        }
                        preview::EarlyPage::Paged { source, interim } => {
                            viewer.loupe.started = Some(started);
                            viewer.loupe.set_page(source);
                            if viewer.loupe_base().is_none() {
                                viewer.loupe.interim = interim;
                            }
                            LoupeStage::PageSourceMerged.record(id);
                            viewer.notify_preview(cx);
                        }
                        preview::EarlyPage::Original => {
                            viewer.loupe.original = true;
                            parallel = true;
                            // Input may have arrived before validation. Wake
                            // the stage only when it can paint the thumbnail.
                            if viewer.zoom && viewer.loupe_base().is_some() {
                                viewer.notify_preview(cx);
                            }
                        }
                        preview::EarlyPage::Raw(hint) => {
                            viewer.loupe.raw_zoom = Some(hint);
                            if viewer.loupe.waiting_for_detail(viewer.zoom)
                                && viewer.loupe_base().is_some()
                            {
                                viewer.notify_preview(cx);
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
                            let size = photo.size;
                            if let Some(old) = viewer.photo.replace(photo) {
                                cx.drop_image(old.image, None);
                            } else {
                                LoupeStage::BaseReady.record(id);
                                viewer.measure = Some(started);
                                viewer.resume_jpeg_zoom(size, cx);
                            }
                            viewer.error = None;
                            viewer.loupe.base_error = None;
                            viewer.notify_preview(cx);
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
                            viewer.notify_delivery(cx);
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
                            viewer.notify_metadata(cx);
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
                viewer.notify_metadata(cx);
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

    pub(crate) fn receive_metadata(
        rx: async_channel::Receiver<(usize, MetadataProjection)>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Ok((id, value)) = rx.recv().await {
                if this
                    .update(cx, |viewer, cx| {
                        if viewer.project(id, value) {
                            #[cfg(feature = "quality-check")]
                            if let Some(counts) = &mut viewer.management.scan_delivery {
                                counts.selected += 1;
                            }
                            viewer.notify_metadata(cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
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
        self.loupe.close_full_updates();
        // Remove the window immediately but keep the event loop alive for the
        // join. GPUI's on_app_quit budget is too short for in-flight native work.
        cx.set_quit_mode(QuitMode::Explicit);
        let app = Arc::clone(&self.services.core);
        let exit = self
            .probe
            .as_ref()
            .filter(|p| p.early_exit)
            .map(|_| Instant::now());
        let stopped = cx.background_spawn(async move {
            let joined = app.shutdown(Duration::from_secs(3));
            if joined && let Some(start) = exit {
                // Only sample the registry after all workers have stopped.
                let elapsed = start.elapsed();
                let stats = app.media_resources.stats();
                println!(
                    "grid_join_ms={:.2} leases={} reads={} peak_encoded={}",
                    elapsed.as_secs_f64() * 1000.,
                    stats.ui_leased,
                    stats.read_leased,
                    stats.peak_encoded_bytes
                );
            }
            joined
        });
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
    let grid_exit = paths
        .front()
        .is_some_and(|p| p.as_os_str() == "--perf-grid-exit");
    let scroll_probe = paths
        .front()
        .is_some_and(|p| p.as_os_str() == "--perf-scroll");
    let perf = grid_exit
        || scroll_probe
        || paths
            .front()
            .is_some_and(|p| p.as_os_str() == "--perf-grid");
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
    #[cfg(any(target_os = "macos", windows))]
    let _pressure = memory_pressure::Monitor::start(services.pressure_handler());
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
                        view.probe = perf.then(|| perf::GridProbe::new(scroll_probe || grid_exit));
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
                        Viewer::receive_metadata(rx, cx);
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
                        view.receive_changes(cx).detach();
                        if !smoke && !perf {
                            view.check_roots(cx);
                        }
                        if let Some(dir) = folder {
                            if grid_exit {
                                view.start_grid_exit(probe_window, cx);
                            }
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
                                view.start_zoom_replay(probe_window, cx);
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
    use super::DeliveryRefresh;

    #[cfg(all(any(target_os = "macos", windows), feature = "quality-check"))]
    #[test]
    #[ignore = "requires real JPEGs in tests/fixtures/cameras"]
    fn memory_pressure_pauses_only_distant_grid_reads_and_recovers_while_idle() {
        use super::{OxyApp, Profile, Services, Viewer, services::isolate_preview_registry};
        use gpui::AppContext;
        use oxy_core::resources::neighbors::MemoryPressure::{Critical, Normal, Warning};
        use std::{
            path::Path,
            sync::Arc,
            time::{Duration, Instant},
        };

        let _registry = isolate_preview_registry();
        let profile = Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let app = Arc::new(app);
        let services =
            Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
        let pressure = services.pressure_handler();
        let cx = gpui::TestAppContext::single();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/cameras");
        let photos = [
            "nikon_z50.JPG",
            "DSCF0075.JPG",
            "DSCF0187.JPG",
            "DSCF1025.JPG",
            "DSC_0019.JPG",
            "DSC_0293.JPG",
            "L0104435.JPG",
            "P1013828.JPG",
        ]
        .map(|name| root.join(name).canonicalize().unwrap());
        let model = cx.update(|cx| {
            cx.new(|cx| {
                let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
                view.grid.shown = true;
                view.session.selected = view.session.add(photos.to_vec());
                view.photo_viewport(0..1);
                view
            })
        });
        let drain = || {
            let start = Instant::now();
            loop {
                cx.run_until_parked();
                if let Some(counts) = cx.read(|cx| {
                    let grid = &model.read(cx).grid;
                    grid.thumbnail_replies.is_empty().then(|| {
                        let mut indices: Vec<_> = grid.images.keys().copied().collect();
                        indices.sort_unstable();
                        let bytes: usize = grid
                            .images
                            .values()
                            .map(|thumb| thumb.as_ref().unwrap().image.as_bytes(0).unwrap().len())
                            .sum();
                        assert_eq!(grid.requests, indices.len(), "duplicate reads");
                        (indices, bytes)
                    })
                }) {
                    eprintln!(
                        "retained indices and pixel bytes {counts:?} after {:?}",
                        start.elapsed()
                    );
                    return counts;
                }
                assert!(start.elapsed() < Duration::from_secs(10));
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        pressure(Warning);
        cx.run_until_parked();
        cx.update(|cx| model.update(cx, Viewer::pump));
        let first = drain();
        // Switch folders without a second signal. One visible photo, one
        // nearby photo and a separate selection all remain eligible.
        pressure(Critical);
        cx.run_until_parked();
        cx.update(|cx| {
            model.update(cx, |view, cx| {
                view.clear_folder(cx);
                view.session.add(photos.to_vec());
                view.session.selected = Some(6);
                view.photo_viewport(0..1);
                view.focus_thumbnail(6, cx);
                view.pump(cx);
            });
        });
        let next = drain();
        // Coalescing a recovery followed by a new warning in the same
        // turn must not refill a slot at the old, higher limit.
        pressure(Normal);
        pressure(Warning);
        assert_eq!(drain(), next);
        pressure(Normal);
        let resumed = drain();
        cx.quit();
        assert!(app.shutdown(Duration::from_secs(3)));
        if let Some(trace) = app.queue_diagnostics.preview_trace() {
            // The warning replaced a queued recovery before the next frame.
            let changes: Vec<_> = trace
                .lines()
                .filter_map(|line| {
                    line.split_once("event=memory_pressure ")
                        .map(|(_, row)| row)
                })
                .collect();
            assert!(changes.ends_with(&[
                "stage=signal level=Warning",
                "stage=grid level=Warning",
                "stage=signal level=Critical",
                "stage=grid level=Critical",
                "stage=signal level=Normal",
                "stage=signal level=Warning",
                "stage=grid level=Warning",
                "stage=signal level=Normal",
                "stage=grid level=Normal",
            ]));
        }
        assert_eq!(first.0, [0, 1]);
        assert_eq!(next.0, [0, 1, 6]);
        assert_eq!(resumed.0, (0..photos.len()).collect::<Vec<_>>());
        assert!(first.1 < next.1 && next.1 < resumed.1);
    }

    #[test]
    fn delivery_batches_wake_once_until_render_starts() {
        let mut refresh = DeliveryRefresh::default();
        for _ in 0..2 {
            assert!(refresh.request());
            for _ in 0..24 {
                assert!(!refresh.request());
            }
            refresh.begin_frame();
        }
    }

    #[cfg(feature = "quality-check")]
    #[test]
    fn selected_metadata_and_inbox_share_one_wakeup_without_delaying_changes() {
        use super::{MetadataProjection, OxyApp, Profile, Request, Services, Viewer};
        use gpui::AppContext;
        use oxy_core::{contracts::ResourceLoadStatus, events::CoreEvent};
        use std::{
            sync::Arc,
            time::{Duration, Instant},
        };

        let profile = Profile::new(true).unwrap();
        let path = profile.paths().data_dir.join("selected.jpg");
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let app = Arc::new(app);
        let (tx, updates) = async_channel::bounded(1);
        let services = Services::start(Arc::clone(&app), events, tx.clone()).unwrap();
        let inbox = services.inbox.clone();
        services.select_grid(Request::new(1, path.clone()));
        let cx = gpui::TestAppContext::single();
        let model = cx.update(|cx| {
            cx.new(|cx| {
                let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
                view.management.scan_delivery = Some(Default::default());
                view.count = 1;
                view.grid.shown = true;
                view.session.selected = view.session.add(vec![path.clone()]);
                view
            })
        });
        let (wake, notifications) = async_channel::unbounded();
        let _observer = cx.update(|cx| cx.observe(&model, move |_, _| wake.try_send(()).unwrap()));

        // The event worker sends the same Ready projection to the inbox
        // and to the selected photo. Run the UI callbacks in separate updates
        // so GPUI itself cannot fold both notifications into one.
        app.runtime
            .publish(CoreEvent::AssetTagsUpdated(path.clone(), None))
            .unwrap();
        app.runtime
            .publish(CoreEvent::MetadataProjectionUpdated(
                MetadataProjection {
                    path,
                    source_revision: "source".into(),
                    state_revision: 2,
                    valid_at: 1,
                    status: ResourceLoadStatus::Ready,
                    rating: Some(4),
                    color_label: None,
                    pick_label: None,
                    error: None,
                },
                None,
            ))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while updates.is_empty() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        let apply_inbox = || {
            cx.update(|cx| {
                model.update(cx, |view, cx| {
                    view.services.changes.try_recv().unwrap();
                    view.apply_changes(cx);
                });
            });
        };
        apply_inbox();
        cx.read(|cx| {
            let view = model.read(cx);
            assert!(view.metadata.is_none());
            assert_eq!(view.session.marks[0].rating, 4);
            assert!(view.management.dirty.contains(&0));
        });
        assert_eq!(notifications.len(), 1);
        cx.update(|cx| model.update(cx, |_, cx| Viewer::receive_metadata(updates, cx)));
        cx.run_until_parked();
        cx.read(|cx| {
            let view = model.read(cx);
            assert_eq!(view.metadata.as_ref().unwrap().state_revision, 2);
            let ui = view.management.scan_delivery.unwrap();
            assert_eq!((ui.selected, ui.batches, ui.marks, ui.tags), (1, 1, 1, 1));
        });
        assert_eq!(notifications.len(), 1);

        cx.update(|cx| {
            model.update(cx, |view, _| {
                view.delivery_refresh.begin_frame();
                view.services.inbox.progress();
            });
        });
        apply_inbox();
        assert_eq!(notifications.len(), 2);
        cx.update(|cx| model.update(cx, Viewer::notify_delivery));
        assert_eq!(notifications.len(), 2);
        cx.update(|cx| {
            model.update(cx, |view, cx| {
                view.grid.shown = false;
                view.zoom = true;
                view.notify_metadata(cx);
            });
        });
        assert_eq!(notifications.len(), 3);

        // Reverse the order in the loupe. The selected-photo callback
        // already applied the marks before the inbox gets a UI turn.
        let mut value = cx.read(|cx| model.read(cx).metadata.clone().unwrap());
        let queue = |p: &MetadataProjection| inbox.projection(p.clone(), None);
        value.state_revision = 3;
        value.rating = Some(5);
        queue(&value);
        tx.try_send((1, value.clone())).unwrap();
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(model.read(cx).session.marks[0].rating, 5));
        assert_eq!(notifications.len(), 4);
        apply_inbox();
        assert_eq!(notifications.len(), 4);

        // No visible marks changed, but a failure and its recovery both
        // change the retry count. A stale reply must not bring it back.
        value.state_revision = 4;
        value.status = ResourceLoadStatus::Error;
        queue(&value);
        apply_inbox();
        cx.read(|cx| assert!(model.read(cx).management.failed.contains(&0)));
        assert_eq!(notifications.len(), 5);
        let failed = value.clone();
        value.state_revision = 5;
        value.status = ResourceLoadStatus::Ready;
        queue(&value);
        apply_inbox();
        assert_eq!(notifications.len(), 6);
        queue(&failed);
        apply_inbox();
        cx.read(|cx| assert!(model.read(cx).management.failed.is_empty()));
        assert_eq!(notifications.len(), 6);

        // A projection cannot hide a configuration change or a visible
        // scan update coalesced on the same one-slot wake channel.
        inbox.progress();
        queue(&value);
        apply_inbox();
        assert_eq!(notifications.len(), 7);
        cx.update(|cx| model.update(cx, |view, _| view.settings.open = true));
        queue(&value);
        inbox.scan_progress();
        apply_inbox();
        assert_eq!(notifications.len(), 8);
        cx.quit();
        assert!(app.shutdown(Duration::from_secs(3)));
    }

    #[cfg(feature = "quality-check")]
    #[test]
    fn standalone_video_keeps_the_zoom_hint_and_base_without_redrawing_the_hidden_photo() {
        use super::{
            OxyApp, Profile, Request, Services, Viewer, preview::drawable,
            services::isolate_preview_registry,
        };
        use crate::shell::actions::Command;
        use gpui::AppContext;
        use std::{
            sync::Arc,
            time::{Duration, Instant},
        };

        let _registry = isolate_preview_registry();
        let profile = Profile::new(true).unwrap();
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let path = profile.paths().data_dir.join("selected.jpg");
        image::RgbImage::new(4097, 16).save(&path).unwrap();
        let app = Arc::new(app);
        let services =
            Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
        let mut cx = gpui::TestAppContext::single();
        let window = cx.add_window(|_, _| gpui::Empty);
        let interim = drawable(image::RgbaImage::new(256, 1));
        let previous = Arc::downgrade(&interim);
        let model = cx.update(|cx| {
            cx.new(|cx| {
                let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
                view.count = 1;
                view.grid.shown = false;
                view.session.selected = view
                    .session
                    .add(vec![path.clone(), path.with_file_name("next.jpg")]);
                view.loupe.interim = Some(interim);
                view.zoom = true;
                view.request_preview(Request::new(1, path), cx);
                // Cover the photo before dispatching either reply to the UI.
                view.open_video(profile.paths().data_dir.join("clip.mp4"), cx);
                assert!(view.video.is_some() && !view.gallery_video);
                view
            })
        });
        let (wake, notifications) = async_channel::unbounded();
        let _observer = cx.update(|cx| cx.observe(&model, move |_, _| wake.try_send(()).unwrap()));
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            cx.run_until_parked();
            if cx.read(|cx| model.read(cx).photo.is_some()) {
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        let hidden = notifications.len();
        assert!(previous.upgrade().is_none());
        cx.update_window(window.into(), |_, window, cx| {
            model.update(cx, |view, cx| {
                assert!(view.loupe.original && view.measure.is_some());
                view.run(&Command::Escape, window, cx);
                assert!(view.video.is_none() && view.zoom);
                assert_eq!(view.photo.as_ref().unwrap().size, (4096, 16));
            });
        })
        .unwrap();
        assert_eq!(notifications.len(), hidden + 1);
        // The hidden replies must leave the next visible wakeup available.
        cx.update(|cx| model.update(cx, Viewer::notify_preview));
        assert_eq!(notifications.len(), hidden + 2);
        cx.quit();
        assert!(app.shutdown(Duration::from_secs(3)));
        let stats = app.media_resources.stats();
        assert_eq!((stats.ui_leased, stats.read_leased), (0, 0));
        assert_eq!(hidden, 0);
    }

    #[cfg(feature = "quality-check")]
    #[test]
    fn standalone_video_keeps_metadata_updates_without_redrawing_the_hidden_photo() {
        use super::{MetadataProjection, OxyApp, Profile, Services, Viewer};
        use crate::shell::actions::Command;
        use gpui::AppContext;
        use oxy_core::contracts::ResourceLoadStatus;
        use std::{sync::Arc, time::Duration};

        let profile = Profile::new(true).unwrap();
        let path = profile.paths().data_dir.join("selected.jpg");
        let clip = profile.paths().data_dir.join("clip.mp4");
        let (app, events) = OxyApp::open(profile.paths()).unwrap();
        let app = Arc::new(app);
        let (tx, updates) = async_channel::bounded(1);
        let services = Services::start(Arc::clone(&app), events, tx.clone()).unwrap();
        let mut cx = gpui::TestAppContext::single();
        let window = cx.add_window(|_, _| gpui::Empty);
        let model = cx.update(|cx| {
            cx.new(|cx| {
                let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
                view.count = 1;
                view.grid.shown = false;
                view.session.selected = view.session.add(vec![path.clone()]);
                view.open_video(clip.clone(), cx);
                assert!(view.video.is_some() && !view.gallery_video);
                Viewer::receive_metadata(updates, cx);
                view
            })
        });
        let (wake, notifications) = async_channel::unbounded();
        let _observer = cx.update(|cx| cx.observe(&model, move |_, _| wake.try_send(()).unwrap()));
        let projection = MetadataProjection {
            path: path.clone(),
            source_revision: "source".into(),
            state_revision: 2,
            valid_at: 1,
            status: ResourceLoadStatus::Ready,
            rating: Some(4),
            color_label: None,
            pick_label: None,
            error: None,
        };
        // Deliver the inbox and selected-photo callbacks in separate UI updates.
        cx.update(|cx| {
            model.update(cx, |view, cx| {
                view.services.inbox.tags_changed(path, None);
                view.services.inbox.projection(projection.clone(), None);
                view.services.changes.try_recv().unwrap();
                view.apply_changes(cx);
                assert!(view.management.dirty.contains(&0));
                assert_eq!(view.session.marks[0].rating, 4);
            });
        });
        tx.try_send((1, projection)).unwrap();
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(model.read(cx).metadata.as_ref().unwrap().state_revision, 2));
        let hidden = notifications.len();
        cx.update_window(window.into(), |_, window, cx| {
            model.update(cx, |view, cx| {
                view.run(&Command::Escape, window, cx);
                assert!(view.video.is_none() && !view.grid.shown);
                assert_eq!(view.session.marks[0].rating, 4);
            });
        })
        .unwrap();
        assert_eq!(notifications.len(), hidden + 1);
        cx.update(|cx| {
            model.update(cx, |view, cx| {
                view.start_video(clip, true, cx);
                assert!(view.video.is_some() && view.gallery_video);
            });
        });
        let gallery = notifications.len();
        cx.update(|cx| model.update(cx, Viewer::notify_metadata));
        assert_eq!(notifications.len(), gallery + 1);
        cx.quit();
        assert!(app.shutdown(Duration::from_secs(3)));
        assert_eq!(hidden, 0);
    }
}
