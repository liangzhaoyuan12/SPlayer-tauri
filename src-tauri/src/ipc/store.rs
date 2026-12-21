use serde_json::{json, Value};
use std::sync::Arc;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

use crate::AppState;

fn iso_time_str() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = secs / 86_400;
    let s = secs % 86_400;
    let z = days as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}-{:02}-{:02}",
        s / 3600,
        (s % 3600) / 60,
        s % 60
    )
}

pub async fn handle_invoke(app: &AppHandle, channel: &str, args: &[Value]) -> Result<Value, String> {
    let state = app.state::<Arc<AppState>>();
    match channel {
        "store-get" => {
            let key = super::str_arg(args, 0);
            Ok(state.store_get(&key).unwrap_or(Value::Null))
        }
        "store-set" => {
            let key = super::str_arg(args, 0);
            let value = args.get(1).cloned().unwrap_or(Value::Null);
            state.store_set(&key, value);
            Ok(json!(true))
        }
        "store-has" => {
            let key = super::str_arg(args, 0);
            Ok(json!(state.store.lock().unwrap().has(&key)))
        }
        "store-delete" => {
            let key = super::str_arg(args, 0);
            state.store.lock().unwrap().delete(&key);
            Ok(json!(true))
        }
        "store-reset" => {
            let keys: Option<Vec<String>> = args
                .first()
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect());
            state.store.lock().unwrap().reset(keys.as_deref());
            Ok(json!(true))
        }
        "store-export" => {
            let renderer_data = args.first().cloned().unwrap_or(Value::Null);
            let now = chrono_like_now();
            let time_str = iso_time_str();
            let filename = format!("SPlayer_Settings_v3.1.1_{time_str}.json");
            let picked = app
                .dialog()
                .file()
                .set_title("导出设置")
                .set_file_name(&filename)
                .add_filter("SPlayer Config", &["json"])
                .blocking_save_file();
            let Some(file_path) = picked else {
                return Ok(json!({"success": false, "error": "cancelled"}));
            };
            let path = file_path.into_path().map_err(|e| format!("{e:?}"))?;
            let store_snapshot = state.store.lock().unwrap().snapshot();
            let full_data = json!({
                "meta": {
                    "appName": "SPlayer",
                    "version": "3.1.1",
                    "timestamp": now,
                    "date": iso_date_full()
                },
                "electron": store_snapshot,
                "renderer": renderer_data
            });
            match std::fs::write(&path, serde_json::to_string_pretty(&full_data).unwrap_or_default()) {
                Ok(_) => Ok(json!({"success": true, "path": path.to_string_lossy()})),
                Err(e) => Ok(json!({"success": false, "error": e.to_string()})),
            }
        }
        "store-import" => {
            let picked = app
                .dialog()
                .file()
                .set_title("导入设置")
                .add_filter("SPlayer Config", &["json"])
                .blocking_pick_file();
            let Some(file_path) = picked else {
                return Ok(json!({"success": false, "error": "cancelled"}));
            };
            let path = file_path.into_path().map_err(|e| format!("{e:?}"))?;
            let content = match std::fs::read_to_string(&path) {
                Ok(c) => c,
                Err(e) => return Ok(json!({"success": false, "error": e.to_string()})),
            };
            let settings: Value = match serde_json::from_str(&content) {
                Ok(v) => v,
                Err(_) => return Ok(json!({"success": false, "error": "invalid_json"})),
            };
            if !settings.is_object() {
                return Ok(json!({"success": false, "error": "invalid_format"}));
            }
            {
                let mut store = state.store.lock().unwrap();
                if let Some(electron) = settings.get("electron") {
                    let mut merged = store.snapshot();
                    merge_json(&mut merged, electron);
                    store.set_snapshot(merged);
                } else if settings.get("renderer").is_none() && settings.get("meta").is_none() {
                    store.set_snapshot(settings.clone());
                }
            }
            Ok(json!({"success": true, "data": settings}))
        }
        _ => Err(format!("Unknown store channel {channel}")),
    }
}

fn merge_json(base: &mut Value, other: &Value) {
    match (base, other) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in b {
                match a.get_mut(k) {
                    Some(existing) => merge_json(existing, v),
                    None => {
                        a.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (a, b) => *a = b.clone(),
    }
}

fn chrono_like_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn iso_date_full() -> String {
    iso_time_str().replace('-', ":").replace('T', "T")
}
