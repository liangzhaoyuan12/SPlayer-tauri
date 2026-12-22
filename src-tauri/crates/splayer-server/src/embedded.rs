//! release 模式下由二进制直接提供前端静态资源，无需外置 `resources/web` 目录。

use axum::body::Body;
use axum::http::{header, Method, Request, StatusCode};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use percent_encoding::percent_decode_str;

pub struct EmbeddedFile {
    pub path: &'static str,
    pub data: &'static [u8],
}

include!(concat!(env!("OUT_DIR"), "/embedded_web.rs"));

fn content_type_of(path: &str) -> &'static str {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "wasm" => "application/wasm",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "application/xml",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "icns" => "image/icns",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        _ => "application/octet-stream",
    }
}

fn normalize_path(raw_path: &str) -> Option<String> {
    let decoded = percent_decode_str(raw_path).decode_utf8().ok()?;
    let trimmed = decoded.trim_start_matches('/');
    if trimmed.split('/').any(|seg| seg == "..") {
        return None;
    }
    Some(trimmed.to_string())
}

fn find_asset(path: &str) -> Option<&'static EmbeddedFile> {
    EMBEDDED_FILES.iter().find(|file| file.path == path)
}

/// 作为 axum fallback 处理非 `/api` 的静态资源请求。
pub async fn serve_embedded(req: Request<Body>) -> Response {
    let method = req.method().clone();
    if method != Method::GET && method != Method::HEAD {
        return (StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed").into_response();
    }

    let Some(path) = normalize_path(req.uri().path()) else {
        return (StatusCode::BAD_REQUEST, "Bad Request").into_response();
    };

    let candidates: Vec<String> = if path.is_empty() {
        vec!["index.html".to_string()]
    } else if path.ends_with('/') {
        vec![format!("{path}index.html")]
    } else {
        vec![path.clone(), format!("{path}/index.html")]
    };

    let Some(file) = candidates.iter().find_map(|cand| find_asset(cand)) else {
        return (StatusCode::NOT_FOUND, "Not Found").into_response();
    };

    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(Bytes::from_static(file.data))
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type_of(file.path))
        .header(header::CONTENT_LENGTH, file.data.len())
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// 当前二进制内嵌的静态资源数量（用于启动日志/测试）。
pub fn embedded_asset_count() -> usize {
    EMBEDDED_FILES.len()
}
