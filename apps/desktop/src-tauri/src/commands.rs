mod about;
mod burst;
mod drag;
mod external_apps;
mod folder;
pub(crate) use about::*;
pub(crate) use burst::*;
pub(crate) use drag::*;
pub(crate) use external_apps::*;
mod global_people;
mod library;
mod metadata;
pub(crate) use global_people::*;
mod people_analysis;
mod preview;
mod raw;
mod system;
mod tags;

pub(crate) use folder::*;
pub(crate) use library::*;
pub(crate) use metadata::*;
pub(crate) use people_analysis::*;
pub(crate) use preview::*;
pub(crate) use raw::*;
pub(crate) use system::*;
pub(crate) use tags::*;

#[tauri::command]
pub(crate) fn get_input_config(
    state: tauri::State<'_, crate::state::AppState>,
) -> oxy_core::contracts::InputConfig {
    (*state.input_config.snapshot()).clone()
}

#[tauri::command]
pub(crate) async fn edit_input_config(
    state: tauri::State<'_, crate::state::AppState>,
) -> Result<(), String> {
    let config = state.input_config.clone();
    tauri::async_runtime::spawn_blocking(move || config.edit())
        .await
        .map_err(|error| error.to_string())?
}
