//! Native photo workspace backed by one OxyApp per process.
#![cfg_attr(
    all(windows, not(debug_assertions), not(feature = "quality-check")),
    windows_subsystem = "windows"
)]

mod app;
mod browsing;
mod diagnostics;
mod inspector;
mod loupe;
mod operations;
mod settings;
mod shell;
mod ui;
mod workspace;

use app::{preview::Photo, services::Services};
use browsing::{catalog, grid, library::Library};
use diagnostics::perf;
use gpui::{FocusHandle, UniformListScrollHandle};
use inspector::management;
use oxy_core::contracts::{AssetDetails, MetadataProjection};
use shell::{bindings, input};
use std::{collections::VecDeque, path::PathBuf, time::Instant};
use workspace::{Layout, Session};

struct Viewer {
    #[cfg(any(debug_assertions, feature = "quality-check"))]
    dashboard: diagnostics::dashboard::Dashboard,
    services: Services,
    operations: operations::Operations,
    settings: settings::Settings,
    catalog: catalog::Catalog,
    bindings: bindings::Bindings,
    input_config: std::sync::Arc<oxy_core::contracts::InputConfig>,
    library: Library,
    roots: browsing::roots::Roots,
    imports: shell::drag::Imports,
    folder_search: browsing::directory::Search,
    history: browsing::history::History,
    management: management::Management,
    grid: grid::Grid,
    probe: Option<perf::GridProbe>,
    #[cfg(feature = "quality-check")]
    retirement: Option<Box<diagnostics::quality::Retirement>>,
    metadata: Option<MetadataProjection>,
    details: Option<Result<AssetDetails, String>>,
    paths: VecDeque<PathBuf>,
    zoom_probe: Option<loupe::probe::ZoomProbe>,
    smoke: bool,
    closing: Option<bool>,
    full_smoke: bool,
    smoke_watch: Option<gpui::Task<()>>,
    video: Option<gpui::Entity<loupe::video::Player>>,
    gallery_video: bool,
    loupe: loupe::Loupe,
    count: usize,
    backward: bool,
    layout: Layout,
    session: Session,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    modal_focus: FocusHandle,
    shortcuts: bool,
    show_filters: bool,
    finding: bool,
    input: input::Editor,
    picking: bool,
    photo: Option<Photo>,
    error: Option<String>,
    measure: Option<Instant>,
    delivery_refresh: app::DeliveryRefresh,
    zoom: bool,
    previous: std::sync::Weak<gpui::RenderImage>,
}

fn main() -> Result<(), String> {
    app::run()
}
