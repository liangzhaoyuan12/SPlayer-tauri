pub mod bridge;
pub use splayer_server::host_tools;
pub mod ipc;
pub mod logger;
pub mod paths;
pub mod services;
pub mod state;
pub mod store;
pub mod windows;

use std::sync::Arc;
use tauri::{AppHandle, Manager};

use crate::paths::AppPaths;
use crate::state::AppState;
use crate::store::Store;

pub async fn shutdown_services(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    if state.is_quitting() {
        return;
    }
    state.set_quitting(true);
    logger::info("process", "Shutting down services...");
    state.shortcut.unregister_all(app);
    services::media::MediaService::shutdown();
    if let Some(win) = app.get_webview_window("taskbar-lyric") {
        let _ = win.close();
    }
    state.mpv.stop().await;
    state.mpv.terminate();
    state.server.socket.stop(&state.server).await;
    logger::info("process", "All services stopped");
}

pub async fn quit_app(app: &AppHandle) {
    shutdown_services(app).await;
    app.exit(0);
}

pub async fn restart_app(app: &AppHandle) {
    shutdown_services(app).await;
    if let Ok(exe) = std::env::current_exe() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let _ = std::process::Command::new(exe).args(args).spawn();
    }
    app.exit(0);
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            windows::show_main_window(app);
            services::taskbar::handle_protocol_args(app, &argv);
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    services::shortcut::handle_shortcut_event(app, shortcut, event);
                })
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .register_asynchronous_uri_scheme_protocol("splayer-media", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                let response = match app.try_state::<Arc<AppState>>() {
                    Some(state) => {
                        bridge::handle_media_protocol(state.server.clone(), request).await
                    }
                    None => tauri::http::Response::builder()
                        .status(503)
                        .body(Vec::new())
                        .unwrap_or_else(|_| tauri::http::Response::new(Vec::new())),
                };
                responder.respond(response);
            });
        })
        .invoke_handler(tauri::generate_handler![
            ipc::ipc_invoke,
            ipc::ipc_send,
            ipc::api::api_request,
            ipc::win_set_title,
            ipc::start_dragging,
            ipc::open_external
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            let resources_dir = if cfg!(debug_assertions) {
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources")
            } else {
                handle
                    .path()
                    .resource_dir()
                    .unwrap_or_else(|_| std::path::PathBuf::from("."))
            };
            let paths = AppPaths::new(resources_dir);
            logger::init_logger(&paths.logs_dir, paths.dev);

            let work_area = handle
                .primary_monitor()
                .ok()
                .flatten()
                .map(|m| {
                    let scale = m.scale_factor();
                    (
                        m.work_area().size.width as f64 / scale,
                        m.work_area().size.height as f64 / scale,
                    )
                });
            let defaults = store::build_defaults(&paths.user_data_dir, work_area);
            let store = Store::load(paths.config_file.clone(), defaults);
            let host = Arc::new(bridge::TauriHost::new(handle.clone()));
            let server_ctx = splayer_server::ServerContext::new(host);
            let state = Arc::new(AppState::new(
                &handle,
                paths.clone(),
                store,
                server_ctx.clone(),
            ));
            app.manage(state.clone());

            if let Err(e) = services::media::MediaService::init(&handle, &paths.logs_dir) {
                logger::warn("system", &format!("Media integration init failed: {e}"));
            }

            // API 全部在进程内通过 Tauri IPC 调用，不再启动本地 HTTP 端口。
            logger::info("server", "Rust API ready (in-process Tauri IPC)");
            let warm_ctx = server_ctx.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(error) = warm_ctx.xeapi.ensure_ready(&warm_ctx.direct_client).await {
                    warm_ctx.log_error("server", &format!("xeapi warmup failed: {error}"));
                }
            });

            let _main = windows::create_main_window(&handle, &state);

            services::tray::init_tray(&handle);
            services::taskbar::restore_taskbar_lyric(&handle);

            let auto_start = state
                .store_get("websocket.enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if auto_start {
                let state_ws = state.clone();
                tauri::async_runtime::spawn(async move {
                    let port = state_ws
                        .store_get("websocket.port")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(25885) as u16;
                    let res = state_ws
                        .server
                        .socket
                        .start(state_ws.server.clone(), port, true)
                        .await;
                    let ok = res.is_ok();
                    if !ok {
                        state_ws.store_set("websocket.enabled", serde_json::json!(false));
                        logger::warn("socket", "WebSocket 自动启动失败，已禁用");
                    } else {
                        state_ws.store_set(
                            "websocket",
                            serde_json::json!({"enabled": true, "port": port}),
                        );
                    }
                });
            }

            {
                use tauri_plugin_deep_link::DeepLinkExt;
                let app_dl = handle.clone();
                app.deep_link().on_open_url(move |event| {
                    for url in event.urls() {
                        let url_str = url.to_string();
                        if url_str.starts_with("orpheus://") {
                            services::taskbar::emit_protocol_url(&app_dl, &url_str);
                        }
                    }
                });
            }

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    app.run(|app_handle, event| {
        if let tauri::RunEvent::ExitRequested { .. } = event {
            let app_clone = app_handle.clone();
            tauri::async_runtime::spawn(async move {
                shutdown_services(&app_clone).await;
            });
        }
    });
}
