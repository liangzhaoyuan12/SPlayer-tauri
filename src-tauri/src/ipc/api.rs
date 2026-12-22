use std::sync::Arc;

use base64::Engine;
use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::AppState;

/// 前端通过 Tauri IPC 调用进程内 API 的统一响应结构（body 使用 base64 编码以兼容二进制）。
#[derive(Debug, Serialize)]
pub struct ApiResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

#[tauri::command]
pub async fn api_request(
    app: AppHandle,
    method: String,
    uri: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
) -> Result<ApiResponse, String> {
    let state = app.state::<Arc<AppState>>();
    let body_bytes = match body.filter(|value| !value.is_empty()) {
        Some(encoded) => base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(|error| format!("invalid api request body: {error}"))?,
        None => Vec::new(),
    };
    let response = splayer_server::dispatch(
        state.server.clone(),
        &method,
        &uri,
        headers,
        body_bytes,
    )
    .await?;
    Ok(ApiResponse {
        status: response.status,
        headers: response.headers,
        body: base64::engine::general_purpose::STANDARD.encode(response.body),
    })
}
