use serde_json::Value;

/// Host abstraction so the server crate can run both inside the Tauri process
/// (with direct event/store access) and standalone (for tests / CLI).
pub trait HostBridge: Send + Sync + 'static {
    /// Whether a webview window with the given label exists ("main", "lyric", "taskbar-lyric").
    fn window_exists(&self, label: &str) -> bool;

    /// Emit an IPC event to a window label. Returns true on success.
    fn emit_to(&self, label: &str, channel: &str, args: Vec<Value>) -> bool;

    /// Request the current track info from the main window.
    /// Returns an object shaped `{ "ok": bool, "data": ..., "error": ... }`.
    fn track_info(&self) -> Value;

    /// Read a value from the application store.
    fn store_get(&self, _key: &str) -> Option<Value> {
        None
    }

    /// Write a log line.
    fn log(&self, level: &str, scope: &str, message: &str) {
        let _ = level;
        eprintln!("[{scope}] {message}");
    }
}

/// Default host used by the standalone binary and tests.
#[derive(Default)]
pub struct StandaloneHost {
    pub track_info: Option<Value>,
}

impl HostBridge for StandaloneHost {
    fn window_exists(&self, _label: &str) -> bool {
        true
    }

    fn emit_to(&self, _label: &str, _channel: &str, _args: Vec<Value>) -> bool {
        true
    }

    fn track_info(&self) -> Value {
        match &self.track_info {
            Some(value) => serde_json::json!({ "ok": true, "data": value }),
            None => serde_json::json!({ "ok": true, "data": serde_json::json!({}) }),
        }
    }
}
