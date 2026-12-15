use crate::state::AppState;
use oxy_core::contracts::{
    AssetDetailsResult, EmbeddedSyncResult, JobId, MetadataPatch, MetadataProjection,
    MetadataRequestPriority,
};
use oxy_core::metadata::provider::ExiftoolStatus;
use std::{path::PathBuf, sync::Mutex};
use tauri::State;

/// Only the foreground selection pins an input between independent IPC calls.
/// Preloads and delayed details must never replace a newer selection.
#[derive(Default)]
pub(crate) struct SelectedMedia(Mutex<(u64, Option<oxy_media::MediaReadScope>)>);

impl SelectedMedia {
    pub(crate) fn content_opens(&self) -> Option<usize> {
        self.0
            .lock()
            .unwrap()
            .1
            .as_ref()
            .map(oxy_media::MediaReadScope::content_opens)
    }

    fn select(&self, generation: u64, path: Option<PathBuf>) {
        let next = path
            .as_deref()
            .and_then(oxy_media::MediaReadScope::for_path);
        let mut current = self.0.lock().unwrap();
        if generation > current.0 {
            let previous = std::mem::replace(&mut *current, (generation, next));
            drop(current);
            drop(previous);
        }
    }
}

#[tauri::command]
pub(crate) fn set_media_selection(
    path: Option<PathBuf>,
    generation: u64,
    selected: State<'_, SelectedMedia>,
) {
    selected.select(generation, path);
}

#[tauri::command]
pub(crate) async fn get_asset_details(
    path: PathBuf,
    state: State<'_, AppState>,
) -> Result<AssetDetailsResult, String> {
    let service = state.metadata_service.clone();
    tauri::async_runtime::spawn_blocking(move || service.details(path))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn request_metadata(
    paths: Vec<PathBuf>,
    priority: MetadataRequestPriority,
    state: State<'_, AppState>,
) -> Result<Vec<MetadataProjection>, String> {
    let service = state.metadata_service.clone();
    tauri::async_runtime::spawn_blocking(move || service.request(paths, priority))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn patch_metadata(
    paths: Vec<PathBuf>,
    patch: MetadataPatch,
    state: State<'_, AppState>,
) -> Result<JobId, String> {
    let receiver = state.metadata_service.patch(paths, patch)?;
    tauri::async_runtime::spawn_blocking(move || {
        receiver.recv().map_err(|error| error.to_string())?
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn sync_metadata_to_embedded(
    paths: Vec<PathBuf>,
    request_id: String,
    state: State<'_, AppState>,
) -> Result<EmbeddedSyncResult, String> {
    let receiver = state.metadata_service.sync_to_embedded(paths, request_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        receiver.recv().map_err(|error| error.to_string())?
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn get_exiftool_status(
    state: State<'_, AppState>,
) -> Result<ExiftoolStatus, String> {
    let receiver = state.metadata_service.provider_status()?;
    tauri::async_runtime::spawn_blocking(move || {
        receiver.recv().map_err(|error| error.to_string())?
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn configure_exiftool(
    path: PathBuf,
    state: State<'_, AppState>,
) -> Result<ExiftoolStatus, String> {
    let receiver = state.metadata_service.configure_provider(path)?;
    tauri::async_runtime::spawn_blocking(move || {
        receiver.recv().map_err(|error| error.to_string())?
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub(crate) async fn install_exiftool(state: State<'_, AppState>) -> Result<ExiftoolStatus, String> {
    let receiver = state.metadata_service.install_provider()?;
    tauri::async_runtime::spawn_blocking(move || {
        receiver.recv().map_err(|error| error.to_string())?
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod selection_tests {
    use super::*;

    #[test]
    fn stale_selection_cannot_retain_or_release_a_newer_photo() {
        let selected = SelectedMedia::default();
        selected.select(2, Some("image.png".into()));
        selected.select(1, None);
        assert_eq!(selected.content_opens(), Some(0));
        selected.select(3, None);
        selected.select(2, Some("image.jpg".into()));
        assert_eq!(selected.content_opens(), None);
    }
}
