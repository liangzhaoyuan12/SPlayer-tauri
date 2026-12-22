use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, oneshot};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;

use crate::state::{now_ms, value_is_truthy, ServerContext};

pub struct RunningSocket {
    port: u16,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
    tx: broadcast::Sender<String>,
}

pub struct SocketManager {
    inner: Mutex<Option<RunningSocket>>,
}

impl Default for SocketManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SocketManager {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(None),
        }
    }

    pub fn is_running(&self) -> bool {
        self.inner.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    pub fn get_port(&self) -> Option<u16> {
        self.inner.lock().ok().and_then(|g| g.as_ref().map(|r| r.port))
    }

    pub async fn test_port(port: u16) -> bool {
        if port == 0 {
            return false;
        }
        TcpListener::bind(("127.0.0.1", port)).await.is_ok()
    }

    fn stop_running(running: RunningSocket) {
        if let Some(tx) = running.shutdown {
            let _ = tx.send(());
        }
        running.task.abort();
        drop(running.tx);
    }

    pub async fn start(
        self: &Arc<Self>,
        ctx: Arc<ServerContext>,
        port: u16,
        force_restart: bool,
    ) -> Result<u16, String> {
        {
            let mut guard = self.inner.lock().map_err(|_| "socket state poisoned".to_string())?;
            if let Some(running) = guard.as_ref() {
                if running.port == port {
                    return Ok(running.port);
                }
                if !force_restart {
                    return Ok(running.port);
                }
                if let Some(old) = guard.take() {
                    Self::stop_running(old);
                }
            }
        }
        let listener = TcpListener::bind(("127.0.0.1", port))
            .await
            .map_err(|_| format!("端口 {port} 不可用"))?;
        let (tx, _rx) = broadcast::channel::<String>(256);
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let accept_tx = tx.clone();
        let accept_ctx = ctx.clone();
        ctx.log_info("socket", &format!("Trying to start WebSocket server on port {port}"));
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        match accepted {
                            Ok((stream, _addr)) => {
                                let conn_ctx = accept_ctx.clone();
                                let conn_tx = accept_tx.clone();
                                tokio::spawn(async move {
                                    if let Err(error) = handle_connection(stream, conn_ctx.clone(), conn_tx).await {
                                        conn_ctx.log_error("socket", &format!("WebSocket client error: {error}"));
                                    }
                                });
                            }
                            Err(error) => {
                                accept_ctx.log_error("socket", &format!("WebSocket server failed: {error}"));
                                break;
                            }
                        }
                    }
                }
            }
        });
        let mut guard = self.inner.lock().map_err(|_| "socket state poisoned".to_string())?;
        *guard = Some(RunningSocket {
            port,
            shutdown: Some(shutdown_tx),
            task,
            tx,
        });
        ctx.log_info("socket", &format!("WebSocket server started on port {port}"));
        Ok(port)
    }

    pub async fn stop(&self, ctx: &ServerContext) {
        let running = self.inner.lock().ok().and_then(|mut g| g.take());
        if let Some(running) = running {
            Self::stop_running(running);
            ctx.log_info("socket", "WebSocket server stopped");
        }
    }

    pub fn broadcast_text(&self, message: &str) {
        let tx = self
            .inner
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|r| r.tx.clone()));
        if let Some(tx) = tx {
            let _ = tx.send(message.to_string());
        }
    }
}

async fn handle_connection(
    stream: TcpStream,
    ctx: Arc<ServerContext>,
    tx: broadcast::Sender<String>,
) -> Result<(), String> {
    let ws = tokio_tungstenite::accept_async(stream)
        .await
        .map_err(|e| e.to_string())?;
    let (mut ws_tx, mut ws_rx) = ws.split();
    let mut rx = tx.subscribe();
    ctx.log_info("socket", "WebSocket client connected");

    let welcome = json!({
        "type": "welcome",
        "data": {
            "message": "欢迎连接到 SPlayer WebSocket 服务",
            "timestamp": now_ms()
        }
    });
    ws_tx
        .send(Message::Text(welcome.to_string().into()))
        .await
        .map_err(|e| e.to_string())?;

    loop {
        tokio::select! {
            incoming = ws_rx.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        let message = text.to_string();
                        if let Some(reply) = handle_text_message(&message, &ctx).await {
                            if ws_tx.send(Message::Text(reply.into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = ws_tx.send(Message::Pong(payload)).await;
                    }
                    Some(Ok(Message::Close(_))) | None => break,
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
            broadcast_msg = rx.recv() => {
                match broadcast_msg {
                    Ok(text) => {
                        if ws_tx.send(Message::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
    ctx.log_info("socket", "WebSocket client disconnected");
    Ok(())
}

fn error_message(message: impl Into<String>) -> String {
    json!({
        "type": "error",
        "data": { "message": message.into() }
    })
    .to_string()
}

fn command_info(command: &str) -> Option<(&'static str, &'static str)> {
    match command {
        "toggle" => Some(("playOrPause", "播放/暂停切换")),
        "play" => Some(("play", "播放")),
        "pause" => Some(("pause", "暂停")),
        "next" => Some(("playNext", "下一曲")),
        "prev" => Some(("playPrev", "上一曲")),
        _ => None,
    }
}

async fn get_track_info_async(ctx: &ServerContext) -> Value {
    let host = ctx.host.clone();
    match tokio::task::spawn_blocking(move || host.track_info()).await {
        Ok(value) => value,
        Err(error) => json!({ "ok": false, "error": error.to_string() }),
    }
}

async fn handle_text_message(text: &str, ctx: &ServerContext) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.eq_ignore_ascii_case("PING") {
        return Some("PONG".to_string());
    }

    let parsed: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(_) => {
            let received: String = text.chars().take(100).collect();
            return Some(
                json!({
                    "type": "error",
                    "data": {
                        "message": "消息格式错误，请发送有效的 JSON 格式消息",
                        "received": received
                    }
                })
                .to_string(),
            );
        }
    };

    let Some(obj) = parsed.as_object() else {
        return Some(error_message("消息格式错误，根对象必须是对象类型"));
    };

    let msg_type = match obj.get("type") {
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        Some(Value::String(_)) | None | Some(Value::Null) => {
            return Some(error_message("消息格式错误，缺少 type 字段"));
        }
        Some(other) => other.to_string(),
    };

    match msg_type.as_str() {
        "control" => {
            let command = obj
                .get("data")
                .and_then(|d| d.get("command"))
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .to_string();
            if command.is_empty() {
                if !ctx.host.window_exists("main") {
                    return Some(error_message("应用程序未找到或已销毁"));
                }
                return Some(error_message("缺少 command 参数"));
            }
            let Some((ipc_event, command_name)) = command_info(&command) else {
                if !ctx.host.window_exists("main") {
                    return Some(error_message("应用程序未找到或已销毁"));
                }
                return Some(error_message(format!("未知的控制命令: {command}")));
            };
            if !ctx.host.emit_to("main", ipc_event, vec![]) {
                return Some(error_message("应用程序未找到或已销毁"));
            }
            ctx.log_info(
                "socket",
                &format!("Control command executed: {command_name} ({command})"),
            );
            Some(
                json!({
                    "type": "control-response",
                    "data": {
                        "success": true,
                        "command": command,
                        "message": format!("{command_name}命令已执行")
                    }
                })
                .to_string(),
            )
        }
        "get-song-info" => {
            let result = get_track_info_async(ctx).await;
            let ok = result.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
            if !ok {
                ctx.log_error(
                    "socket",
                    &format!(
                        "Error getting current track info: {}",
                        result.get("error").and_then(|v| v.as_str()).unwrap_or("获取当前播放信息失败")
                    ),
                );
                return Some(error_message("获取当前播放信息失败"));
            }
            let data = result.get("data").cloned().unwrap_or(Value::Null);
            Some(json!({ "type": "song-info", "data": data }).to_string())
        }
        other => Some(error_message(format!("未知的消息类型: {other}"))),
    }
}

/// Convert an internal `/__internal/socket/emit` channel payload into the WebSocket broadcast payload.
pub fn build_broadcast_message(channel: &str, args: &[Value]) -> Option<Value> {
    let timestamp = now_ms();
    match channel {
        "play-status-change" => {
            let status = args.first().cloned().unwrap_or(Value::Null);
            Some(json!({
                "type": "status-change",
                "data": { "status": status, "timestamp": timestamp }
            }))
        }
        "play-lyric-change" => {
            let lyric_data = args.first().cloned().unwrap_or(Value::Null);
            let lrc = lyric_data.get("lrcData").cloned().unwrap_or(Value::Null);
            let yrc = lyric_data.get("yrcData").cloned().unwrap_or(Value::Null);
            if !value_is_truthy(&lrc) && !value_is_truthy(&yrc) {
                return None;
            }
            let mut data = serde_json::Map::new();
            if lyric_data.get("lrcData").is_some() {
                data.insert("lrcData".into(), lrc);
            }
            if lyric_data.get("yrcData").is_some() {
                data.insert("yrcData".into(), yrc);
            }
            data.insert("timestamp".into(), json!(timestamp));
            Some(json!({ "type": "lyric-change", "data": Value::Object(data) }))
        }
        "play-song-change" => {
            let mut data = match args.first().cloned() {
                Some(Value::Object(map)) => map,
                _ => serde_json::Map::new(),
            };
            data.insert("timestamp".into(), json!(timestamp));
            Some(json!({ "type": "song-change", "data": Value::Object(data) }))
        }
        "set-progress" => {
            let options = args.first().cloned().unwrap_or(Value::Null);
            let current_time = options.get("currentTime").and_then(|v| v.as_f64());
            let duration = options.get("duration").and_then(|v| v.as_f64());
            let (Some(current_time), Some(duration)) = (current_time, duration) else {
                return None;
            };
            Some(json!({
                "type": "progress-change",
                "data": {
                    "currentTime": current_time,
                    "duration": duration,
                    "timestamp": timestamp
                }
            }))
        }
        _ => None,
    }
}
