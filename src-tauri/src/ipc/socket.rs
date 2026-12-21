use serde_json::{json, Value};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

use crate::AppState;

pub async fn handle_invoke(app: &AppHandle, channel: &str, args: &[Value]) -> Result<Value, String> {
    let state = app.state::<Arc<AppState>>();
    match channel {
        "socket-start" => {
            let port = state
                .store_get("websocket.port")
                .and_then(|v| v.as_u64())
                .unwrap_or(25885) as u16;
            let ok = state.socket.test_port(port).await;
            if !ok {
                return Ok(json!({
                    "success": false,
                    "message": format!("端口 {port} 不可用，请先测试并保存可用端口")
                }));
            }
            let result = state.socket.start_socket(port).await;
            if result.get("success").and_then(|v| v.as_bool()).unwrap_or(false) {
                state.store_set("websocket", json!({"enabled": true, "port": port}));
                Ok(result)
            } else {
                Ok(result)
            }
        }
        "socket-stop" => {
            let result = state.socket.stop_socket().await;
            if result.get("success").and_then(|v| v.as_bool()).unwrap_or(false) {
                state.store_set("websocket.enabled", json!(false));
            }
            Ok(result)
        }
        "socket-status" => {
            let url = format!("http://127.0.0.1:{}/__internal/socket/status", state.sidecar_port);
            let client = reqwest::Client::new();
            let mut req = client.get(&url);
            if !state.bridge_token.is_empty() {
                req = req.header("X-SPlayer-Token", &state.bridge_token);
            }
            match req.send().await {
                Ok(resp) => {
                    let data: Value = resp.json().await.unwrap_or_else(|_| json!({"running": false, "port": null}));
                    Ok(json!({"success": true, "data": data}))
                }
                Err(e) => Ok(json!({"success": false, "message": e.to_string()})),
            }
        }
        "socket-test-port" => {
            let port = super::f64_arg(args, 0) as u16;
            let ok = state.socket.test_port(port).await;
            if ok {
                Ok(json!({"success": true, "data": null}))
            } else {
                Ok(json!({"success": false, "message": format!("端口 {port} 不可用")}))
            }
        }
        _ => Err(format!("Unknown socket invoke {channel}")),
    }
}
