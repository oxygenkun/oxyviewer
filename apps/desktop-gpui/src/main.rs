//! Native photo workspace backed by one isolated OxyApp.
mod actions;
mod components;
mod controls;
mod full;
mod grid;
mod library;
mod loupe;
mod management;
mod perf;
mod preview;
mod profile;
mod services;
mod theme;
mod views;
mod workspace;

use gpui::{
    App, Bounds, Context, FocusHandle, PathPromptOptions, QuitMode, ScrollStrategy,
    UniformListScrollHandle, Window, WindowBounds, WindowOptions, prelude::*, px, size,
};
use library::Library;
use oxy_core::{
    OxyApp,
    contracts::{AssetDetails, MetadataProjection},
};
use preview::Photo;
use profile::Profile;
use services::{Request, Services};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use workspace::{Layout, Session};

struct Viewer {
    services: Services,
    library: Library,
    management: management::Management,
    grid: grid::Grid,
    probe: Option<perf::GridProbe>,
    metadata: Option<MetadataProjection>,
    details: Option<Result<AssetDetails, String>>,
    paths: VecDeque<PathBuf>,
    smoke: bool,
    full_smoke: bool,
    loupe: loupe::Loupe,
    count: usize,
    layout: Layout,
    session: Session,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    shortcuts: bool,
    finding: bool,
    picking: bool,
    photo: Option<Photo>,
    error: Option<String>,
    measure: Option<Instant>,
    zoom: bool,
    previous: std::sync::Weak<gpui::RenderImage>,
}

impl Viewer {
    fn open(&mut self, folder: bool, cx: &mut Context<Self>) {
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
                        if let Some(root) = paths.into_iter().next() {
                            viewer.browse(library::Operation::Add(root), cx);
                        }
                    }
                    Ok(Ok(Some(paths))) => {
                        viewer.add(paths, cx);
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

    fn add(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if let Some(index) = self.session.add(paths) {
            self.grid.select(&self.session.visible, index, false, false);
            self.load(index, cx);
        }
    }

    fn load(&mut self, index: usize, cx: &mut Context<Self>) {
        self.count += 1;
        let id = self.count;
        self.management.draft = None;
        self.management.dirty.insert(index);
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
        let started = Instant::now();
        let request = Request::new(id, path);
        let rx = self.services.preview(request.clone());
        cx.spawn(async move |this, cx| {
            let result = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Preview worker stopped".into()));
            let _ = this.update(cx, |viewer, cx| {
                if viewer.count != id {
                    return;
                }
                match result {
                    Ok(photo) => {
                        viewer.measure = Some(started);
                        viewer.photo = Some(photo);
                        viewer.request_details(request, cx);
                        cx.notify();
                    }
                    Err(error) => viewer.failed(error, cx),
                }
            });
        })
        .detach();
    }

    fn request_details(&self, request: Request, cx: &mut Context<Self>) {
        let id = request.id;
        let rx = self.services.details(request);
        cx.spawn(async move |this, cx| {
            let result = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("Metadata worker stopped".into()));
            let _ = this.update(cx, |viewer, cx| {
                if viewer.count != id {
                    return;
                }
                viewer.details = Some(result.map(|result| {
                    viewer.project(id, result.metadata_projection);
                    result.details
                }));
                cx.notify();
            });
        })
        .detach();
    }

    fn project(&mut self, id: usize, value: MetadataProjection) -> bool {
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

    fn failed(&mut self, error: String, cx: &mut Context<Self>) {
        eprintln!("Preview failed: {error}");
        self.error = Some(error);
        cx.notify();
        if self.smoke {
            cx.quit();
        }
    }

    fn frame(&mut self, started: Instant, window: &mut Window, cx: &mut Context<Self>) {
        let Some(photo) = &self.photo else { return };
        let (w, h) = photo.size;
        println!(
            "sample={} pixels={w}x{h} scale={} core_ms={:.2} frame_proxy_ms={:.2} pixels_ms={:.2}",
            self.count,
            window.scale_factor(),
            photo.ready.as_secs_f64() * 1000.,
            started.elapsed().as_secs_f64() * 1000.,
            photo.pixels.as_secs_f64() * 1000.
        );
        if self.smoke {
            if self.previous.upgrade().is_some() {
                self.failed("Previous drawable is still retained".into(), cx);
                return;
            }
            window.dispatch_action(Box::new(actions::Command::Actual), cx);
            let wide = self.count.is_multiple_of(2);
            let width = if wide { 1040. } else { 680. };
            window.resize(size(px(width), px(640.)));
            cx.notify();
            cx.on_next_frame(window, move |_, window, cx| {
                cx.on_next_frame(window, move |view, window, cx| {
                    if !view.zoom {
                        view.failed("Actual pixels command was not handled".into(), cx);
                        return;
                    }
                    view.run(&actions::Command::Tab, window, cx);
                    if view.focus.is_focused(window) || !view.focus.contains_focused(window, cx) {
                        view.failed("Tab did not focus a workspace control".into(), cx);
                        return;
                    }
                    window.focus(&view.focus, cx);
                    let viewport = f32::from(window.viewport_size().width);
                    let columns = view.layout.columns(viewport);
                    if (columns.right > 0.) != wide
                        || columns.center < 360.
                        || (!wide && columns.left > viewport * 0.35)
                    {
                        view.failed(
                            format!("Unexpected columns at {viewport}px: {columns:?}"),
                            cx,
                        );
                        return;
                    }
                    view.finish_sample(window, cx);
                });
            });
        }
    }
    fn finish_sample(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.full_smoke {
            if !self.loupe.done {
                cx.on_next_frame(window, Self::finish_sample);
                return;
            }
            if !self.loupe.presented {
                self.loupe.presented = true;
                self.loupe.offset = (30., -30.);
                cx.notify();
                cx.on_next_frame(window, |_, window, cx| {
                    cx.on_next_frame(window, Self::finish_sample);
                });
                return;
            }
            if let Some(e) = &self.loupe.error {
                self.failed(format!("Full failed: {e}"), cx);
                return;
            }
        }
        match &self.details {
            None => cx.on_next_frame(window, Self::finish_sample),
            Some(Err(e)) => self.failed(format!("Metadata failed: {e}"), cx),
            Some(Ok(details)) => {
                if Some(details.asset.path.as_path()) != self.session.current()
                    || self.metadata.is_none()
                {
                    self.failed("Metadata does not match the selected photo".into(), cx);
                    return;
                }
                if self.full_smoke {
                    let (w, h) = self.loupe.size.unwrap();
                    let bytes = self
                        .loupe
                        .tiles
                        .iter()
                        .map(|t| u64::from(t.w) * u64::from(t.h) * 4)
                        .sum::<u64>();
                    println!(
                        "full={} pixels={w}x{h} tiles={} bytes={bytes} full_proxy_ms={:.2}",
                        self.count,
                        self.loupe.tiles.len(),
                        self.loupe.started.unwrap().elapsed().as_secs_f64() * 1000.
                    );
                }
                println!("metadata={} ready", self.count);
                if let Some(next) = self.paths.pop_front() {
                    self.add(vec![next], cx);
                } else {
                    self.finish_smoke(Instant::now(), window, cx);
                }
            }
        }
    }
    // Core can republish a descriptor during persistence or cache lookup. Report
    // both observations and allow only the registry's publication grace, never
    // renew or release somebody else's lease to make a probe pass.
    fn finish_smoke(&mut self, start: Instant, window: &mut Window, cx: &mut Context<Self>) {
        let registry = &self.services.core.media_resources;
        let stats = registry.stats();
        if stats.ui_leased != 0 || stats.read_leased != 0 {
            println!(
                "pending_leases={} pending_reads={}",
                stats.ui_leased, stats.read_leased
            );
            let timeout = registry.limits().publish_grace + Duration::from_millis(250);
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(timeout).await;
                let _ =
                    this.update_in(cx, |view, window, cx| view.report_leases(start, window, cx));
            })
            .detach();
        } else {
            self.report_leases(start, window, cx);
        }
    }
    fn report_leases(&mut self, start: Instant, window: &mut Window, cx: &mut Context<Self>) {
        let stats = self.services.core.media_resources.stats();
        println!(
            "leases={} reads={} peak_encoded={} drain_ms={:.2}",
            stats.ui_leased,
            stats.read_leased,
            stats.peak_encoded_bytes,
            start.elapsed().as_secs_f64() * 1000.
        );
        if stats.ui_leased != 0 || stats.read_leased != 0 {
            self.failed("Media leases did not drain".into(), cx);
            return;
        }
        println!("smoke complete: {} previews", self.count);
        window.remove_window();
    }
}

fn main() -> Result<(), String> {
    let mut paths: VecDeque<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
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
        let root = paths
            .pop_front()
            .ok_or("Expected a folder")?
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if !paths.is_empty() || !root.is_dir() {
            return Err("Expected exactly one folder".into());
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
    let profile = Profile::new(smoke || temporary || perf)?;
    let (app, events) = OxyApp::open(profile.paths())?;
    let app = Arc::new(app);
    let layout = profile.layout();
    let writable = layout.is_ok();
    let layout = layout.unwrap_or_else(|e| {
        eprintln!("Could not read panel settings, leaving the file untouched: {e}");
        Layout::default()
    });
    let roots = app.library_service.roots()?;
    let (updates, rx) = async_channel::bounded(1);
    let services = Services::start(Arc::clone(&app), events, updates).inspect_err(|_| {
        app.shutdown(Duration::from_secs(2));
    })?;
    gpui_platform::application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            // Keep the single window model available even when its last window
            // has already been removed by the platform's close button.
            let model = std::rc::Rc::new(std::cell::OnceCell::<gpui::Entity<Viewer>>::new());
            let closing = std::rc::Rc::clone(&model);
            let mut shutdown = Some((app, profile));
            cx.on_app_quit(move |cx| {
                let state = shutdown.take();
                let final_layout = closing.get().map(|entity| entity.read(cx).layout);
                cx.background_spawn(async move {
                    if let Some((app, profile)) = state {
                        if writable
                            && let Some(layout) = final_layout
                            && let Err(e) = profile.save(layout)
                        {
                            eprintln!("Could not save panel settings: {e}");
                        }
                        if app.shutdown(Duration::from_millis(150)) {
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
            actions::install(cx);
            let bounds = Bounds::centered(None, size(px(1200.), px(720.)), cx);
            let opening = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(560.), px(400.))),
                    ..Default::default()
                },
                move |window, cx| {
                    window.set_window_title("OxyViewer · GPUI");
                    let entity = cx.new(move |cx: &mut Context<Viewer>| {
                        let focus = cx.focus_handle();
                        window.focus(&focus, cx);
                        let mut view = Viewer {
                            services,
                            probe: perf.then(|| perf::GridProbe::new(scroll_probe)),
                            grid: grid::Grid {
                                size: 1,
                                ..Default::default()
                            },
                            management: Default::default(),
                            library: Library {
                                roots,
                                ..Library::default()
                            },
                            metadata: None,
                            details: None,
                            paths,
                            smoke,
                            full_smoke,
                            loupe: Default::default(),
                            count: 0,
                            focus,
                            session: Session::default(),
                            scroll: UniformListScrollHandle::new(),
                            layout,
                            finding: false,
                            picking: false,
                            shortcuts: false,
                            photo: None,
                            error: None,
                            measure: None,
                            zoom: false,
                            previous: std::sync::Weak::new(),
                        };
                        let initial = if smoke {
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
                        let changes = view.services.changes.clone();
                        cx.spawn(async move |this, cx| {
                            while changes.recv().await.is_ok() {
                                if this.update(cx, Viewer::apply_changes).is_err() {
                                    break;
                                }
                            }
                        })
                        .detach();
                        let trees = view.services.trees.clone();
                        cx.spawn(async move |this, cx| {
                            while trees.recv().await.is_ok() {
                                if this.update(cx, |view, cx| view.tree(None, cx)).is_err() {
                                    break;
                                }
                            }
                        })
                        .detach();
                        if let Some(dir) = folder {
                            view.browse(library::Operation::Open(dir), cx);
                        } else {
                            view.add(initial, cx);
                        }
                        view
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
