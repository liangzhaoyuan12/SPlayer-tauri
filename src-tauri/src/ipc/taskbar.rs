use serde_json::Value;
use tauri::AppHandle;

use crate::services::taskbar as tb;

pub fn handle_get_option(app: &AppHandle) -> Result<Value, String> {
    tb::handle_get_option(app)
}

pub fn handle_broadcast(app: &AppHandle, channel: &str, args: &[Value]) {
    tb::handle_broadcast(app, channel, args);
}

pub async fn handle_send(app: &AppHandle, channel: &str, args: &[Value]) {
    tb::handle_send(app, channel, args).await;
}
