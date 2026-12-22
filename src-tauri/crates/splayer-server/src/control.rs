use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::state::ServerContext;

const APP_VERSION: &str = "3.1.1";
const APP_NAME: &str = "SPlayer";

pub fn routes() -> Router<Arc<ServerContext>> {
    Router::new()
        .route("/api/control/play", get(play))
        .route("/api/control/pause", get(pause))
        .route("/api/control/toggle", get(toggle))
        .route("/api/control/next", get(next))
        .route("/api/control/prev", get(prev))
        .route("/api/control/status", get(status))
        .route("/api/control/song-info", get(song_info))
}

fn main_window_alive(ctx: &ServerContext) -> bool {
    ctx.host.window_exists("main")
}

fn send_control(
    ctx: &ServerContext,
    command: &str,
    ok_message: &str,
    _fail_message: &str,
) -> Response {
    if !main_window_alive(ctx) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "code": 500, "message": "主窗口未找到", "data": null })),
        )
            .into_response();
    }
    if !ctx.host.emit_to("main", command, vec![]) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "code": 500, "message": "主窗口未找到", "data": null })),
        )
            .into_response();
    }
    Json(json!({ "code": 200, "message": ok_message, "data": null })).into_response()
}

async fn play(State(ctx): State<Arc<ServerContext>>) -> Response {
    send_control(&ctx, "play", "播放命令已发送", "播放失败")
}

async fn pause(State(ctx): State<Arc<ServerContext>>) -> Response {
    send_control(&ctx, "pause", "暂停命令已发送", "暂停失败")
}

async fn toggle(State(ctx): State<Arc<ServerContext>>) -> Response {
    send_control(&ctx, "playOrPause", "播放/暂停切换命令已发送", "播放/暂停切换失败")
}

async fn next(State(ctx): State<Arc<ServerContext>>) -> Response {
    send_control(&ctx, "playNext", "下一曲命令已发送", "下一曲失败")
}

async fn prev(State(ctx): State<Arc<ServerContext>>) -> Response {
    send_control(&ctx, "playPrev", "上一曲命令已发送", "上一曲失败")
}

async fn status(State(ctx): State<Arc<ServerContext>>) -> Response {
    if !main_window_alive(&ctx) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "code": 500, "message": "主窗口未找到", "data": null })),
        )
            .into_response();
    }
    let platform = match std::env::consts::OS {
        "windows" => "win32".to_string(),
        "macos" => "darwin".to_string(),
        other => other.to_string(),
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64".to_string(),
        "aarch64" => "arm64".to_string(),
        other => other.to_string(),
    };
    Json(json!({
        "code": 200,
        "message": "获取状态成功",
        "data": {
            "version": { "app": APP_VERSION, "name": APP_NAME },
            "environment": {
                "platform": platform,
                "arch": arch,
                "nodeVersion": "",
                "electronVersion": "",
                "chromeVersion": "",
                "v8Version": ""
            },
            "connected": true,
            "window": "available"
        }
    }))
    .into_response()
}

async fn song_info(State(ctx): State<Arc<ServerContext>>) -> Response {
    let host = ctx.host.clone();
    let result = match tokio::task::spawn_blocking(move || host.track_info()).await {
        Ok(value) => value,
        Err(error) => json!({ "ok": false, "error": error.to_string() }),
    };
    let ok = result.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    if !ok {
        let data = result
            .get("error")
            .cloned()
            .unwrap_or_else(|| json!("主窗口未找到"));
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "code": 500,
                "message": "获取当前播放信息失败",
                "data": data
            })),
        )
            .into_response();
    }
    let data = result.get("data").cloned().unwrap_or(Value::Null);
    Json(json!({
        "code": 200,
        "message": "获取当前播放信息成功",
        "data": data
    }))
    .into_response()
}
