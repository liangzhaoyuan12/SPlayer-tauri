use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::header::{self, HeaderValue};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::{Json, Router};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncSeekExt, SeekFrom};
use tokio_util::io::ReaderStream;

use crate::http_util::query_param;
use crate::state::ServerContext;

pub fn routes() -> Router<Arc<ServerContext>> {
    Router::new().route("/api/local-file", any(local_file_handler))
}

fn content_type_of(path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" => "audio/ogg",
        "opus" => "audio/ogg",
        "wma" => "audio/x-ms-wma",
        "ape" => "audio/ape",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "json" => "application/json",
        "txt" | "lrc" => "text/plain; charset=utf-8",
        "wasm" => "application/wasm",
        "js" => "application/javascript",
        "css" => "text/css",
        "html" => "text/html",
        _ => "application/octet-stream",
    }
}

fn decode_path(raw: &str) -> PathBuf {
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&path))
            .unwrap_or(path)
    }
}

fn range_error(total: u64) -> Response {
    let mut response = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    if let Ok(v) = HeaderValue::from_str(&format!("bytes */{total}")) {
        response.headers_mut().insert(header::CONTENT_RANGE, v);
    }
    response
}

async fn local_file_handler(
    State(_ctx): State<Arc<ServerContext>>,
    req: Request<Body>,
) -> Response {
    let (parts, _body) = req.into_parts();
    let method = parts.method;
    if method != Method::GET && method != Method::HEAD {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(json!({ "error": "method not allowed" })),
        )
            .into_response();
    }
    let Some(raw_path) = query_param(&parts.uri, "path") else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "path is required" })),
        )
            .into_response();
    };
    let file_path = decode_path(&raw_path);
    let meta = match tokio::fs::metadata(&file_path).await {
        Ok(m) => m,
        Err(_) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "File not found" })),
            )
                .into_response();
        }
    };
    if meta.is_dir() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "path is a directory" })),
        )
            .into_response();
    }
    let total = meta.len();
    let content_type = content_type_of(file_path.to_string_lossy().as_ref());
    let range_header = parts
        .headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.trim().to_string());

    let mut status = StatusCode::OK;
    let mut content_length = total;
    let mut start = 0u64;
    let mut end = total.saturating_sub(1);

    if let Some(range_header) = range_header {
        let Some(spec) = range_header.strip_prefix("bytes=") else {
            return range_error(total);
        };
        let Some((left, right)) = spec.split_once('-') else {
            return range_error(total);
        };
        let parsed_start = if left.is_empty() {
            None
        } else {
            match left.parse::<u64>() {
                Ok(v) => Some(v),
                Err(_) => return range_error(total),
            }
        };
        let parsed_end = if right.is_empty() {
            None
        } else {
            match right.parse::<u64>() {
                Ok(v) => Some(v),
                Err(_) => return range_error(total),
            }
        };
        match (parsed_start, parsed_end) {
            (None, None) => return range_error(total),
            (None, Some(suffix)) => {
                start = total.saturating_sub(suffix);
                end = total.saturating_sub(1);
            }
            (Some(s), o) => {
                start = s;
                end = o.unwrap_or_else(|| total.saturating_sub(1));
            }
        }
        if total == 0 || start > end || start >= total {
            return range_error(total);
        }
        if end >= total {
            end = total - 1;
        }
        content_length = end - start + 1;
        status = StatusCode::PARTIAL_CONTENT;
    }

    let mut builder = Response::builder()
        .status(status)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, content_length.to_string());
    if status == StatusCode::PARTIAL_CONTENT {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{total}"),
        );
    }
    if method == Method::HEAD {
        return builder
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }
    let mut file = match tokio::fs::File::open(&file_path).await {
        Ok(f) => f,
        Err(_) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "File not found" })),
            )
                .into_response();
        }
    };
    if start > 0 {
        if let Err(error) = file.seek(SeekFrom::Start(start)).await {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": error.to_string() })),
            )
                .into_response();
        }
    }
    let limited = file.take(content_length);
    let stream = ReaderStream::with_capacity(limited, 64 * 1024);
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
