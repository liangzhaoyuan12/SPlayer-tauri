use serde_json::Value;
use tauri::AppHandle;

use crate::services::updater;

pub async fn handle_send(app: &AppHandle, channel: &str, args: &[Value]) {
    match channel {
        "check-update" => {
            let show_tip = args.first().and_then(|v| v.as_bool()).unwrap_or(false);
            let app_clone = app.clone();
            tauri::async_runtime::spawn(async move {
                updater::check_update(&app_clone, show_tip).await;
            });
        }
        "start-download-update" => {
            let app_clone = app.clone();
            tauri::async_runtime::spawn(async move {
                updater::start_download_update(&app_clone).await;
            });
        }
        "install-update" => {
            let app_clone = app.clone();
            tauri::async_runtime::spawn(async move {
                crate::quit_app(&app_clone).await;
            });
        }
        _ => {}
    }
}
