use serde_json::Value;
use tauri::AppHandle;

use crate::services::media::handle_media_send;

pub fn handle_send(_app: &AppHandle, channel: &str, args: &[Value]) {
    handle_media_send(channel, args);
}
