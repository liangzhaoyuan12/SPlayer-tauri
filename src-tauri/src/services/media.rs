use serde_json::{json, Value};

use crate::logger;
use tauri::AppHandle;

pub struct MediaService;

impl MediaService {
    pub fn init(app: &AppHandle, log_dir: &std::path::Path) -> Result<(), String> {
        let dir = log_dir.join("external-media-integration");
        std::fs::create_dir_all(&dir).ok();
        native_emi::initialize(dir.to_string_lossy().to_string()).map_err(|e| e.to_string())?;
        let app_for_cb = app.clone();
        let cb = std::sync::Arc::new(move |event: native_emi::SystemMediaEvent| {
            if let Ok(val) = serde_json::to_value(&event) {
                crate::ipc::emit_to(&app_for_cb, "main", "media-event", vec![val]);
            }
        });
        native_emi::register_event_handler(cb).map_err(|e| e.to_string())?;
        native_emi::enable_system_media().map_err(|e| e.to_string())?;
        logger::info("system", "Media integration initialized");
        Ok(())
    }

    pub fn shutdown() {
        native_emi::shutdown();
    }
}

fn bytes_from_value(v: &Value) -> Option<Vec<u8>> {
    if let Some(s) = v.get("__splayer_bytes__").and_then(|b| b.as_str()) {
        use base64::Engine;
        return base64::engine::general_purpose::STANDARD.decode(s).ok();
    }
    if let Some(arr) = v.as_array() {
        let bytes: Vec<u8> = arr.iter().filter_map(|x| x.as_u64().map(|n| n as u8)).collect();
        return Some(bytes);
    }
    None
}

pub fn handle_media_send(channel: &str, args: &[Value]) {
    let arg = args.first().cloned().unwrap_or(Value::Null);
    match channel {
        "media-update-metadata" => {
            let cover_data = arg.get("coverData").and_then(bytes_from_value);
            let payload = native_emi::MetadataParam {
                song_name: arg.get("songName").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                author_name: arg.get("authorName").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                album_name: arg.get("albumName").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                cover_data,
                original_cover_url: arg.get("originalCoverUrl").and_then(|v| v.as_str()).map(|s| s.to_string()),
                ncm_id: arg.get("ncmId").and_then(|v| v.as_i64()),
                duration: arg.get("duration").and_then(|v| v.as_f64()),
            };
            native_emi::update_metadata(payload);
        }
        "media-update-play-state" => {
            let status = arg.get("status").and_then(|v| v.as_str()).unwrap_or("Paused");
            let parsed = match status {
                "Playing" => native_emi::PlaybackStatus::Playing,
                _ => native_emi::PlaybackStatus::Paused,
            };
            native_emi::update_play_state(native_emi::PlayStatePayload { status: parsed });
        }
        "media-update-playback-rate" => {
            if let Some(rate) = arg.get("rate").and_then(|v| v.as_f64()) {
                native_emi::update_playback_rate(rate);
            }
        }
        "media-update-volume" => {
            if let Some(volume) = arg.get("volume").and_then(|v| v.as_f64()) {
                native_emi::update_volume(volume);
            }
        }
        "media-update-timeline" => {
            let current = arg.get("currentTime").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let total = arg.get("totalTime").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let seeked = arg.get("seeked").and_then(|v| v.as_bool());
            native_emi::update_timeline(native_emi::TimelinePayload {
                current_time: current,
                total_time: total,
                seeked,
            });
        }
        "media-update-play-mode" => {
            let is_shuffling = arg.get("isShuffling").and_then(|v| v.as_bool()).unwrap_or(false);
            let repeat_mode = match arg.get("repeatMode").and_then(|v| v.as_str()).unwrap_or("None") {
                "Track" => native_emi::RepeatMode::Track,
                "List" => native_emi::RepeatMode::List,
                _ => native_emi::RepeatMode::None,
            };
            native_emi::update_play_mode(native_emi::PlayModePayload {
                is_shuffling,
                repeat_mode,
            });
        }
        "discord-enable" => native_emi::enable_discord_rpc(),
        "discord-disable" => native_emi::disable_discord_rpc(),
        "discord-update-config" => {
            let show_when_paused = arg.get("showWhenPaused").and_then(|v| v.as_bool()).unwrap_or(false);
            let display_mode = match arg.get("displayMode").and_then(|v| v.as_str()) {
                Some("State") => Some(native_emi::DiscordDisplayMode::State),
                Some("Details") => Some(native_emi::DiscordDisplayMode::Details),
                Some("Name") => Some(native_emi::DiscordDisplayMode::Name),
                _ => None,
            };
            native_emi::update_discord_config(native_emi::DiscordConfigPayload {
                show_when_paused,
                display_mode,
            });
        }
        _ => {}
    }
}

#[allow(dead_code)]
pub fn media_debug() -> Value {
    json!({ "ok": true })
}
