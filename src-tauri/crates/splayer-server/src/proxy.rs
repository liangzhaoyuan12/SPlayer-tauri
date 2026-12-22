use std::sync::Arc;
use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::extract::{Request, State};
use axum::http::header::{HeaderName, HeaderValue};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use axum::{Json, Router};
use serde_json::json;

use crate::http_util::query_param;
use crate::state::ServerContext;

const PROXY_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_BODY: usize = 512 * 1024 * 1024;

const ALLOWED_REQUEST_HEADERS: &[&str] = &[
    "content-type",
    "accept",
    "authorization",
    "range",
    "if-range",
    "if-none-match",
    "if-modified-since",
    "user-agent",
];

const ALLOWED_RESPONSE_HEADERS: &[&str] = &[
    "content-type",
    "content-length",
    "content-range",
    "accept-ranges",
    "cache-control",
    "etag",
    "last-modified",
    "content-disposition",
];

pub fn routes() -> Router<Arc<ServerContext>> {
    Router::new()
        .route("/api/proxy", any(proxy_handler))
        .route("/api/remote-stream", any(remote_stream_handler))
}

fn is_http_url(value: &str) -> bool {
    match url::Url::parse(value) {
        Ok(parsed) => {
            matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some()
        }
        Err(_) => false,
    }
}

fn method_from_str(method: &Method) -> Result<reqwest::Method, String> {
    reqwest::Method::from_bytes(method.as_str().as_bytes()).map_err(|e| e.to_string())
}

fn upstream_error(status: StatusCode, error_type: &str, message: String) -> Response {
    (
        status,
        Json(json!({ "error": error_type, "message": message })),
    )
        .into_response()
}

async fn stream_upstream(
    ctx: &ServerContext,
    url: &str,
    method: Method,
    headers: axum::http::HeaderMap,
    request_filter: impl Fn(&str) -> bool,
    response_filter: impl Fn(&str) -> bool,
    allow_proxy: bool,
) -> Response {
    let client = if allow_proxy {
        match ctx.outbound_client() {
            Ok(c) => c,
            Err(error) => {
                return upstream_error(StatusCode::BAD_GATEWAY, "upstream fetch failed", error);
            }
        }
    } else {
        ctx.direct_client.clone()
    };

    let req_method = match method_from_str(&method) {
        Ok(m) => m,
        Err(error) => return upstream_error(StatusCode::BAD_REQUEST, "invalid method", error),
    };
    let mut builder = client.request(req_method.clone(), url);
    let mut has_content_type = false;
    for (name, value) in headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if !request_filter(&lower) {
            continue;
        }
        if lower == "content-type" {
            has_content_type = true;
        }
        if let Ok(header_name) = HeaderName::from_bytes(lower.as_bytes()) {
            builder = builder.header(header_name, value.clone());
        }
    }
    if !has_content_type && req_method != reqwest::Method::GET && req_method != reqwest::Method::HEAD {
        if let Ok(name) = HeaderName::from_bytes(b"content-type") {
            builder = builder.header(name, HeaderValue::from_static("application/octet-stream"));
        }
    }
    builder = builder.header("Accept-Encoding", "identity");

    let result = tokio::time::timeout(PROXY_TIMEOUT, builder.send()).await;
    let upstream = match result {
        Err(_) => {
            return upstream_error(
                StatusCode::GATEWAY_TIMEOUT,
                "upstream timeout",
                format!("request timed out after {}s", PROXY_TIMEOUT.as_secs()),
            );
        }
        Ok(Err(error)) => {
            return upstream_error(
                StatusCode::BAD_GATEWAY,
                "upstream fetch failed",
                error.to_string(),
            );
        }
        Ok(Ok(resp)) => resp,
    };

    let status = StatusCode::from_u16(upstream.status().as_u16())
        .unwrap_or(StatusCode::BAD_GATEWAY);
    let mut response = Response::builder().status(status);
    for (name, value) in upstream.headers().iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if response_filter(&lower) {
            if let Ok(header_name) = HeaderName::from_bytes(lower.as_bytes()) {
                response = response.header(header_name, value.clone());
            }
        }
    }
    if method == Method::HEAD {
        return response
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response());
    }
    let body = Body::from_stream(upstream.bytes_stream());
    response
        .body(body)
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

async fn proxy_handler(State(ctx): State<Arc<ServerContext>>, req: Request<Body>) -> Response {
    let (parts, body) = req.into_parts();
    let Some(url) = query_param(&parts.uri, "url") else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid url" })),
        )
            .into_response();
    };
    if !is_http_url(&url) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid url" })),
        )
            .into_response();
    }

    let method = parts.method;
    let mut forward_headers = axum::http::HeaderMap::new();
    for (name, value) in parts.headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if lower == "cookie" || lower == "host" || lower == "content-length" {
            continue;
        }
        let allowed = ALLOWED_REQUEST_HEADERS.contains(&lower.as_str())
            || lower.starts_with("x-emby-")
            || lower.starts_with("x-mediabrowser-");
        if allowed {
            forward_headers.append(name.clone(), value.clone());
        }
    }

    let body_bytes = if method != Method::GET && method != Method::HEAD {
        match to_bytes(body, MAX_BODY).await {
            Ok(bytes) => Some(bytes),
            Err(error) => {
                return (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    Json(json!({ "error": "payload too large", "message": error.to_string() })),
                )
                    .into_response();
            }
        }
    } else {
        None
    };

    if let Some(bytes) = body_bytes.filter(|b| !b.is_empty()) {
        if !forward_headers.contains_key("content-type") {
            forward_headers.insert(
                axum::http::header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            );
        }
        // Reuse stream_upstream's client logic but with a buffered body; build a request via helper.
        return proxy_with_body(&ctx, &url, method, forward_headers, bytes).await;
    }
    stream_upstream(
        &ctx,
        &url,
        method,
        forward_headers,
        |lower| {
            ALLOWED_REQUEST_HEADERS.contains(&lower)
                || lower.starts_with("x-emby-")
                || lower.starts_with("x-mediabrowser-")
        },
        |lower| {
            ALLOWED_RESPONSE_HEADERS.contains(&lower)
                || lower.starts_with("x-")
                || lower == "location"
        },
        true,
    )
    .await
}

async fn proxy_with_body(
    ctx: &ServerContext,
    url: &str,
    method: Method,
    headers: axum::http::HeaderMap,
    body: bytes::Bytes,
) -> Response {
    let client = match ctx.outbound_client() {
        Ok(c) => c,
        Err(error) => {
            return upstream_error(StatusCode::BAD_GATEWAY, "upstream fetch failed", error);
        }
    };
    let req_method = match method_from_str(&method) {
        Ok(m) => m,
        Err(error) => return upstream_error(StatusCode::BAD_REQUEST, "invalid method", error),
    };
    let mut builder = client.request(req_method, url).body(body);
    for (name, value) in headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        let allowed = ALLOWED_REQUEST_HEADERS.contains(&lower.as_str())
            || lower.starts_with("x-emby-")
            || lower.starts_with("x-mediabrowser-");
        if allowed {
            if let Ok(header_name) = HeaderName::from_bytes(lower.as_bytes()) {
                builder = builder.header(header_name, value.clone());
            }
        }
    }
    builder = builder.header("Accept-Encoding", "identity");
    let result = tokio::time::timeout(PROXY_TIMEOUT, builder.send()).await;
    let upstream = match result {
        Err(_) => {
            return upstream_error(
                StatusCode::GATEWAY_TIMEOUT,
                "upstream timeout",
                format!("request timed out after {}s", PROXY_TIMEOUT.as_secs()),
            );
        }
        Ok(Err(error)) => {
            return upstream_error(
                StatusCode::BAD_GATEWAY,
                "upstream fetch failed",
                error.to_string(),
            );
        }
        Ok(Ok(resp)) => resp,
    };
    let status = StatusCode::from_u16(upstream.status().as_u16())
        .unwrap_or(StatusCode::BAD_GATEWAY);
    let mut response = Response::builder().status(status);
    for (name, value) in upstream.headers().iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if ALLOWED_RESPONSE_HEADERS.contains(&lower.as_str())
            || lower.starts_with("x-")
            || lower == "location"
        {
            if let Ok(header_name) = HeaderName::from_bytes(lower.as_bytes()) {
                response = response.header(header_name, value.clone());
            }
        }
    }
    response
        .body(Body::from_stream(upstream.bytes_stream()))
        .unwrap_or_else(|_| StatusCode::BAD_GATEWAY.into_response())
}

async fn remote_stream_handler(
    State(ctx): State<Arc<ServerContext>>,
    req: Request<Body>,
) -> Response {
    let (parts, _body) = req.into_parts();
    if parts.method != Method::GET && parts.method != Method::HEAD {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(json!({ "error": "method not allowed" })),
        )
            .into_response();
    }
    let Some(url) = query_param(&parts.uri, "url") else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid url" })),
        )
            .into_response();
    };
    if !is_http_url(&url) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid url" })),
        )
            .into_response();
    }
    let mut forward_headers = axum::http::HeaderMap::new();
    for (name, value) in parts.headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if matches!(lower.as_str(), "range" | "if-range" | "user-agent") {
            forward_headers.append(name.clone(), value.clone());
        }
    }
    stream_upstream(
        &ctx,
        &url,
        parts.method,
        forward_headers,
        |lower| matches!(lower, "range" | "if-range" | "user-agent"),
        |lower| {
            matches!(
                lower,
                "content-type"
                    | "content-length"
                    | "content-range"
                    | "accept-ranges"
                    | "cache-control"
                    | "etag"
                    | "last-modified"
            )
        },
        true,
    )
    .await
}
