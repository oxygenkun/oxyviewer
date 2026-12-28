//! Only the main window may display a video. The webview can request a
//! system picker, never supply a path or native handle.
use oxy_core::{
    contracts::{VideoAction, VideoState},
    playback::VideoSession,
};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
};
use tauri::{State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

#[derive(Default)]
pub(crate) struct VideoHost {
    active: Mutex<Option<(u32, Arc<VideoSession>)>>,
    sequence: AtomicU32,
    launch: std::sync::Once,
}
impl VideoHost {
    pub(crate) fn clear(&self) {
        self.sequence.fetch_add(1, Ordering::Relaxed);
        let old = self.active.lock().unwrap().take();
        drop(old);
    }
    fn install(&self, id: u32, player: VideoSession) -> Option<u32> {
        let mut active = self.active.lock().unwrap();
        if self.sequence.load(Ordering::Relaxed) != id {
            return None;
        }
        let old = active.replace((id, Arc::new(player)));
        drop(active);
        drop(old);
        Some(id)
    }
    fn session(&self, id: u32) -> Result<Arc<VideoSession>, String> {
        self.active
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(key, _)| *key == id)
            .map(|(_, p)| Arc::clone(p))
            .ok_or_else(|| "Video session closed".into())
    }
}

fn main_window(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == "main" {
        Ok(())
    } else {
        Err("Video is restricted to the main window".into())
    }
}

#[tauri::command]
pub(crate) async fn open_video(
    window: WebviewWindow,
    host: State<'_, VideoHost>,
    state: State<'_, crate::state::AppState>,
    launch_only: bool,
) -> Result<Option<u32>, String> {
    main_window(&window)?;
    let id = host
        .sequence
        .fetch_add(1, Ordering::Relaxed)
        .wrapping_add(1);
    let path = if launch_only {
        let mut path = None;
        host.launch.call_once(|| {
            let mut args = std::env::args_os().skip(1);
            if args.next().is_some_and(|v| v == "--video") {
                path = args.next().map(PathBuf::from);
            }
        });
        path
    } else {
        tauri::async_runtime::spawn_blocking(move || {
            window
                .dialog()
                .file()
                .blocking_pick_file()
                .map(|file| file.into_path().map_err(|e| e.to_string()))
                .transpose()
        })
        .await
        .map_err(|e| e.to_string())??
    };
    let Some(path) = path else { return Ok(None) };
    if host.sequence.load(Ordering::Relaxed) != id {
        return Ok(None);
    }
    Ok(host.install(
        id,
        VideoSession::open(&state.runtime, &state.video_preferences, path)
            .map_err(|e| e.to_string())?,
    ))
}

#[tauri::command]
pub(crate) async fn open_gallery_video(
    window: WebviewWindow,
    host: State<'_, VideoHost>,
    state: State<'_, crate::state::AppState>,
    session_id: String,
    asset: oxy_core::contracts::AssetSummary,
) -> Result<Option<u32>, String> {
    main_window(&window)?;
    let id = host
        .sequence
        .fetch_add(1, Ordering::Relaxed)
        .wrapping_add(1);
    let browse = state.browse.clone();
    let source =
        tauri::async_runtime::spawn_blocking(move || browse.video_source(&session_id, &asset))
            .await
            .map_err(|e| e.to_string())??;
    if host.sequence.load(Ordering::Relaxed) != id {
        return Ok(None);
    }
    Ok(host.install(
        id,
        VideoSession::open_observed(&state.runtime, &state.video_preferences, source)
            .map_err(|e| e.to_string())?,
    ))
}

#[tauri::command]
pub(crate) fn update_video(
    window: WebviewWindow,
    host: State<'_, VideoHost>,
    id: u32,
    action: Option<VideoAction>,
    rect: Option<[f64; 4]>,
    controls: Option<[f64; 4]>,
    controls_opacity: Option<u8>,
) -> Result<VideoState, String> {
    main_window(&window)?;
    let player = host.session(id)?;
    if let Some(rect) = rect {
        let surface = Arc::downgrade(&player.presentation);
        #[cfg(not(target_os = "macos"))]
        {
            use raw_window_handle::HasWindowHandle;
            // Binary cutouts leave the opacity transition to the WebView.
            let _ = controls_opacity;
            let scale = window.scale_factor().map_err(|e| e.to_string())?;
            let height = f64::from(window.inner_size().map_err(|e| e.to_string())?.height) / scale;
            let [x, bottom, w, h] = rect;
            let owner = window.clone();
            window
                .run_on_main_thread(move || {
                    if let Some(surface) = surface.upgrade()
                        && let Ok(handle) = owner.window_handle()
                    {
                        surface.attach(
                            handle.as_raw(),
                            [x, height - bottom - h, w, h],
                            scale,
                            controls,
                        );
                    }
                })
                .map_err(|e| e.to_string())?;
        }
        #[cfg(target_os = "macos")]
        window
            .with_webview(move |view| {
                if let Some(surface) = surface.upgrade() {
                    // SAFETY: Tauri calls with a live WKWebView on the main thread.
                    unsafe {
                        surface.attach_window_rect(
                            view.inner().cast(),
                            rect,
                            controls,
                            controls_opacity.unwrap_or(100),
                        );
                    }
                }
            })
            .map_err(|e| e.to_string())?;
    }
    if let Some(action) = action {
        player.control(action)?;
    }
    player.state()
}

#[tauri::command]
pub(crate) fn close_video(
    window: WebviewWindow,
    host: State<'_, VideoHost>,
    id: u32,
) -> Result<(), String> {
    main_window(&window)?;
    let old = host.active.lock().unwrap().take_if(|(key, _)| *key == id);
    drop(old);
    Ok(())
}

#[tauri::command]
pub(crate) async fn list_video_luts(
    window: WebviewWindow,
    state: State<'_, crate::state::AppState>,
) -> Result<Vec<oxy_core::contracts::VideoLut>, String> {
    main_window(&window)?;
    let luts = state.video_preferences.luts.clone();
    tauri::async_runtime::spawn_blocking(move || luts.list())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn import_video_lut(
    window: WebviewWindow,
    state: State<'_, crate::state::AppState>,
) -> Result<Option<oxy_core::contracts::VideoLut>, String> {
    main_window(&window)?;
    let luts = state.video_preferences.luts.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(file) = window
            .dialog()
            .file()
            .add_filter("3D LUT", &["cube", "CUBE"])
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = file.into_path().map_err(|e| e.to_string())?;
        luts.import(&path).map(Some).map_err(|e| {
            format!(
                "{}: {e}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )
        })
    })
    .await
    .map_err(|e| e.to_string())?
}
