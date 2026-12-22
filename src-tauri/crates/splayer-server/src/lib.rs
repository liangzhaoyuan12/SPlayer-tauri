pub mod control;
pub mod host;
pub mod host_tools;
pub mod http_util;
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
use axum::http::{Request, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};
use tower::ServiceExt;

pub use host::{HostBridge, StandaloneHost};
pub use state::ServerContext;

/// 进程内 API 分发的最大响应体大小（512 MiB）。
pub const MAX_DISPATCH_BODY: usize = 512 * 1024 * 1024;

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

async fn not_found() -> Response {
    (StatusCode::NOT_FOUND, "Not Found").into_response()
}

/// 构建纯 API 路由（不包含任何静态资源 / 页面托管）。
pub fn build_router(ctx: Arc<ServerContext>) -> Router {
    let stateful = Router::new()
        .route("/api", get(api_info))
        .merge(control::routes())
        .merge(qqmusic::routes())
        .merge(unblock::routes())
        .merge(local::routes())
        .merge(proxy::routes())
        .with_state(ctx.clone());

    let netease_nested = Router::new().nest("/api/netease", netease::nested_router(ctx));

    stateful.merge(netease_nested).fallback(not_found)
}

/// 进程内请求分发结果，供 Tauri IPC 命令与自定义协议处理器复用。
#[derive(Debug, Clone)]
pub struct DispatchResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// 在进程内直接调用 API 路由，不经过任何本地端口或网络监听。
pub async fn dispatch(
    ctx: Arc<ServerContext>,
    method: &str,
    uri: &str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
) -> Result<DispatchResponse, String> {
    let mut builder = Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        if let (Ok(name), Ok(value)) = (
            axum::http::HeaderName::try_from(name.as_str()),
            axum::http::HeaderValue::try_from(value.as_str()),
        ) {
            builder = builder.header(name, value);
        }
    }
    let request = builder
        .body(Body::from(body))
        .map_err(|error| error.to_string())?;
    let app = ctx.router();
    let response = app.oneshot(request).await.map_err(|error| error.to_string())?;
    let status = response.status().as_u16();
    let header_pairs: Vec<(String, String)> = response
        .headers()
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.as_str().to_string(), value.to_string()))
        })
        .collect();
    let bytes = axum::body::to_bytes(response.into_body(), MAX_DISPATCH_BODY)
        .await
        .map_err(|error| format!("failed to read response body: {error}"))?;
    Ok(DispatchResponse {
        status,
        headers: header_pairs,
        body: bytes.to_vec(),
    })
}

/// 生成供 WebView 直接加载的媒体 URL（自定义协议，不占用本地端口）。
pub fn media_url(route: &str, query: &str) -> String {
    let route = route.trim_start_matches('/');
    if cfg!(target_os = "windows") {
        format!("http://splayer-media.localhost/{route}?{query}")
    } else {
        format!("splayer-media://localhost/{route}?{query}")
    }
}

pub use netease::DEFAULT_AMLL_DB_SERVER;
