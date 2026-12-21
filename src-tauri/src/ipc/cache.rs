use base64::Engine;
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

use crate::logger;
use crate::services::cache::cache_result_ok;
use crate::AppState;

fn arg_to_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn value_to_bytes(v: &Value) -> Result<Vec<u8>, String> {
    if let Some(s) = v.as_str() {
        return Ok(s.as_bytes().to_vec());
    }
    if let Some(marker) = v.get("__splayer_bytes__").and_then(|x| x.as_str()) {
        return base64::engine::general_purpose::STANDARD
            .decode(marker)
            .map_err(|e| e.to_string());
    }
    if let Some(arr) = v.as_array() {
        return Ok(arr.iter().filter_map(|x| x.as_u64().map(|n| n as u8)).collect());
    }
    if let Some(obj) = v.as_object() {
        if let Some(data) = obj.get("data").and_then(|x| x.as_array()) {
            return Ok(data.iter().filter_map(|x| x.as_u64().map(|n| n as u8)).collect());
        }
    }
    Err("不支持的缓存写入数据类型".into())
}

pub async fn handle_invoke(app: &AppHandle, channel: &str, args: &[Value]) -> Result<Value, String> {
    let state = app.state::<Arc<AppState>>();
    match channel {
        "cache-list" => {
            let cache_type = super::str_arg(args, 0);
            let store = state.store.lock().unwrap().clone();
            match state.cache.list(&store, &cache_type) {
                Ok(items) => {
                    let data: Vec<Value> = items
                        .into_iter()
                        .map(|item| {
                            json!({
                                "key": item.key,
                                "size": item.size,
                                "atime": item.atime,
                                "mtime": item.mtime
                            })
                        })
                        .collect();
                    Ok(json!({"success": true, "data": data}))
                }
                Err(e) => Ok(json!({"success": false, "message": e})),
            }
        }
        "cache-get" => {
            let cache_type = super::str_arg(args, 0);
            let key = super::str_arg(args, 1);
            let store = state.store.lock().unwrap().clone();
            match state.cache.get(&store, &cache_type, &key) {
                Ok(Some(bytes)) => Ok(cache_result_ok(json!({
                    "__splayer_bytes__": base64::engine::general_purpose::STANDARD.encode(bytes)
                }))),
                Ok(None) => Ok(cache_result_ok(Value::Null)),
                Err(e) => Ok(json!({"success": false, "message": e})),
            }
        }
        "cache-put" => {
            let cache_type = super::str_arg(args, 0);
            let key = super::str_arg(args, 1);
            let data = args.get(2).cloned().unwrap_or(Value::Null);
            let store = state.store.lock().unwrap().clone();
            match value_to_bytes(&data).and_then(|b| state.cache.put(&store, &cache_type, &key, b)) {
                Ok(()) => Ok(cache_result_ok(Value::Null)),
                Err(e) => Ok(json!({"success": false, "message": e})),
            }
        }
        "cache-remove" => {
            let cache_type = super::str_arg(args, 0);
            let key = super::str_arg(args, 1);
            let store = state.store.lock().unwrap().clone();
            match state.cache.remove(&store, &cache_type, &key) {
                Ok(()) => Ok(cache_result_ok(Value::Null)),
                Err(e) => Ok(json!({"success": false, "message": e})),
            }
        }
        "cache-clear" => {
            let cache_type = super::str_arg(args, 0);
            let store = state.store.lock().unwrap().clone();
            match state.cache.clear(&store, &cache_type) {
                Ok(()) => Ok(cache_result_ok(Value::Null)),
                Err(e) => Ok(json!({"success": false, "message": e})),
            }
        }
        "cache-clear-all" => {
            let store = state.store.lock().unwrap().clone();
            match state.cache.clear_all(&store) {
                Ok(()) => Ok(cache_result_ok(Value::Null)),
                Err(e) => Ok(json!({"success": false, "message": e})),
            }
        }
        "cache-size" => {
            let store = state.store.lock().unwrap().clone();
            let size = state.cache.get_size(&store);
            Ok(cache_result_ok(json!(size)))
        }
        "music-cache-check" => {
            let id = arg_to_string(args.first());
            let quality = super::opt_str_arg(args, 1);
            let md5 = super::opt_str_arg(args, 2);
            let store = state.store.lock().unwrap().clone();
            match state.cache.music_cache_check(
                &store,
                &id,
                quality.as_deref().filter(|s| !s.is_empty()),
                md5.as_deref().filter(|s| !s.is_empty()),
            ) {
                Some(path) => Ok(json!(path)),
                None => Ok(Value::Null),
            }
        }
        "music-cache-download" => {
            let id = arg_to_string(args.first());
            let url = super::str_arg(args, 1);
            let quality = super::opt_str_arg(args, 2)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "standard".into());
            let store = state.store.lock().unwrap().clone();
            let _ = state.cache.init(&store);
            let _ = state.cache.check_and_clean(&store);
            let key = format!("{id}_{quality}.sc");
            let file_path = match state.cache.get_file_path(&store, "music", &key) {
                Ok(p) => p,
                Err(e) => return Ok(json!({"success": false, "message": e})),
            };
            if let Some(parent) = file_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let temp_path = format!("{}.tmp", file_path.to_string_lossy());
            let enable_http2 = state
                .store_get("enableDownloadHttp2")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let task = native_tools::DownloadTask::new();
            let on_progress: native_tools::ProgressCallback = Arc::new(|_| {});
            let res = task
                .download(
                    url,
                    temp_path.clone(),
                    None,
                    4,
                    None,
                    on_progress,
                    enable_http2,
                )
                .await;
            match res {
                Ok(()) => {
                    let temp = std::path::Path::new(&temp_path);
                    if !temp.exists() {
                        return Ok(json!({"success": false, "message": "下载失败：临时文件未创建"}));
                    }
                    let size = std::fs::metadata(temp).map(|m| m.len()).unwrap_or(0);
                    if size == 0 {
                        let _ = std::fs::remove_file(temp);
                        return Ok(json!({"success": false, "message": "下载的文件为空"}));
                    }
                    if let Err(e) = std::fs::rename(temp, &file_path) {
                        logger::error("cache", &format!("rename music cache failed: {e}"));
                        return Ok(json!({"success": false, "message": e.to_string()}));
                    }
                    let _ = state.cache.notify_file_change(&store, "music", &key);
                    Ok(json!({"success": true, "path": file_path.to_string_lossy()}))
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&temp_path);
                    logger::error("cache", &format!("Music download failed: {e}"));
                    Ok(json!({"success": false, "message": e.to_string()}))
                }
            }
        }
        _ => Err(format!("Unknown cache invoke {channel}")),
    }
}
