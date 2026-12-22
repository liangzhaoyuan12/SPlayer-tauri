pub mod control;
pub mod embedded;
pub mod host_tools;
pub mod host;
pub mod http_util;
pub mod internal;
pub mod kwdes;
pub mod local;
pub mod metadata;
pub mod netease;
pub mod proxy;
pub mod qqmusic;
pub mod qr;
pub mod qrc;
pub mod qrc_tdes;
pub mod socket;
pub mod state;
pub mod unblock;
pub mod xeapi;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderValue, Request, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};
use tower_http::services::ServeDir;

pub use host::{HostBridge, StandaloneHost};
pub use state::ServerContext;

async fn api_info() -> Json<Value> {
    Json(json!({
        "name": "SPlayer API",
        "description": "SPlayer API service (Rust)",
        "author": "@imsyy",
        "list": [
            { "name": "NeteaseCloudMusicApi", "url": "/api/netease" },
            { "name": "UnblockAPI", "url": "/api/unblock" },
            { "name": "ControlAPI", "url": "/api/control" },
            { "name": "QQMusicAPI", "url": "/api/qqmusic" }
        ]
    }))
}

async fn isolation_headers(req: Request<Body>, next: Next) -> Response {
    let url = req.uri().to_string();
    let referer = req
        .headers()
        .get("referer")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let is_desktop_lyric =
        url.contains("win=desktop-lyric") || referer.contains("win=desktop-lyric");
    let mut response = next.run(req).await;
    if !is_desktop_lyric {
        let headers = response.headers_mut();
        headers.insert(
            "Cross-Origin-Opener-Policy",
            HeaderValue::from_static("same-origin"),
        );
        headers.insert(
            "Cross-Origin-Embedder-Policy",
            HeaderValue::from_static("require-corp"),
        );
        headers.insert(
            "Cross-Origin-Resource-Policy",
            HeaderValue::from_static("cross-origin"),
        );
    }
    response
}

async fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "Not Found").into_response()
}

pub fn build_router(ctx: Arc<ServerContext>) -> Router {
    let stateful = Router::new()
        .route("/api", get(api_info))
        .merge(control::routes())
        .merge(qqmusic::routes())
        .merge(unblock::routes())
        .merge(local::routes())
        .merge(proxy::routes())
        .merge(internal::routes())
        .with_state(ctx.clone());

    let netease_nested = Router::new().nest("/api/netease", netease::nested_router(ctx.clone()));

    let mut app = stateful.merge(netease_nested);
    let has_dir = ctx.renderer_dir.as_ref().is_some_and(|dir| dir.exists());
    if let Some(dir) = ctx.renderer_dir.as_ref().filter(|_| has_dir) {
        app = app.fallback_service(ServeDir::new(dir).append_index_html_on_directories(true));
    } else if !ctx.dev {
        // release 模式：前端产物在编译期已嵌入二进制，直接从内存返回
        app = app.fallback(embedded::serve_embedded);
    } else {
        app = app.fallback(not_found);
    }
    app.layer(middleware::from_fn(isolation_headers))
}

/// Bind the listener and spawn the axum server on the current tokio runtime.
pub async fn bind_and_spawn(
    ctx: Arc<ServerContext>,
    host: &str,
    port: u16,
) -> Result<tokio::task::JoinHandle<()>, String> {
    let listener = tokio::net::TcpListener::bind((host, port))
        .await
        .map_err(|e| format!("failed to bind {host}:{port}: {e}"))?;
    let app = build_router(ctx.clone());
    // Mirrors Node's generateConfig(): warm up the xeapi key + anonymous MUSIC_A
    // token in the background so first user requests do not pay the bootstrap cost.
    let warm_ctx = ctx.clone();
    tokio::spawn(async move {
        if let Err(error) = warm_ctx.xeapi.ensure_ready(&warm_ctx.direct_client).await {
            warm_ctx.log_error("server", &format!("xeapi warmup failed: {error}"));
        }
    });
    let log_ctx = ctx.clone();
    let handle = tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, app).await {
            log_ctx.log_error("server", &format!("HTTP server error: {error}"));
        }
    });
    Ok(handle)
}

pub use netease::DEFAULT_AMLL_DB_SERVER;
