use serde_json::{json, Value};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

use crate::AppState;

pub async fn handle_invoke(app: &AppHandle, channel: &str, args: &[Value]) -> Result<Value, String> {
    let state = app.state::<Arc<AppState>>();
    match channel {
        "mpv-check-installed" => Ok(json!({"installed": state.mpv.check_installed()})),
        "mpv-start" => match state.mpv.start(None, None, true).await {
            Ok(()) => Ok(json!({"success": true})),
            Err(e) => Ok(json!({"success": false, "error": e})),
        },
        "mpv-play" => {
            let url = super::str_arg(args, 0);
            let title = super::opt_str_arg(args, 1);
            let auto_play = args.get(2).and_then(|v| v.as_bool()).unwrap_or(true);
            match state.mpv.play(url, title, auto_play).await {
                Ok(()) => Ok(json!({"success": true})),
                Err(e) => Ok(json!({"success": false, "error": e})),
            }
        }
        "mpv-get-audio-devices" => {
            let devices = state.mpv.get_audio_devices();
            Ok(json!({"success": true, "devices": devices}))
        }
        "mpv-set-audio-device" => {
            let device_id = super::str_arg(args, 0);
            state.mpv.set_audio_device(device_id);
            Ok(json!({"success": true}))
        }
        "mpv-get-current-audio-device" => {
            Ok(json!({"success": true, "deviceId": state.mpv.get_current_audio_device()}))
        }
        _ => Err(format!("Unknown mpv invoke {channel}")),
    }
}

pub fn handle_send(app: &AppHandle, channel: &str, args: &[Value]) {
    let state = app.state::<Arc<AppState>>();
    match channel {
        "mpv-stop" => {
            let mpv = state.mpv.clone();
            tauri::async_runtime::spawn(async move {
                mpv.stop().await;
            });
        }
        "mpv-pause" => state.mpv.pause(),
        "mpv-resume" => state.mpv.resume(),
        "mpv-seek" => state.mpv.seek(super::f64_arg(args, 0)),
        "mpv-set-volume" => state.mpv.set_volume(super::f64_arg(args, 0)),
        "mpv-set-rate" => state.mpv.set_rate(super::f64_arg(args, 0)),
        _ => {}
    }
}
