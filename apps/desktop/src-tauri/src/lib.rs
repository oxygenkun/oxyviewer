mod commands;
mod events;
mod state;
mod video;

use commands::*;
use state::AppState;
use tauri::{Emitter, Manager, http, webview::PageLoadEvent};

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_some_and(|name| !name.is_empty())
        && std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::env::var_os("GDK_BACKEND").is_none()
    {
        // Prefer an embeddable XWayland surface when available. GTK can
        // still open the photo browser if it must fall back to Wayland.
        #[link(name = "gdk-3")]
        unsafe extern "C" {
            fn gdk_set_allowed_backends(backends: *const std::ffi::c_char);
        }
        // SAFETY: before GTK initialization, with a static C string.
        unsafe { gdk_set_allowed_backends(c"x11,wayland".as_ptr()) };
    }
    let perf_harness = std::env::var_os("OXY_PERF_SCENARIO").is_some();
    let show_main = std::sync::Once::new();
    tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol(
            "oxy-media",
            move |context, request, responder| {
                let dispatched = perf_harness.then(std::time::Instant::now);
                let registry = context
                    .app_handle()
                    .state::<AppState>()
                    .media_resources
                    .clone();
                let protocol_heif = context.app_handle().state::<AppState>().heif.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let started = dispatched.map(|_| std::time::Instant::now());
                    // File-backed originals may live on a slow volume. Hold the read
                    // lease through materialization without blocking the WebView callback.
                    let response = (|| {
                        let parts = request
                            .uri()
                            .path()
                            .trim_start_matches('/')
                            .split('/')
                            .collect::<Vec<_>>();
                        if parts.len() == 2 && parts[0] == "resource" {
                            let resource = registry.resolve(parts[1]);
                            return match resource {
                                Some(resource) => {
                                    let body = registry.materialize_protocol(&resource);
                                    match body {
                                        Ok(body) => {
                                            let mut response = http::Response::builder()
                                                .status(http::StatusCode::OK)
                                                .header(http::header::CONTENT_TYPE, resource.media_type)
                                                .header(http::header::ACCESS_CONTROL_ALLOW_ORIGIN, "*");
                                            if let (Some(dispatched), Some(started)) = (dispatched, started) {
                                                response = response
                                                    .header("Timing-Allow-Origin", "*")
                                                    .header("Server-Timing", format!(
                                                        "dispatch;dur={:.3},materialize;dur={:.3}",
                                                        started.duration_since(dispatched).as_secs_f64() * 1000.0,
                                                        started.elapsed().as_secs_f64() * 1000.0,
                                                    ));
                                            }
                                            response.body(body).expect("valid resource protocol response")
                                        },
                                        Err(error) => {
                                            eprintln!(
                                                "media protocol materialization failed: {error}"
                                            );
                                            http::Response::builder()
                                                .status(http::StatusCode::NOT_FOUND)
                                                .header(
                                                    http::header::ACCESS_CONTROL_ALLOW_ORIGIN,
                                                    "*",
                                                )
                                                .body(Vec::new())
                                                .expect("valid missing resource response")
                                        }
                                    }
                                }
                                None => http::Response::builder()
                                    .status(http::StatusCode::NOT_FOUND)
                                    .header(http::header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                                    .body(Vec::new())
                                    .expect("valid missing resource response"),
                            };
                        }
                        let tile = if parts.len() == 5 && parts[0] == "tile" {
                            let generation = parts[2].parse().ok();
                            let x = parts[3].parse().ok();
                            let y = parts[4].parse().ok();
                            match (generation, x, y) {
                                (Some(generation), Some(x), Some(y)) => {
                                    protocol_heif.tile(parts[1], generation, x, y)
                                }
                                _ => None,
                            }
                        } else {
                            None
                        };
                        match tile {
                            Some(tile) => {
                                let (content_type, stride, body) = match tile.payload {
                                    oxy_media::HeifTileData::Jpeg(jpeg) => {
                                        ("image/jpeg", 0, jpeg.to_vec())
                                    }
                                    oxy_media::HeifTileData::Rgba { stride, bytes } => {
                                        ("application/octet-stream", stride, bytes.to_vec())
                                    }
                                };
                                http::Response::builder()
                                    .status(http::StatusCode::OK)
                                    .header(http::header::CONTENT_TYPE, content_type)
                                    .header(http::header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                                    .header("x-oxy-width", tile.width)
                                    .header("x-oxy-height", tile.height)
                                    .header("x-oxy-stride", stride)
                                    .body(body)
                                    .expect("valid tile protocol response")
                            }
                            None => http::Response::builder()
                                .status(http::StatusCode::NOT_FOUND)
                                .header(http::header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                                .body(Vec::new())
                                .expect("valid missing tile response"),
                        }
                    })();
                    responder.respond(response);
                });
            },
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_log::Builder::new()
                // HTTP trace logging includes body hex dumps. Large model
                // downloads must not turn their bytes into application logs.
                .level_for("ureq", tauri_plugin_log::log::LevelFilter::Warn)
                .level_for("ureq_proto", tauri_plugin_log::log::LevelFilter::Warn)
                .build(),
        )
        .on_page_load(move |webview, payload| {
            let window = webview.window();
            if window.label()=="main" && matches!(payload.event(), PageLoadEvent::Started)
                && let Some(host)=window.try_state::<video::VideoHost>(){
                host.clear();
            }
            // Dev reloads can occasionally leave the webview underneath the native title bar.
            // Reapplying decorations forces the native client area to be recalculated.
            let _ = window.set_decorations(true);

            #[cfg(target_os = "macos")]
            {
                let _ = window.set_title_bar_style(tauri::TitleBarStyle::Visible);
            }

            // Keep the initial blank WebView off screen. Reloads must not restore a hidden window.
            if window.label() == "main" && matches!(payload.event(), PageLoadEvent::Finished) {
                show_main.call_once(|| {
                    if let Err(error) = window.show() {
                        eprintln!("failed to show the main window: {error}");
                        window.app_handle().exit(1);
                        #[cfg(target_os = "macos")]
                        return;
                    }
                    // A CLI launch can show an inactive window with suspended
                    // WebKit frame callbacks. Only activate isolated replays.
                    #[cfg(target_os = "macos")]
                    if perf_harness && let Err(error) = window.set_focus() {
                        eprintln!("failed to focus the performance window: {error}");
                    }
                });
            }
        })
        .on_window_event(|window, event| {
            if window.label() == "debug-queues" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                    let _ = window.emit("debug-queue-visibility", false);
                }
                return;
            }
            if window.label() == "main" {
                match event {
                    tauri::WindowEvent::CloseRequested { .. } => {
                        // Hide before the WebView drops its surface and workers start draining.
                        let _ = window.hide();
                        window.state::<video::VideoHost>().clear();
                        window.app_handle().exit(0);
                    }
                    tauri::WindowEvent::Destroyed => window.app_handle().exit(0),
                    _ => {}
                }
            }
        })
        .setup(move |app| {
            let data_dir = if perf_harness {
                std::env::var_os("OXY_PERF_DATA_DIR")
                    .map(std::path::PathBuf::from)
                    .unwrap_or(app.path().app_data_dir()?)
            } else {
                app.path().app_data_dir()?
            };
            let cache_dir = if perf_harness {
                std::env::var_os("OXY_PERF_CACHE_DIR")
                    .map(std::path::PathBuf::from)
                    .unwrap_or(app.path().app_cache_dir()?)
            } else {
                app.path().app_cache_dir()?
            };
            let (core, core_events) = oxy_core::OxyApp::open(oxy_core::AppPaths::from_roots(data_dir, cache_dir))?;
            events::forward(app.handle().clone(), core_events);
            app.manage(core);
            app.manage(SelectedMedia::default());
            app.manage(video::VideoHost::default());

            create_debug_queue_window(app.handle())?;

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            video::open_video,
            video::list_video_luts,
            video::import_video_lut,
            video::open_gallery_video,
            video::update_video,
            video::close_video,
            start_asset_drag,
            get_input_config,
            edit_input_config,
            get_external_app_settings,
            update_external_app_settings,
            open_asset_with_application,
            open_asset_with_system_dialog,
            get_raw_decoder_status,
            retry_raw_full,
            open_raw_decoder_install_page,
            open_folder,
            list_assets,
            get_directory_tree,
            set_directory_expanded,
            collapse_directory_tree,
            set_active_directory,
            search_directories,
            retry_search_index,
            refresh_directory,
            set_media_selection,
            get_asset_details,
            request_metadata,
            scan_burst_groups,
            get_preview,
            cancel_preview_request,
            renew_media_resource,
            release_media_resource,
            reconcile_preview_schedule,
            upsert_preview_schedule,
            release_preview_schedule,
            get_cache_settings,
            update_cache_settings,
            clear_preview_cache,
            patch_metadata,
            sync_metadata_to_embedded,
            get_exiftool_status,
            configure_exiftool,
            install_exiftool,
            execute_file_operation,
            list_file_operation_recovery,
            recover_file_operation_state,
            open_in_file_manager,
            add_library_root,
            remove_library_root,
            plan_root_relocation,
            start_folder_migration,
            folder_migration_statuses,
            restore_folder_migration_source,
            folder_migration_selection,
            check_library_root,
            relocate_library_root,
            list_library_roots,
            reorder_library_roots,
            list_custom_tags,
            tag_browse_revision,
            tag_browse_tree,
            tag_browse_page,
            set_tag_display_directory,
            start_tag_scan,
            tag_scan_status,
            cancel_tag_scan,
            set_tag_scan_paused,
            warm_tag_directory,
            stop_warming_tags,
            get_person_models,
            get_person_operation,
            list_global_people,
            get_folder_people_workspace,
            save_global_person,
            review_person_tuples,
            set_global_person_reference,
            start_people_grouping,
            get_person_tuple_asset,
            save_person_tuple_geometry,
            set_global_person_tag,
            get_global_person_references,
            get_global_person_gallery,
            get_global_person_folders,
            start_person_model_download,
            import_person_model,
            cancel_person_operation,
            get_asset_tag_assignments,
            get_asset_tag_assignments_by_path,
            get_asset_tag_source_kinds,
            create_custom_tag,
            update_custom_tag,
            get_custom_tag_delete_impact,
            delete_custom_tag,
            set_asset_custom_tag,
            get_tag_sync_status,
            retry_tag_xmp_sync,
            cancel_job,
            get_heif_capabilities,
            start_heif_full,
            cancel_heif_decode,
            get_perf_scenario,
            get_app_info,
            check_for_updates,
            open_about_link,
            get_media_resource_stats,
            get_debug_queue_snapshot,
            open_debug_queue_window,
            close_debug_queue_window,
            write_perf_report
        ])
        .build(tauri::generate_context!())
        .expect("error while building OxyViewer")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::ExitRequested { .. }) {
                // Application-level quit can bypass the main window's close request.
                for window in app.webview_windows().values() {
                    let _ = window.hide();
                }
                app.state::<video::VideoHost>().clear();
                let core = app.state::<AppState>();
                if !core.shutdown(std::time::Duration::from_secs(5)) {
                    eprintln!("native work did not unwind before the shutdown deadline");
                }
                app.state::<events::EventAdapter>().join();
            }
        });
}
