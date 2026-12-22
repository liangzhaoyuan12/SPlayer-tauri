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
            let ok = splayer_server::socket::SocketManager::test_port(port).await;
            if !ok {
                return Ok(json!({
                    "success": false,
                    "message": format!("端口 {port} 不可用，请先测试并保存可用端口")
                }));
            }
            let result = match state.server.socket.start(state.server.clone(), port, true).await {
                Ok(bound) => json!({"success": true, "data": {"port": bound}}),
                Err(error) => json!({"success": false, "message": error}),
            };
            if result.get("success").and_then(|v| v.as_bool()).unwrap_or(false) {
                state.store_set("websocket", json!({"enabled": true, "port": port}));
            }
            Ok(result)
        }
        "socket-stop" => {
            state.server.socket.stop(&state.server).await;
            state.store_set("websocket.enabled", json!(false));
            Ok(json!({"success": true, "data": null}))
        }
        "socket-status" => {
            Ok(json!({
                "success": true,
                "data": {
                    "running": state.server.socket.is_running(),
                    "port": state.server.socket.get_port()
                }
            }))
        }
        "socket-test-port" => {
            let port = super::f64_arg(args, 0) as u16;
            let ok = splayer_server::socket::SocketManager::test_port(port).await;
            if ok {
                Ok(json!({"success": true, "data": null}))
            } else {
                Ok(json!({"success": false, "message": format!("端口 {port} 不可用")}))
            }
        }
        _ => Err(format!("Unknown socket invoke {channel}")),
    }
}
