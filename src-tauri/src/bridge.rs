use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

use crate::logger;
use crate::AppState;

pub fn start_bridge_server(app: AppHandle, token: String) -> String {
    let listener = match TcpListener::bind("127.0.0.1:0") {
        Ok(l) => l,
        Err(e) => {
            logger::error("process", &format!("Bridge bind failed: {e}"));
            return String::new();
        }
    };
    let addr = listener.local_addr().unwrap();
    let token_clone = token.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let app = app.clone();
            let token = token_clone.clone();
            thread::spawn(move || {
                handle_connection(app, stream, &token);
            });
        }
    });
    format!("http://127.0.0.1:{}", addr.port())
}

fn handle_connection(app: AppHandle, mut stream: TcpStream, token: &str) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut buffer = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => return,
            Ok(n) => {
                buffer.extend_from_slice(&tmp[..n]);
                if let Some(pos) = find_header_end(&buffer) {
                    header_end = pos;
                    break;
                }
                if buffer.len() > 1024 * 1024 {
                    return;
                }
            }
            Err(_) => return,
        }
    }
    let header_text = String::from_utf8_lossy(&buffer[..header_end]).to_string();
    let mut lines = header_text.lines();
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");
    let mut content_length = 0usize;
    let mut req_token = String::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            } else if key == "x-splayer-token" {
                req_token = val.to_string();
            }
        }
    }
    if !token.is_empty() && req_token != token {
        let _ = write_response(&mut stream, 401, &json!({"ok": false, "error": "unauthorized"}));
        return;
    }
    let body_start = header_end + 4;
    while buffer.len() < body_start + content_length {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => buffer.extend_from_slice(&tmp[..n]),
            Err(_) => break,
        }
    }
    let body_bytes = if buffer.len() > body_start {
        &buffer[body_start..buffer.len().min(body_start + content_length)]
    } else {
        &[]
    };
    let body: Value = if body_bytes.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(body_bytes).unwrap_or_else(|_| json!({}))
    };
    let response = match (method, path) {
        ("POST", "/__bridge/emit") => handle_emit(&app, &body),
        ("POST", "/__bridge/track-info") => handle_track_info(&app),
        ("POST", "/__bridge/store-get") => handle_store_get(&app, &body),
        _ => json!({"ok": false, "error": "not found"}),
    };
    let _ = write_response(&mut stream, 200, &response);
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn write_response(stream: &mut TcpStream, status: u16, value: &Value) -> std::io::Result<()> {
    let body = value.to_string();
    let reason = if status == 200 { "OK" } else { "Error" };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

fn handle_emit(app: &AppHandle, body: &Value) -> Value {
    let to = body.get("to").and_then(|v| v.as_str()).unwrap_or("main");
    let channel = body.get("channel").and_then(|v| v.as_str()).unwrap_or("");
    let args = body
        .get("args")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let label = match to {
        "lyric" => "lyric",
        "taskbar" => "taskbar-lyric",
        _ => "main",
    };
    if app.get_webview_window(label).is_none() {
        return json!({"ok": false, "error": "窗口不存在"});
    }
    if channel == "__probe__" {
        return json!({"ok": true});
    }
    crate::ipc::emit_to(app, label, channel, args);
    json!({"ok": true})
}

fn handle_track_info(app: &AppHandle) -> Value {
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

fn handle_store_get(app: &AppHandle, body: &Value) -> Value {
    let key = body.get("key").and_then(|v| v.as_str()).unwrap_or("");
    let state = app.state::<Arc<AppState>>();
    let value = state.store_get(key).unwrap_or(Value::Null);
    json!({"ok": true, "value": value})
}

pub fn complete_track_info(app: &AppHandle, value: Value) {
    let state = app.state::<Arc<AppState>>();
    let waiter = state.track_waiters.lock().unwrap().remove(0);
    let _ = waiter.send(value);
}

#[allow(dead_code)]
pub fn receiver_alive(app: &AppHandle) -> bool {
    let state = app.state::<Arc<AppState>>();
    !state.is_quitting() && app.get_webview_window("main").is_some()
}

#[allow(dead_code)]
pub fn set_quitting_flag(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    state.quitting.store(true, Ordering::SeqCst);
}
