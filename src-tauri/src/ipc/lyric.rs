use serde_json::{json, Value};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Size};

use crate::ipc::emit_to;
use crate::AppState;

pub fn handle_login_cookie(app: &AppHandle, cookie: &str) {
    emit_to(app, "main", "send-cookies", vec![json!(cookie)]);
}

pub async fn handle_invoke(
    app: &AppHandle,
    _from: &str,
    channel: &str,
    _args: &[Value],
) -> Result<Value, String> {
    let state = app.state::<Arc<AppState>>();
    match channel {
        "desktop-lyric:get-option" => {
            let config = state.store_get("lyric.config").unwrap_or_else(|| json!({}));
            if let Some(win) = app.get_webview_window("lyric") {
                let _ = win.emit("splayer://ipc/desktop-lyric:update-option", json!({"args": [config.clone()]}));
            }
            Ok(config)
        }
        "desktop-lyric:get-bounds" => {
            let Some(win) = app.get_webview_window("lyric") else { return Ok(json!({})) };
            let scale = win.scale_factor().unwrap_or(1.0);
            let pos = win.outer_position().ok();
            let size = win.inner_size().ok();
            match (pos, size) {
                (Some(pos), Some(size)) => Ok(json!({
                    "x": pos.x as f64 / scale,
                    "y": pos.y as f64 / scale,
                    "width": size.width as f64 / scale,
                    "height": size.height as f64 / scale
                })),
                _ => Ok(json!({})),
            }
        }
        "desktop-lyric:get-screen-size" => {
            let monitor = if let Some(win) = app.get_webview_window("main") {
                win.primary_monitor().ok().flatten()
            } else {
                None
            };
            if let Some(m) = monitor {
                let scale = m.scale_factor();
                let area = m.work_area();
                Ok(json!({
                    "width": area.size.width as f64 / scale,
                    "height": area.size.height as f64 / scale
                }))
            } else {
                Ok(json!({"width": 1920, "height": 1080}))
            }
        }
        "desktop-lyric:get-virtual-screen-bounds" => {
            let monitors = app
                .get_webview_window("main")
                .and_then(|w| w.available_monitors().ok())
                .unwrap_or_default();
            if monitors.is_empty() {
                return Ok(json!({"minX": 0, "minY": 0, "maxX": 1920, "maxY": 1080}));
            }
            let mut min_x = f64::MAX;
            let mut min_y = f64::MAX;
            let mut max_x = f64::MIN;
            let mut max_y = f64::MIN;
            for m in monitors {
                let scale = m.scale_factor();
                let area = m.work_area();
                let x = area.position.x as f64 / scale;
                let y = area.position.y as f64 / scale;
                let w = area.size.width as f64 / scale;
                let h = area.size.height as f64 / scale;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x + w);
                max_y = max_y.max(y + h);
            }
            Ok(json!({"minX": min_x, "minY": min_y, "maxX": max_x, "maxY": max_y}))
        }
        _ => Err(format!("Unknown lyric invoke {channel}")),
    }
}

pub async fn handle_send(app: &AppHandle, _from: &str, channel: &str, args: &[Value]) {
    let state = app.state::<Arc<AppState>>();
    match channel {
        "desktop-lyric:toggle" => {
            let val = super::bool_arg(args, 0);
            state.tray.lock().unwrap().desktop_lyric_show = val;
            crate::services::tray::refresh_tray(app);
            if val {
                let existing = app.get_webview_window("lyric");
                let lyric_win = if existing.is_none() {
                    crate::windows::create_lyric_window(app, &state)
                } else {
                    existing
                };
                if let Some(win) = lyric_win {
                    let is_locked = state.lyric_state.lock().unwrap().is_locked;
                    if is_locked {
                        let _ = win.set_ignore_cursor_events(true);
                    }
                    let _ = win.set_always_on_top(true);
                }
            } else if let Some(win) = app.get_webview_window("lyric") {
                let _ = win.close();
            }
        }
        "desktop-lyric:update-data" => {
            if let Some(win) = app.get_webview_window("lyric") {
                let data = args.first().cloned().unwrap_or(Value::Null);
                let _ = win.emit("splayer://ipc/desktop-lyric:update-data", json!({"args": [data]}));
            }
        }
        "desktop-lyric:set-option" => {
            let option = args.first().cloned().unwrap_or(Value::Null);
            let callback = args.get(1).and_then(|v| v.as_bool()).unwrap_or(false);
            if option.is_null() {
                return;
            }
            let prev = state.store_get("lyric.config").unwrap_or_else(|| json!({}));
            let mut new_option = option.clone();
            if let (Some(prev_obj), Some(new_obj)) = (prev.as_object(), option.as_object()) {
                let mut merged = prev_obj.clone();
                for (k, v) in new_obj {
                    merged.insert(k.clone(), v.clone());
                }
                new_option = Value::Object(merged);
            }
            state.store_set("lyric.config", new_option.clone());
            if callback {
                if let Some(win) = app.get_webview_window("lyric") {
                    let _ = win.emit(
                        "splayer://ipc/desktop-lyric:update-option",
                        json!({"args": [new_option.clone()]}),
                    );
                }
            }
            if app.get_webview_window("main").is_some() {
                emit_to(app, "main", "desktop-lyric:update-option", vec![new_option]);
            }
        }
        "play-status-change" => {
            let status = args.first().cloned().unwrap_or(Value::Null);
            {
                let mut tray = state.tray.lock().unwrap();
                tray.play_state = if status.as_bool().unwrap_or(false) { "play".into() } else { "pause".into() };
                let mut cur = state.current_play_state.lock().unwrap();
                *cur = status.as_bool().unwrap_or(false);
            }
            if let Some(win) = app.get_webview_window("lyric") {
                let _ = win.emit(
                    "splayer://ipc/desktop-lyric:update-data",
                    json!({"args": [{"playStatus": status}]}),
                );
            }
            crate::services::tray::refresh_tray(app);
        }
        "play-lyric-change" => {
            let lyric_data = args.first().cloned().unwrap_or(Value::Null);
            if lyric_data.is_null() {
                return;
            }
            if let Some(win) = app.get_webview_window("lyric") {
                let _ = win.emit(
                    "splayer://ipc/desktop-lyric:update-data",
                    json!({"args": [lyric_data]}),
                );
            }
        }
        "desktop-lyric:move" => {
            let x = super::f64_arg(args, 0);
            let y = super::f64_arg(args, 1);
            let width = super::f64_arg(args, 2);
            let height = super::f64_arg(args, 3);
            if let Some(win) = app.get_webview_window("lyric") {
                let _ = win.set_position(LogicalPosition::new(x, y));
                let _ = win.set_size(Size::Logical(LogicalSize::new(width, height)));
            }
            let mut store = state.store.lock().unwrap();
            store.set("lyric.x", json!(x));
            store.set("lyric.y", json!(y));
            store.set("lyric.width", json!(width));
            store.set("lyric.height", json!(height));
        }
        "desktop-lyric:resize" => {
            let width = super::f64_arg(args, 0);
            let height = super::f64_arg(args, 1);
            if let Some(win) = app.get_webview_window("lyric") {
                let _ = win.set_size(Size::Logical(LogicalSize::new(width, height)));
            }
            state.store_set("lyric.width", json!(width));
            state.store_set("lyric.height", json!(height));
        }
        "desktop-lyric:set-height" => {
            let height = super::f64_arg(args, 0);
            if let Some(win) = app.get_webview_window("lyric") {
                if let Ok(size) = win.inner_size() {
                    let scale = win.scale_factor().unwrap_or(1.0);
                    let width = size.width as f64 / scale;
                    let _ = win.set_size(Size::Logical(LogicalSize::new(width, height)));
                }
            }
            state.store_set("lyric.height", json!(height));
        }
        "desktop-lyric:toggle-fixed-size" => {
            let options = args.first().cloned().unwrap_or(Value::Null);
            let width = options.get("width").and_then(|v| v.as_f64()).unwrap_or(800.0);
            let height = options.get("height").and_then(|v| v.as_f64()).unwrap_or(180.0);
            let fixed = options.get("fixed").and_then(|v| v.as_bool()).unwrap_or(false);
            if let Some(win) = app.get_webview_window("lyric") {
                if fixed {
                    let _ = win.set_max_size(Some(Size::Logical(LogicalSize::new(width, height))));
                } else {
                    let _ = win.set_max_size(Some(Size::Logical(LogicalSize::new(1400.0, 360.0))));
                }
            }
        }
        "desktop-lyric:request-data" => {
            if app.get_webview_window("lyric").is_some() && app.get_webview_window("main").is_some() {
                emit_to(app, "main", "desktop-lyric:request-data", vec![]);
            }
        }
        "desktop-lyric:close" => {
            if let Some(win) = app.get_webview_window("lyric") {
                let _ = win.close();
            }
        }
        "desktop-lyric:toggle-lock" => {
            let options = args.first().cloned().unwrap_or(Value::Null);
            let lock = options.get("lock").and_then(|v| v.as_bool()).unwrap_or(false);
            let temp = options.get("temp").and_then(|v| v.as_bool()).unwrap_or(false);
            if !temp {
                state.lyric_state.lock().unwrap().is_locked = lock;
                state.tray.lock().unwrap().desktop_lyric_lock = lock;
                crate::services::tray::refresh_tray(app);
            }
            if let Some(win) = app.get_webview_window("lyric") {
                if lock {
                    let _ = win.set_ignore_cursor_events(true);
                } else {
                    let _ = win.set_ignore_cursor_events(false);
                }
            }
            if temp {
                return;
            }
            state.store_set("lyric.config.isLock", json!(lock));
            let config = state.store_get("lyric.config").unwrap_or_else(|| json!({}));
            if app.get_webview_window("main").is_some() {
                emit_to(app, "main", "desktop-lyric:update-option", vec![config]);
            }
        }
        _ => {}
    }
}
