use crate::state::AppState;
use oxy_core::contracts::{
    AssetTagAssignment, AssetTagAssignmentsByPath, CustomTag, CustomTagId, TagDeleteImpact,
    TagSyncStatus,
};
use std::{path::PathBuf, sync::Arc};
use tauri::State;

#[tauri::command]
pub(crate) fn list_custom_tags(state: State<'_, AppState>) -> Result<Vec<CustomTag>, String> {
    state.tags.custom_tags().map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) async fn get_asset_tag_assignments(
    paths: Vec<PathBuf>,
    state: State<'_, AppState>,
) -> Result<Vec<AssetTagAssignment>, String> {
    let tags = Arc::clone(&state.tags);
    tauri::async_runtime::spawn_blocking(move || {
        tags.asset_tag_assignments(&paths)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn get_asset_tag_assignments_by_path(
    paths: Vec<PathBuf>,
    state: State<'_, AppState>,
) -> Result<Vec<AssetTagAssignmentsByPath>, String> {
    let tags = Arc::clone(&state.tags);
    tauri::async_runtime::spawn_blocking(move || {
        tags.asset_tag_assignments_by_path(&paths)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn get_asset_tag_source_kinds(
    path: PathBuf,
    tag_id: CustomTagId,
    state: State<'_, AppState>,
) -> Result<Vec<String>, String> {
    let tags = Arc::clone(&state.tags);
    tauri::async_runtime::spawn_blocking(move || {
        tags.asset_tag_source_kinds(&path, tag_id)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) fn create_custom_tag(
    parent_id: Option<CustomTagId>,
    name: String,
    state: State<'_, AppState>,
) -> Result<CustomTag, String> {
    state
        .tags
        .create_custom_tag(parent_id, &name)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) fn update_custom_tag(
    id: CustomTagId,
    parent_id: Option<CustomTagId>,
    name: String,
    state: State<'_, AppState>,
) -> Result<CustomTag, String> {
    let tag = state
        .tags
        .update_custom_tag(id, parent_id, &name)
        .map_err(|error| error.to_string())?;
    state.tag_sync.schedule();
    Ok(tag)
}

#[tauri::command]
pub(crate) fn get_custom_tag_delete_impact(
    id: CustomTagId,
    state: State<'_, AppState>,
) -> Result<TagDeleteImpact, String> {
    state
        .tags
        .custom_tag_delete_impact(id)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) fn delete_custom_tag(
    id: CustomTagId,
    state: State<'_, AppState>,
) -> Result<TagDeleteImpact, String> {
    let impact = state
        .tags
        .delete_custom_tag(id)
        .map_err(|error| error.to_string())?;
    state.tag_sync.schedule();
    Ok(impact)
}

#[tauri::command]
pub(crate) fn set_asset_custom_tag(
    paths: Vec<PathBuf>,
    tag_id: CustomTagId,
    assigned: bool,
    state: State<'_, AppState>,
) -> Result<(), String> {
    state
        .tags
        .set_asset_tag(&paths, tag_id, assigned)
        .map_err(|error| error.to_string())?;
    state.tag_sync.schedule();
    Ok(())
}

#[tauri::command]
pub(crate) fn get_tag_sync_status(state: State<'_, AppState>) -> Result<TagSyncStatus, String> {
    state
        .tags
        .tag_sync_status()
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) fn retry_tag_xmp_sync(state: State<'_, AppState>) {
    state.tag_sync.schedule();
}

#[tauri::command]
pub(crate) async fn tag_browse_revision(state: State<'_, AppState>) -> Result<String, String> {
    let browse = Arc::clone(&state.browse);
    tauri::async_runtime::spawn_blocking(move || browse.tag_revision())
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn tag_browse_tree(
    state: State<'_, AppState>,
) -> Result<oxy_core::contracts::TagBrowseTree, String> {
    let browse = Arc::clone(&state.browse);
    tauri::async_runtime::spawn_blocking(move || browse.tag_tree())
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn tag_browse_page(
    query: oxy_core::contracts::TagBrowseQuery,
    offset: usize,
    state: State<'_, AppState>,
) -> Result<oxy_core::contracts::TagBrowsePage, String> {
    let browse = Arc::clone(&state.browse);
    tauri::async_runtime::spawn_blocking(move || browse.tag_page(query, offset))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn start_tag_scan(
    root: Option<PathBuf>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let scan = Arc::clone(&state.tag_scan);
    tauri::async_runtime::spawn_blocking(move || scan.start(root))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) fn tag_scan_status(state: State<'_, AppState>) -> oxy_core::contracts::TagScanStatus {
    state.tag_scan.status()
}

#[tauri::command]
pub(crate) fn cancel_tag_scan(state: State<'_, AppState>) {
    state.tag_scan.cancel();
}

#[tauri::command]
pub(crate) fn set_tag_scan_paused(paused: bool, state: State<'_, AppState>) {
    state.tag_scan.set_paused(paused);
}

#[tauri::command]
pub(crate) fn warm_tag_directory(
    root: PathBuf,
    directory: PathBuf,
    snapshot_revision: u64,
    state: State<'_, AppState>,
) -> Result<(), String> {
    state.tag_scan.warm(root, directory, snapshot_revision)
}

#[tauri::command]
pub(crate) fn stop_warming_tags(state: State<'_, AppState>) {
    state.tag_scan.stop_warming();
}

#[tauri::command]
pub(crate) async fn set_tag_display_directory(
    root: PathBuf,
    directory: PathBuf,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let browse = Arc::clone(&state.browse);
    tauri::async_runtime::spawn_blocking(move || browse.set_tag_display_directory(root, directory))
        .await
        .map_err(|error| error.to_string())?
}
