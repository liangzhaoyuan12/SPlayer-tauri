use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use splayer_server::HostBridge;
use tauri::{AppHandle, Manager};

use crate::logger;
use crate::AppState;

/// Bridges the in-process Rust API server to Tauri's window / store / IPC layer.
pub struct TauriHost {
    app: AppHandle,
}

impl TauriHost {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

fn map_label(label: &str) -> &str {
    match label {
        "taskbar" => "taskbar-lyric",
        other => other,
    }
}

impl HostBridge for TauriHost {
    fn window_exists(&self, label: &str) -> bool {
        self.app.get_webview_window(map_label(label)).is_some()
    }

    fn emit_to(&self, label: &str, channel: &str, args: Vec<Value>) -> bool {
        let label = map_label(label);
        if self.app.get_webview_window(label).is_none() {
            return false;
        }
        if channel == "__probe__" {
            return true;
        }
        crate::ipc::emit_to(&self.app, label, channel, args);
        true
    }

    fn track_info(&self) -> Value {
        handle_track_info(&self.app)
    }

    fn store_get(&self, key: &str) -> Option<Value> {
        let state = self.app.state::<Arc<AppState>>();
        state.store_get(key)
    }

    fn log(&self, level: &str, scope: &str, message: &str) {
        match level {
            "error" => logger::error(scope, message),
            "warn" => logger::warn(scope, message),
            "debug" => logger::debug(scope, message),
            "log" => logger::log(scope, message),
            _ => logger::info(scope, message),
        }
    }
}

pub fn handle_track_info(app: &AppHandle) -> Value {
    if app.get_webview_window("main").is_none() {
        return json!({"ok": false, "error": "主窗口未找到"});
    }
    let state = app.state::<Arc<AppState>>();
    let (tx, rx) = std::sync::mpsc::channel();
    state.track_waiters.lock().unwrap().push(tx);
    crate::ipc::emit_to(app, "main", "request-track-info", vec![]);
    match rx.recv_timeout(Duration::from_millis(2000)) {
        Ok(value) => json!({"ok": true, "data": value}),
        Err(_) => json!({"ok": false, "error": "获取播放信息超时"}),
    }
}

pub fn complete_track_info(app: &AppHandle, value: Value) {
    let state = app.state::<Arc<AppState>>();
    let mut waiters = state.track_waiters.lock().unwrap();
    if !waiters.is_empty() {
        let waiter = waiters.remove(0);
        let _ = waiter.send(value);
    }
}

#[allow(dead_code)]
pub fn receiver_alive(app: &AppHandle) -> bool {
    let state = app.state::<Arc<AppState>>();
    !state.is_quitting() && app.get_webview_window("main").is_some()
}

#[allow(dead_code)]
pub fn set_quitting_flag(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    state.quitting.store(true, std::sync::atomic::Ordering::SeqCst);
}
