use std::collections::HashMap;
use std::sync::Mutex;

use crate::logger;
use crate::AppState;
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutEvent, ShortcutState};

pub struct ShortcutService {
    pub channels: Mutex<HashMap<String, String>>,
}

impl ShortcutService {
    pub fn new() -> Self {
        Self {
            channels: Mutex::new(HashMap::new()),
        }
    }

    pub fn is_registered(&self, app: &AppHandle, accelerator: &str) -> bool {
        app.global_shortcut().is_registered(accelerator)
    }

    pub fn register(&self, app: &AppHandle, accelerator: &str, channel: &str) -> bool {
        let result = app.global_shortcut().register(accelerator);
        match result {
            Ok(_) => {
                let normalized = accelerator.parse::<Shortcut>().map(|s| s.to_string()).unwrap_or_else(|_| accelerator.to_string());
                self.channels.lock().unwrap().insert(normalized, channel.to_string());
                logger::info("shortcut", &format!("✅ Shortcut registered: {accelerator}"));
                true
            }
            Err(e) => {
                logger::error("shortcut", &format!("❌ Failed to register shortcut: {accelerator}: {e}"));
                false
            }
        }
    }

    pub fn register_all(&self, app: &AppHandle, all_shortcuts: &serde_json::Value) -> Option<Vec<String>> {
        let main_exists = app.get_webview_window("main").is_some();
        if !main_exists || !all_shortcuts.is_object() {
            return None;
        }
        self.unregister_all(app);
        let mut failed = Vec::new();
        if let Some(obj) = all_shortcuts.as_object() {
            for (key, value) in obj {
                let accelerator = value
                    .get("globalShortcut")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if accelerator.is_empty() {
                    continue;
                }
                if !self.register(app, accelerator, key) {
                    failed.push(accelerator.to_string());
                }
            }
        }
        Some(failed)
    }

    pub fn unregister_all(&self, app: &AppHandle) {
        let _ = app.global_shortcut().unregister_all();
        self.channels.lock().unwrap().clear();
        logger::info("shortcut", "🚫 All shortcuts unregistered.");
    }
}

pub fn handle_shortcut_event(app: &AppHandle, shortcut: &Shortcut, event: ShortcutEvent) {
    if event.state() != ShortcutState::Pressed {
        return;
    }
    let Some(app_state) = app.try_state::<std::sync::Arc<AppState>>() else { return };
    let key = shortcut.to_string();
    let channel = app_state.shortcut.channels.lock().unwrap().get(&key).cloned();
    if let Some(channel) = channel {
        logger::info("shortcut", &format!("Triggered shortcut: {key} -> {channel}"));
        crate::ipc::emit_to(app, "main", &channel, vec![]);
    } else {
        logger::warn("shortcut", &format!("No channel bound for shortcut: {key}"));
    }
}
