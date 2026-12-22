use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::http_util::query_param;
use crate::metadata;
use crate::socket::build_broadcast_message;
use crate::state::ServerContext;

const WS_PORT_DEFAULT: u16 = 25885;

pub fn routes() -> Router<Arc<ServerContext>> {
    Router::new()
        .route("/__internal/health", get(health))
        .route("/__internal/proxy", post(set_proxy))
        .route("/__internal/metadata", post(metadata_handler))
        .route("/__internal/lyric", post(lyric_handler))
        .route("/__internal/cover", post(cover_handler))
        .route("/__internal/local-lyric", post(local_lyric_handler))
        .route("/__internal/socket/start", post(socket_start))
        .route("/__internal/socket/stop", post(socket_stop))
        .route("/__internal/socket/status", get(socket_status))
        .route("/__internal/socket/test-port", post(socket_test_port))
        .route("/__internal/socket/emit", post(socket_emit))
}

fn unauthorized(ctx: &ServerContext, headers: &HeaderMap) -> Option<Response> {
    if ctx.token.is_empty() {
        return None;
    }
    let given = headers
        .get("x-splayer-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if given == ctx.token {
        None
    } else {
        Some(
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "unauthorized" })),
            )
                .into_response(),
        )
    }
}

fn parse_json_bytes(body: &Bytes) -> Value {
    if body.is_empty() {
        return json!({});
    }
    serde_json::from_slice(body).unwrap_or_else(|_| json!({}))
}

async fn health(State(ctx): State<Arc<ServerContext>>) -> Json<Value> {
    Json(json!({
        "ok": true,
        "pid": std::process::id(),
        "port": ctx.port
    }))
}

async fn set_proxy(
    State(ctx): State<Arc<ServerContext>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(resp) = unauthorized(&ctx, &headers) {
        return resp;
    }
    let payload = parse_json_bytes(&body);
    let url = payload
        .get("url")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    ctx.set_proxy(url);
    Json(json!({ "ok": true })).into_response()
}

async fn metadata_handler(
    State(ctx): State<Arc<ServerContext>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(resp) = unauthorized(&ctx, &headers) {
        return resp;
    }
    let payload = parse_json_bytes(&body);
    let Some(path) = payload
        .get("path")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "path is required" })),
        )
            .into_response();
    };
    match tokio::task::spawn_blocking(move || metadata::get_metadata_blocking(&path)).await {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(error)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error })),
        )
            .into_response(),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
            .into_response(),
    }
}

async fn lyric_handler(
    State(ctx): State<Arc<ServerContext>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(resp) = unauthorized(&ctx, &headers) {
        return resp;
    }
    let payload = parse_json_bytes(&body);
    let Some(path) = payload
        .get("path")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "path is required" })),
        )
            .into_response();
    };
    match tokio::task::spawn_blocking(move || metadata::get_lyric_blocking(&path)).await {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(error)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error })),
        )
            .into_response(),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
            .into_response(),
    }
}

async fn cover_handler(
    State(ctx): State<Arc<ServerContext>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(resp) = unauthorized(&ctx, &headers) {
        return resp;
    }
    let payload = parse_json_bytes(&body);
    let Some(path) = payload
        .get("path")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "path is required" })),
        )
            .into_response();
    };
    match tokio::task::spawn_blocking(move || metadata::get_cover_blocking(&path)).await {
        Ok(Ok(Some(value))) => Json(value).into_response(),
        Ok(Ok(None)) => Json(Value::Null).into_response(),
        Ok(Err(error)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error })),
        )
            .into_response(),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
            .into_response(),
    }
}

async fn local_lyric_handler(
    State(ctx): State<Arc<ServerContext>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(resp) = unauthorized(&ctx, &headers) {
        return resp;
    }
    let payload = parse_json_bytes(&body);
    let lyric_dirs: Vec<String> = payload
        .get("lyricDirs")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let id = payload
        .get("id")
        .and_then(|v| v.as_u64())
        .or_else(|| {
            payload
                .get("id")
                .and_then(|v| v.as_f64())
                .map(|f| f as u64)
        })
        .unwrap_or(0);
    match tokio::task::spawn_blocking(move || metadata::read_local_lyric_blocking(&lyric_dirs, id))
        .await
    {
        Ok(value) => Json(value).into_response(),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": error.to_string() })),
        )
            .into_response(),
    }
}

async fn socket_start(
    State(ctx): State<Arc<ServerContext>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(resp) = unauthorized(&ctx, &headers) {
        return resp;
    }
    let payload = parse_json_bytes(&body);
    let target_port = payload
        .get("port")
        .and_then(|v| v.as_u64())
        .map(|p| p as u16)
        .unwrap_or(WS_PORT_DEFAULT);
    let available = crate::socket::SocketManager::test_port(target_port).await;
    if !available {
        return Json(json!({
            "success": false,
            "message": format!("端口 {target_port} 不可用")
        }))
        .into_response();
    }
    let socket = ctx.socket.clone();
    let start_ctx = ctx.clone();
    match socket.start(start_ctx, target_port, true).await {
        Ok(port) => Json(json!({ "success": true, "data": { "port": port } })).into_response(),
        Err(error) => {
            Json(json!({ "success": false, "message": error })).into_response()
        }
    }
}

async fn socket_stop(
    State(ctx): State<Arc<ServerContext>>,
    headers: HeaderMap,
) -> Response {
    if let Some(resp) = unauthorized(&ctx, &headers) {
        return resp;
    }
    ctx.socket.stop(&ctx).await;
    Json(json!({ "success": true, "data": null })).into_response()
}

async fn socket_status(
    State(ctx): State<Arc<ServerContext>>,
    headers: HeaderMap,
) -> Response {
    if let Some(resp) = unauthorized(&ctx, &headers) {
        return resp;
    }
    Json(json!({
        "running": ctx.socket.is_running(),
        "port": ctx.socket.get_port()
    }))
    .into_response()
}

async fn socket_test_port(
    State(ctx): State<Arc<ServerContext>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(resp) = unauthorized(&ctx, &headers) {
        return resp;
    }
    let payload = parse_json_bytes(&body);
    let port = payload
        .get("port")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as u16;
    let ok = crate::socket::SocketManager::test_port(port).await;
    Json(json!({ "ok": ok })).into_response()
}

async fn socket_emit(
    State(ctx): State<Arc<ServerContext>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(resp) = unauthorized(&ctx, &headers) {
        return resp;
    }
    let payload = parse_json_bytes(&body);
    let channel = payload
        .get("channel")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let args: Vec<Value> = payload
        .get("args")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if let Some(message) = build_broadcast_message(channel, &args) {
        ctx.socket.broadcast_text(&message.to_string());
    }
    Json(json!({ "ok": true })).into_response()
}

/// Used for tests / fallback query handling on a raw request.
#[allow(dead_code)]
pub fn parse_query_value(req: &Request<axum::body::Body>, key: &str) -> Option<String> {
    query_param(req.uri(), key)
}

#[allow(dead_code)]
pub fn empty_params() -> HashMap<String, String> {
    HashMap::new()
}
