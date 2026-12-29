//! Workspace preferences live with the window layout. Core owns shared service
//! settings, persistent recovery records and all filesystem access.
mod controls;
pub(crate) use controls::switch_row;
mod general;
mod navigation;
mod panel;
use crate::Viewer;
use gpui::{AppContext, Context, PathPromptOptions, PromptLevel, Window};
pub use navigation::Section;
use oxy_core::{
    OxyApp,
    contracts::{
        AboutLink, AssetKind, AssetSort, CacheSettings, CacheSettingsUpdate, ExternalApplication,
        FileOperationRecovery, SortDirection,
    },
};
use std::path::PathBuf;

const GIB: u64 = 1 << 30;
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Setting {
    Toggle,
    Language(bool),
    ResetGuide,
    Page(Section),
    Updates,
    Check,
    Link(AboutLink),
    Capture(usize, usize),
    EditInputConfig,
    ResetKeys,
    ResetKey(usize),
    Reload,
    Grid,
    Loupe,
    Sharpen,
    Wheel,
    Focus,
    AutoHide,
    VideoControlsAutoHide,
    Navigator,
    Corner(crate::loupe::Corner),

    Sort(usize),
    Direction,
    ApplyLimit,
    Choose,
    Restore,
    Clear,
    AddApp,
    ExifTool,
    InstallExifTool,
    Relink(usize),
    Migrate,
    ApplyPlan,
    DiscardPlan,
    RestoreSource(usize),
    MoveApp(usize, usize),
    EditApp(usize),
    SaveApp,
    RemoveApp(usize),
    DefaultApp(usize),
    RetryRaw,
    RefreshRaw,

    RawInstall(bool),
    Scan,
    ScanRoot(Option<usize>),
    Pause,
    Cancel,
}
type Slider = gpui::Entity<gpui_kit::component::slider::SliderState>;

struct Sliders {
    zoom: Slider,
    prefetch: Slider,
    video_opacity: Slider,
}

#[derive(Default)]
pub struct Settings {
    navigation_page: Option<Section>,
    navigation_state: Option<gpui::Entity<gpui_kit::component::setting::SettingsState>>,
    font_input: Option<gpui::Entity<gpui_kit::component::input::InputState>>,
    cache_input: Option<gpui::Entity<gpui_kit::component::input::InputState>>,
    limit: Option<u64>,
    sliders: Option<Sliders>,
    editing_app: Option<(
        String,
        [gpui::Entity<gpui_kit::component::input::InputState>; 2],
    )>,
    pub open: bool,
    pub page: Section,
    pub progress: Option<String>,
    pub(crate) opening_input: bool,
    pub(crate) input_error: Option<String>,
    checking: bool,
    release_serial: u64,
    manual: bool,
    update_error: Option<String>,
    release: Option<oxy_core::contracts::UpdateStatus>,
    busy: bool,
    error: Option<String>,
    data: Option<Data>,
    plan: Option<FolderPlan>,
    message: Option<String>,
}
impl Settings {
    pub(crate) fn cache_limit_valid(&self) -> bool {
        self.limit.is_some()
    }

    #[cfg(feature = "quality-check")]
    pub(crate) fn slider_bounds(&self, cx: &gpui::App) -> gpui::Bounds<gpui::Pixels> {
        let sliders = self.sliders.as_ref().unwrap();
        let slider = match self.page {
            Section::Display => &sliders.zoom,
            Section::Media => &sliders.prefetch,
            _ => panic!("No slider on {:?}", self.page),
        };
        slider.read(cx).bounds()
    }

    #[cfg(feature = "quality-check")]
    pub(crate) fn opacity_bounds(&self, cx: &gpui::App) -> gpui::Bounds<gpui::Pixels> {
        self.sliders
            .as_ref()
            .unwrap()
            .video_opacity
            .read(cx)
            .bounds()
    }

    #[cfg(feature = "quality-check")]
    pub fn snapshot_settings(core: &OxyApp) -> Result<Self, String> {
        Ok(Self {
            data: Some(Data::read(core, None)?),
            ..Default::default()
        })
    }

    pub fn available(&self) -> bool {
        self.release.as_ref().is_some_and(|r| r.update_available)
    }
}
enum FolderPlan {
    Relink(oxy_core::contracts::RootRelocationPlan),
    Migrate {
        session: String,
        source: PathBuf,
        parent: PathBuf,
    },
}
impl FolderPlan {
    fn description(&self) -> String {
        match self {
            Self::Relink(plan) => {
                use oxy_core::contracts::RelocationMatch;
                let verified = plan
                    .entries
                    .iter()
                    .filter(|e| e.status == RelocationMatch::Verified)
                    .count();
                let missing = plan
                    .entries
                    .iter()
                    .filter(|e| e.status == RelocationMatch::Missing)
                    .count();
                format!(
                    "Relink {} to {}? {} verified · {} missing · {} need review. This updates catalog paths.",
                    plan.old_root.display(),
                    plan.new_root.display(),
                    verified,
                    missing,
                    plan.entries.len() - verified - missing
                )
            }
            Self::Migrate { source, parent, .. } => format!(
                "Move the entire folder {} into {}? All files, including non-photos, will be copied and verified before switching the catalog.",
                source.display(),
                parent.display()
            ),
        }
    }
}
struct Data {
    migrations: Vec<oxy_core::contracts::FolderMigrationStatus>,
    roots: Vec<PathBuf>,
    cache: CacheSettings,
    recovery: Vec<FileOperationRecovery>,
    raw: oxy_core::contracts::RawDecoderStatus,
    provider_ready: bool,
    codecs: String,
    sync: oxy_core::contracts::TagSyncStatus,
}
impl Data {
    fn read(core: &OxyApp, path: Option<PathBuf>) -> Result<Self, String> {
        let raw = core.resource_service.raw_decoder_status(path, false);
        let mut codecs = format!("RAW · {:?}", raw.availability);
        for cap in core.resource_service.heif_capabilities() {
            codecs.push_str(&format!(
                "\nHEIF · {:?} · {}",
                cap.backend,
                if cap.available {
                    format!("{:?}", cap.acceleration)
                } else {
                    "unavailable".to_string()
                }
            ));
        }
        let mut provider_ready = false;
        let status = core
            .metadata_service
            .provider_status()
            .and_then(|rx| rx.recv().map_err(|e| e.to_string())?)
            .map_or_else(
                |e| format!("Unavailable · {e}"),
                |p| {
                    provider_ready = p.available;
                    p.version
                        .or(p.detail)
                        .unwrap_or_else(|| "Unavailable".into())
                },
            );
        codecs.push_str(&format!("\nExifTool · {status}"));
        let tags = core.tags.tag_sync_status().map_err(|e| e.to_string())?;
        Ok(Self {
            cache: core.cache.settings()?,
            migrations: core.folder_migration.statuses()?,
            roots: core.library_service.roots()?,
            recovery: core.file_service.pending_recovery()?,
            raw,
            provider_ready,
            codecs,
            sync: tags,
        })
    }
}
pub(crate) const SORTS: [AssetSort; 3] = [AssetSort::Name, AssetSort::Modified, AssetSort::Size];

impl Viewer {
    pub fn check_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        self.settings.manual |= manual;
        if self.settings.checking {
            return;
        }
        self.settings.checking = true;
        self.settings.update_error = None;
        self.run_worker(
            "gpui-release",
            |_| oxy_core::app::updates::check_for_updates(env!("CARGO_PKG_VERSION")),
            |view, result, cx| {
                let state = &mut view.settings;
                state.checking = false;
                match result {
                    Ok(status) => {
                        state.release_serial += 1;
                        let serial = state.release_serial;
                        if !status.update_available && state.manual {
                            cx.spawn(async move |this, cx| {
                                cx.background_executor()
                                    .timer(std::time::Duration::from_secs(3))
                                    .await;
                                let _ = this.update(cx, |v, cx| {
                                    if v.settings.release_serial == serial {
                                        v.settings.release = None;
                                        cx.notify();
                                    }
                                });
                            })
                            .detach();
                        }
                        state.release = (status.update_available || state.manual).then_some(status);
                    }
                    Err(e) if state.manual => state.update_error = Some(e),
                    Err(_) => {}
                }
                state.manual = false;
            },
            cx,
        );
    }
    // Poll only the journal for a migration explicitly started by this window.
    // One outstanding read at a time, including while Settings is closed.
    fn follow_migration(&mut self, id: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(350))
                .await;
            let _ = this.update(cx, |view, cx| {
                let requested = id.clone();
                view.run_worker(
                    "gpui-migration-status",
                    move |core| {
                        let all = core.folder_migration.statuses()?;
                        let status = all
                            .iter()
                            .find(|s| s.id == requested)
                            .ok_or("Migration record missing")?
                            .clone();
                        let roots = status
                            .switched
                            .then(|| core.library_service.roots())
                            .transpose()?;
                        Ok((all, status, roots))
                    },
                    move |view, result, cx| {
                        use oxy_core::contracts::FolderMigrationPhase as Phase;
                        let (all, status, roots) = match result {
                            Ok(v) => v,
                            Err(error) => {
                                view.settings.progress = None;
                                view.settings.error = Some(error.clone());
                                view.library.notice = Some(error);
                                return;
                            }
                        };
                        if let Some(data) = &mut view.settings.data {
                            data.migrations = all;
                        }
                        let line = format!(
                            "#{} · {:?} · {} / {} MiB",
                            id,
                            status.phase,
                            status.copied_bytes >> 20,
                            status.total_bytes >> 20
                        );
                        let running = matches!(
                            status.phase,
                            Phase::Checking | Phase::Copying | Phase::Switching | Phase::Cleaning
                        );
                        if running
                            || view.settings.busy
                            || (status.switched && view.library.busy && !view.library.paging)
                        {
                            view.settings.progress = Some(line.clone());
                            view.settings.message = Some(line);
                            view.follow_migration(id, cx);
                            return;
                        }
                        view.settings.progress = None;
                        view.settings.message = Some(line.clone());
                        if let Some(roots) = roots {
                            if let Some(data) = &mut view.settings.data {
                                data.roots.clone_from(&roots);
                            }
                            view.set_library_roots(roots, cx);
                            if let Some(directory) = view
                                .library
                                .directory
                                .as_deref()
                                .and_then(|dir| dir.strip_prefix(&status.source).ok())
                                .map(|rel| {
                                    if rel.as_os_str().is_empty() {
                                        status.destination.clone()
                                    } else {
                                        status.destination.join(rel)
                                    }
                                })
                            {
                                view.browse(
                                    crate::browsing::library::Operation::Migrated {
                                        id,
                                        root: status.destination,
                                        directory,
                                        focus: view.session.current().map(ToOwned::to_owned),
                                        selected: view.grid.targets(&view.session),
                                    },
                                    cx,
                                );
                            } else {
                                view.tree(None, cx);
                            }
                        }
                        view.library.notice = Some(status.detail.unwrap_or(line));
                    },
                    cx,
                );
            });
        })
        .detach();
    }
    fn settings_job(
        &mut self,
        job: impl FnOnce(&OxyApp) -> Result<(), String> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.settings.busy {
            return;
        }
        self.settings.busy = true;
        self.settings.error = None;
        let path = self
            .session
            .current()
            .filter(|p| AssetKind::from_path(p) == Some(AssetKind::Raw))
            .map(ToOwned::to_owned);
        self.run_worker(
            "gpui-settings",
            move |core| {
                job(core)?;
                Data::read(core, path)
            },
            |view, result, cx| {
                view.settings.busy = false;
                match result {
                    Ok(data) => {
                        view.library.roots.clone_from(&data.roots);
                        view.settings.editing_app = None;
                        if view
                            .settings
                            .data
                            .as_ref()
                            .is_none_or(|d| d.cache.max_size_bytes != data.cache.max_size_bytes)
                        {
                            view.settings.cache_input = None;
                            view.settings.limit = None;
                        }
                        let resume = data.provider_ready && view.operations.awaiting_tool.is_some();
                        view.settings.data = Some(data);
                        if resume {
                            view.resume_sync(cx);
                        }
                    }
                    Err(e) => view.settings.error = Some(e),
                }
            },
            cx,
        );
    }
    pub fn read_settings(&mut self, cx: &mut Context<Self>) {
        self.settings_job(|_| Ok(()), cx);
    }
    pub(crate) fn migration_picker(
        &mut self,
        root: PathBuf,
        source: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.picking = true;
        let choice = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(self.layout.text("Choose destination parent").into()),
        });
        cx.spawn(async move |this, cx| {
            let result = choice.await;
            let _ = this.update(cx, |v, cx| {
                v.picking = false;
                if let Ok(Ok(Some(paths))) = result
                    && let Some(parent) = paths.into_iter().next()
                {
                    v.run_worker(
                        "gpui-migration-source",
                        move |app| Ok(app.browse.open_folder(root)?.id),
                        move |v, result, _| match result {
                            Ok(session) => {
                                v.settings.plan = Some(FolderPlan::Migrate {
                                    session,
                                    source,
                                    parent,
                                });
                            }
                            Err(e) => v.settings.error = Some(e),
                        },
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn configure_path(&mut self, setting: Setting, cx: &mut Context<Self>) {
        let app = matches!(setting, Setting::AddApp | Setting::ExifTool);
        let old = if let Setting::Relink(i) = setting {
            self.library.roots.get(i).cloned()
        } else {
            None
        };
        self.picking = true;
        let choice = cx.prompt_for_paths(PathPromptOptions {
            files: app,
            directories: !app,
            multiple: false,
            prompt: Some(
                if setting == Setting::Migrate {
                    "Choose destination parent"
                } else if old.is_some() {
                    "Choose new root"
                } else if app {
                    "Choose executable"
                } else {
                    "Choose cache folder"
                }
                .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            let response = choice.await;
            let _ = this.update(cx, |view, cx| {
                view.picking = false;
                cx.notify();
                match response {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.into_iter().next() {
                            if let Some(old) = old {
                                view.settings.busy = true;
                                view.run_worker(
                                    "gpui-root-preview",
                                    move |core| core.library_service.plan_relocation(&old, &path),
                                    |view, result, _| {
                                        view.settings.busy = false;
                                        match result {
                                            Ok(plan) => {
                                                view.settings.plan = Some(FolderPlan::Relink(plan));
                                            }
                                            Err(e) => view.settings.error = Some(e),
                                        }
                                    },
                                    cx,
                                );
                                return;
                            }
                            if setting == Setting::Migrate {
                                if let (Some(session), Some(source)) =
                                    (&view.library.session, &view.library.directory)
                                {
                                    view.settings.plan = Some(FolderPlan::Migrate {
                                        session: session.clone(),
                                        source: source.clone(),
                                        parent: path,
                                    });
                                }
                                return;
                            }
                            if matches!(setting, Setting::Relink(_)) {
                                return;
                            }
                            view.settings_job(
                                move |core| {
                                    if setting == Setting::ExifTool {
                                        core.metadata_service
                                            .configure_provider(path)?
                                            .recv()
                                            .map_err(|e| e.to_string())??;
                                    } else if app {
                                        let mut settings = core.external_apps.get()?;
                                        let name = path
                                            .file_stem()
                                            .ok_or("Invalid program")?
                                            .to_string_lossy()
                                            .to_string();
                                        let id = format!(
                                            "app-{}",
                                            std::time::SystemTime::now()
                                                .duration_since(std::time::UNIX_EPOCH)
                                                .map_err(|e| e.to_string())?
                                                .as_nanos()
                                        );
                                        if settings.apps.is_empty() {
                                            settings.default_app_id = Some(id.clone());
                                        }
                                        settings.apps.push(ExternalApplication {
                                            id,
                                            name,
                                            executable_path: path,
                                        });
                                        core.external_apps.update(settings)?;
                                    } else {
                                        core.cache.update(CacheSettingsUpdate {
                                            custom_parent: Some(path),
                                            max_size_bytes: core.cache.max_size_bytes(),
                                        })?;
                                    }
                                    Ok(())
                                },
                                cx,
                            );
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => view.settings.error = Some("Could not open picker".into()),
                }
            });
        })
        .detach();
    }
    pub fn setting(&mut self, setting: Setting, window: &mut Window, cx: &mut Context<Self>) {
        use Setting::*;
        if self.smoke || self.probe.is_some() || self.picking {
            return;
        }
        let layout = &mut self.layout;
        match setting {
            Page(i) => {
                self.settings.editing_app = None;
                self.settings.page = i;
                self.bindings.leave_panel();
            }
            Updates => layout.auto_updates = !layout.auto_updates,
            Check => self.check_updates(true, cx),
            Link(target) => {
                let release = self
                    .settings
                    .release
                    .as_ref()
                    .map(|r| r.release_url.as_str());
                match oxy_core::app::updates::about_url(target, release) {
                    Ok(url) => cx.open_url(&url),
                    Err(e) => self.settings.update_error = Some(e),
                }
            }
            Capture(i, k) => self.bindings.toggle_capture(i, k),
            EditInputConfig => {
                if self.settings.opening_input {
                    return;
                }
                self.bindings.leave_panel();
                self.settings.opening_input = true;
                self.settings.input_error = None;
                self.run_worker(
                    "gpui-edit-input",
                    |core| core.input_config.edit(),
                    |view, result, _| {
                        view.settings.opening_input = false;
                        view.settings.input_error = result.err();
                    },
                    cx,
                );
            }
            ResetKeys => self.bindings = Default::default(),
            ResetKey(i) => crate::shell::bindings::reset(&mut self.bindings, i),
            Toggle => {
                self.bindings.leave_panel();
                self.settings.plan = None;
                self.settings.cache_input = None;
                self.settings.limit = None;
                self.settings.editing_app = None;
                self.settings.sliders = None;
                self.settings.font_input = None;
                self.settings.open = !self.settings.open;
                if !self.settings.open {
                    self.operations.awaiting_tool = None;
                }
                if self.settings.open {
                    self.read_settings(cx);
                }
            }
            ResetGuide => {
                self.settings.open = false;
                self.settings.plan = None;
                layout.guide = crate::shell::guidance::Guide::Folder;
                layout.sidebar = true;
                if self.catalog.active {
                    self.catalog_action(crate::browsing::catalog::Browse::Toggle, cx);
                }
            }
            Language(chinese) => {
                layout.chinese = chinese;
                crate::ui::theme::language(layout.chinese);
                crate::shell::actions::menus(cx, *layout);
            }
            Reload => self.read_settings(cx),
            Grid => layout.grid_metadata = !layout.grid_metadata,
            Loupe => layout.loupe_metadata = !layout.loupe_metadata,
            Focus => layout.focus_boxes = !layout.focus_boxes,
            Wheel => layout.wheel_zoom = !layout.wheel_zoom,
            AutoHide => layout.auto_hide = !layout.auto_hide,
            VideoControlsAutoHide => {
                layout.video_controls_auto_hide = !layout.video_controls_auto_hide;
            }
            Navigator => layout.navigator_hidden = !layout.navigator_hidden,
            Corner(corner) => layout.navigator_corner = corner,
            Sharpen => {
                self.services.warm.begin(&[]);
                layout.sharpen = !layout.sharpen;
                if let Some(i) = self.session.selected
                    && AssetKind::from_path(self.session.path(i)) == Some(AssetKind::Heif)
                {
                    self.load(i, cx);
                }
            }
            Sort(_) | Direction => {
                if let Sort(i) = setting {
                    let Some(&sort) = SORTS.get(i) else {
                        return;
                    };
                    layout.sort = sort;
                } else {
                    layout.direction = match layout.direction {
                        SortDirection::Ascending => SortDirection::Descending,
                        SortDirection::Descending => SortDirection::Ascending,
                    };
                }
                if self.catalog.active {
                    self.catalog_action(crate::browsing::catalog::Browse::Reload, cx);
                } else {
                    self.refresh(cx);
                }
            }
            Choose | AddApp | ExifTool | Relink(_) | Migrate => self.configure_path(setting, cx),
            DiscardPlan => self.settings.plan = None,
            ApplyPlan => {
                let Some(plan) = self.settings.plan.take() else {
                    return;
                };
                self.settings.busy = true;
                self.run_worker(
                    "gpui-folder-change",
                    move |core| match plan {
                        FolderPlan::Relink(plan) => {
                            let result = core.library_service.relocate(&plan)?;
                            Ok((
                                Some(result.root_path),
                                None,
                                format!(
                                    "{} relinked · {} missing · {} need review",
                                    result.linked_files, result.missing_files, result.needs_review
                                ),
                            ))
                        }
                        FolderPlan::Migrate {
                            source,
                            parent,
                            session,
                        } => {
                            let status = core.folder_migration.start(&session, &source, &parent)?;
                            Ok((
                                None,
                                Some(status.id.clone()),
                                format!("Migration #{} started", status.id),
                            ))
                        }
                    },
                    |view, result, cx| {
                        view.settings.busy = false;
                        match result {
                            Err(e) => view.settings.error = Some(e),
                            Ok((root, migration, msg)) => {
                                if let Some(id) = migration {
                                    view.settings.progress = Some(msg.clone());
                                    view.follow_migration(id, cx);
                                }
                                view.settings.message = Some(msg);
                                if let Some(root) = root {
                                    view.browse(
                                        crate::browsing::library::Operation::Open(root),
                                        cx,
                                    );
                                }
                                view.read_settings(cx);
                            }
                        }
                    },
                    cx,
                );
            }
            RestoreSource(i) => {
                let id = self
                    .settings
                    .data
                    .as_ref()
                    .and_then(|d| d.migrations.get(i))
                    .map(|m| m.id.clone());
                let confirm = window.prompt(
                    PromptLevel::Warning,
                    "Restore the interrupted migration source?",
                    id.as_deref(),
                    &["Cancel", "Restore source"],
                    cx,
                );
                self.picking = true;
                cx.spawn(async move |this, cx| {
                    let yes = matches!(confirm.await, Ok(1));
                    let _ = this.update(cx, |view, cx| {
                        view.picking = false;
                        if yes && let Some(id) = id {
                            view.settings_job(
                                move |core| core.folder_migration.restore_source(&id).map(|_| ()),
                                cx,
                            );
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            InstallExifTool => {
                let confirm = window.prompt(
                    PromptLevel::Warning,
                    "Download and install ExifTool for this profile?",
                    None,
                    &["Cancel", "Install"],
                    cx,
                );
                self.picking = true;
                cx.spawn(async move |this, cx| {
                    let yes = matches!(confirm.await, Ok(1));
                    let _ = this.update(cx, |view, cx| {
                        view.picking = false;
                        if yes {
                            view.settings_job(
                                |core| {
                                    core.metadata_service
                                        .install_provider()?
                                        .recv()
                                        .map_err(|e| e.to_string())??;
                                    Ok(())
                                },
                                cx,
                            );
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            EditApp(i) => {
                use gpui_kit::component::input::InputState;
                if let Ok(apps) = self.services.core.external_apps.get()
                    && let Some(app) = apps.apps.get(i)
                {
                    let fields = [
                        app.name.clone(),
                        app.executable_path.to_string_lossy().into_owned(),
                    ]
                    .map(|s| cx.new(|cx| InputState::new(window, cx).default_value(s)));
                    self.settings.editing_app = Some((app.id.clone(), fields));
                }
            }
            SaveApp => {
                if let Some((id, fields)) = &self.settings.editing_app {
                    let id = id.clone();
                    let [name, path] = fields
                        .each_ref()
                        .map(|f| f.read(cx).value().trim().to_owned());
                    self.settings_job(
                        move |core| {
                            let mut apps = core.external_apps.get()?;
                            let app = apps
                                .apps
                                .iter_mut()
                                .find(|a| a.id == id)
                                .ok_or("Application removed")?;
                            app.name = name;
                            app.executable_path = path.into();
                            core.external_apps.update(apps)?;
                            Ok(())
                        },
                        cx,
                    );
                }
            }
            MoveApp(i, j) => {
                self.settings_job(
                    move |core| {
                        let mut apps = core.external_apps.get()?;
                        if i >= apps.apps.len() || j >= apps.apps.len() {
                            return Err("Application removed".into());
                        }
                        apps.apps.swap(i, j);
                        core.external_apps.update(apps)?;
                        Ok(())
                    },
                    cx,
                );
            }
            RemoveApp(i) | DefaultApp(i) => {
                self.settings_job(
                    move |core| {
                        let mut apps = core.external_apps.get()?;
                        let id = apps.apps.get(i).ok_or("Application removed")?.id.clone();
                        if setting == RemoveApp(i) {
                            apps.apps.remove(i);
                            if apps.default_app_id.as_ref() == Some(&id) {
                                apps.default_app_id = None;
                            }
                        } else {
                            apps.default_app_id = Some(id);
                        }
                        core.external_apps.update(apps)?;
                        Ok(())
                    },
                    cx,
                );
            }
            Restore | ApplyLimit => {
                let limit = self.settings.limit;
                self.settings_job(
                    move |core| {
                        let cache = core.cache.settings()?;
                        let mut update = CacheSettingsUpdate {
                            custom_parent: None,
                            max_size_bytes: cache.max_size_bytes,
                        };
                        if setting == ApplyLimit {
                            update.custom_parent = cache.custom_parent;
                            update.max_size_bytes = limit.ok_or("Invalid cache limit")?;
                        }
                        core.cache.update(update)?;
                        Ok(())
                    },
                    cx,
                );
            }
            Clear => {
                let confirm = window.prompt(
                    PromptLevel::Warning,
                    "Clear cached previews?",
                    Some("Original photos, library and edits will be kept."),
                    &["Cancel", "Clear previews"],
                    cx,
                );
                self.picking = true;
                cx.spawn(async move |this, cx| {
                    let yes = matches!(confirm.await, Ok(1));
                    let _ = this.update(cx, |view, cx| {
                        view.picking = false;
                        if yes {
                            let warm = view.services.warm.clone();
                            warm.clear();
                            view.settings_job(
                                move |core| {
                                    core.resource_service.clear_preview_cache()?;
                                    // Fence decodes submitted while Core was clearing.
                                    warm.clear();
                                    Ok(())
                                },
                                cx,
                            );
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            RawInstall(web) => {
                if cfg!(windows)
                    && self
                        .settings
                        .data
                        .as_ref()
                        .is_some_and(|d| d.raw.install_available)
                {
                    cx.open_url(if web {
                        "https://apps.microsoft.com/detail/9nctdw2w1bh8"
                    } else {
                        "ms-windows-store://pdp/?ProductId=9NCTDW2W1BH8"
                    });
                }
            }
            RefreshRaw => {
                let path = self
                    .session
                    .current()
                    .filter(|p| AssetKind::from_path(p) == Some(AssetKind::Raw))
                    .map(ToOwned::to_owned);
                self.settings_job(
                    move |core| {
                        core.resource_service.raw_decoder_status(path, true);
                        Ok(())
                    },
                    cx,
                );
            }
            RetryRaw => {
                if let Some(i) = self.session.selected {
                    let path = self.session.path(i).to_owned();
                    let id = self.count;
                    self.run_worker(
                        "gpui-raw-retry",
                        move |core| core.resource_service.retry_raw_full(path),
                        move |view, result, cx| match result {
                            Ok(()) if view.count == id => view.load(i, cx),
                            Err(e) => view.settings.error = Some(e),
                            _ => {}
                        },
                        cx,
                    );
                }
            }
            Scan | ScanRoot(_) | Pause | Cancel => {
                let dir = self.library.root.clone();
                let target = if let ScanRoot(Some(i)) = setting {
                    self.library.roots.get(i).cloned()
                } else {
                    None
                };
                self.settings_job(
                    move |core| {
                        match setting {
                            ScanRoot(None) => core.tag_scan.start(None)?,
                            ScanRoot(Some(_)) => {
                                core.tag_scan.start(Some(target.ok_or("Folder removed")?))?;
                            }
                            Scan => core
                                .tag_scan
                                .start(Some(dir.ok_or("Open a directory first")?))?,
                            Pause => core.tag_scan.set_paused(!core.tag_scan.status().paused),
                            _ => core.tag_scan.cancel(),
                        }
                        Ok(())
                    },
                    cx,
                );
            }
        }
    }
}

fn cache_limit(text: &str) -> Option<u64> {
    let text = text.trim();
    if !text.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse::<u64>()
        .ok()
        .filter(|n| (1..=500).contains(n))
        .map(|n| n * GIB)
}

impl Viewer {
    pub(crate) fn prepare_settings_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::component::{
            input::{InputEvent, InputState},
            slider::{SliderEvent, SliderState, SliderValue},
        };
        if !self.settings.open {
            self.settings.navigation_state = None;
            self.settings.font_input = None;
            return;
        }
        #[cfg(any(debug_assertions, feature = "quality-check"))]
        if self.dashboard.open {
            return;
        }
        self.prepare_navigation(window, cx);
        if self.settings.page == Section::General && self.settings.font_input.is_none() {
            use gpui_kit::component::input::StepAction;
            let state = cx.new(|cx| {
                InputState::new(window, cx)
                    .min(80.)
                    .max(175.)
                    .step_by(|value, action, _| {
                        let target = font_step(value as u16, action == StepAction::Increment);
                        (f64::from(target) - value).abs()
                    })
                    .default_value(self.layout.font_percent.to_string())
            });
            cx.subscribe_in(
                &state,
                window,
                |view, input, event: &InputEvent, window, cx| {
                    if view.settings.font_input.as_ref() != Some(input) {
                        return;
                    }
                    let value = input.read(cx).value();
                    if matches!(event, InputEvent::Change)
                        && let Ok(n) = value.parse::<u16>()
                        && (80..=175).contains(&n)
                    {
                        view.layout.font_percent = n;
                        crate::ui::theme::set_font_percent(cx, n);
                        cx.notify();
                    } else if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                        input.update(cx, |i, cx| {
                            i.set_value(view.layout.font_percent.to_string(), window, cx);
                        });
                    }
                },
            )
            .detach();
            self.settings.font_input = Some(state);
        }
        if self.settings.page == Section::Media
            && self.settings.cache_input.is_none()
            && let Some(data) = &self.settings.data
        {
            let value = (data.cache.max_size_bytes / GIB).to_string();
            self.settings.limit = cache_limit(&value);
            let state = cx.new(|cx| InputState::new(window, cx).default_value(value));
            cx.subscribe(&state, |view, editor, event: &InputEvent, cx| {
                if view.settings.cache_input.as_ref() == Some(&editor)
                    && matches!(event, InputEvent::Change)
                {
                    view.settings.limit = cache_limit(&editor.read(cx).value());
                    cx.notify();
                }
            })
            .detach();
            self.settings.cache_input = Some(state);
        }
        if matches!(self.settings.page, Section::Display | Section::Media)
            && self.settings.sliders.is_none()
        {
            let mut slider = |min, max, step, value: f32, change: fn(&mut Viewer, f32)| {
                let state = cx.new(|_| {
                    SliderState::new()
                        .min(min)
                        .max(max)
                        .step(step)
                        .default_value(value)
                });
                cx.subscribe(&state, move |view, _, event: &SliderEvent, cx| {
                    if let SliderEvent::Change(SliderValue::Single(n)) = event {
                        change(view, *n);
                        cx.notify();
                    }
                })
                .detach();
                state
            };
            self.settings.sliders = Some(Sliders {
                zoom: slider(
                    50.,
                    400.,
                    25.,
                    f32::from(self.layout.sensitivity),
                    |view, n| {
                        view.layout.sensitivity = n as u16;
                    },
                ),
                prefetch: slider(
                    0.,
                    oxy_core::resources::neighbors::MAX_COUNT as f32,
                    1.,
                    self.layout.prefetch as f32,
                    |view, n| {
                        if view.layout.prefetch != n as usize {
                            view.layout.prefetch = n as usize;
                            view.services.reset_prefetch();
                        }
                    },
                ),
                video_opacity: slider(
                    10.,
                    100.,
                    1.,
                    f32::from(self.layout.video_controls_opacity),
                    |view, n| {
                        view.layout.video_controls_opacity = n as u8;
                    },
                ),
            });
        }
    }
}
fn font_step(current: u16, increase: bool) -> u16 {
    let sizes = [80, 100, 125, 150, 175];
    if increase {
        sizes.into_iter().find(|&n| n > current).unwrap_or(175)
    } else {
        sizes.into_iter().rev().find(|&n| n < current).unwrap_or(80)
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    #[test]
    fn font_steps_follow_the_presets_and_clamp() {
        for (n, down, up) in [
            (80, 80, 100),
            (100, 80, 125),
            (127, 125, 150),
            (175, 150, 175),
        ] {
            assert_eq!((font_step(n, false), font_step(n, true)), (down, up));
        }
    }
    #[test]
    fn limit_accepts_only_whole_gib_in_range() {
        for value in [
            "",
            "0",
            "501",
            "3.5",
            "-1",
            "1e2",
            "999999999999999999999999",
        ] {
            assert_eq!(cache_limit(value), None);
        }
        assert_eq!(cache_limit("1"), Some(GIB));
        assert_eq!(cache_limit(" 500 "), Some(500 * GIB));
    }
}
