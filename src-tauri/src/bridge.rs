use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use splayer_server::HostBridge;
use tauri::http::{HeaderName, HeaderValue, Response as HttpResponse, StatusCode};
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


fn text_response(status: u16, message: &str) -> HttpResponse<Vec<u8>> {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    HttpResponse::builder()
        .status(status)
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("Cross-Origin-Resource-Policy", "cross-origin")
        .header("Access-Control-Allow-Origin", "*")
        .body(message.as_bytes().to_vec())
        .unwrap_or_else(|_| HttpResponse::new(Vec::new()))
}

/// 处理 `splayer-media://`（Windows 下为 `http://splayer-media.localhost/`）自定义协议请求，
/// 在进程内复用 API 路由完成本地文件 / 远程流 / 代理请求，不经过任何本地端口。
pub async fn handle_media_protocol(
    server: Arc<splayer_server::ServerContext>,
    request: tauri::http::Request<Vec<u8>>,
) -> HttpResponse<Vec<u8>> {
    let route = request.uri().path().trim_start_matches('/').to_string();
    let api_path = match route.as_str() {
        "local-file" | "proxy" | "remote-stream" => format!("/api/{route}"),
        _ => return text_response(404, "Not Found"),
    };
    let uri = match request.uri().query() {
        Some(query) => format!("{api_path}?{query}"),
        None => api_path,
    };
    let method = request.method().as_str().to_string();
    let headers: Vec<(String, String)> = request
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.as_str().to_string(), value.to_string()))
        })
        .collect();
    let body = request.into_body();
    match splayer_server::dispatch(server, &method, &uri, headers, body).await {
        Ok(result) => {
            let status = StatusCode::from_u16(result.status).unwrap_or(StatusCode::BAD_GATEWAY);
            let mut builder = HttpResponse::builder()
                .status(status)
                .header("Cross-Origin-Resource-Policy", "cross-origin")
                .header("Access-Control-Allow-Origin", "*");
            for (name, value) in result.headers {
                if name.eq_ignore_ascii_case("cross-origin-resource-policy") {
                    continue;
                }
                if let (Ok(name), Ok(value)) = (
                    HeaderName::from_bytes(name.as_bytes()),
                    HeaderValue::from_str(&value),
                ) {
                    builder = builder.header(name, value);
                }
            }
            builder
                .body(result.body)
                .unwrap_or_else(|_| text_response(502, "Bad Gateway"))
        }
        Err(error) => {
            logger::error("media", &format!("media protocol request failed: {error}"));
            text_response(502, "Bad Gateway")
        }
    }
}
