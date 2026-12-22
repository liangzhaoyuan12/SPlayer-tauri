use std::sync::Arc;

use axum::body::{to_bytes, Body, Bytes};
use axum::extract::State;
use axum::http::{header, HeaderMap, Method, Request, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use ncm_api_rs::api::Query;
use ncm_api_rs::{create_client, ApiResponse};
use serde_json::{json, Value};

use crate::http_util::{merged_params, query_param};
use crate::state::ServerContext;

pub const DEFAULT_AMLL_DB_SERVER: &str = "https://amlldb.bikonoo.com/ncm-lyrics/%s.ttml";

/// Build the ncm-api-rs axum router exposing all generated NetEase endpoints,
/// wrapped with compatibility middleware for custom routes and API quirks.
/// The returned router is state-less (already satisfied) and should be nested at `/api/netease`.
pub fn nested_router(ctx: Arc<ServerContext>) -> Router {
    let client = create_client(None);
    let app = ncm_api_rs::server::build_app(client);
    let fallback_ctx = ctx.clone();
    let app = app.fallback(move |req: axum::extract::Request| {
        let ctx = fallback_ctx.clone();
        async move { handle_fallback(ctx, req).await }
    });
    app.layer(axum::middleware::from_fn(rewrite_random_cn_ip))
        .layer(axum::middleware::from_fn_with_state(ctx, compat_middleware))
}

async fn handle_fallback(ctx: Arc<ServerContext>, req: axum::extract::Request) -> Response {
    let method = req.method().clone();
    let raw_path = req.uri().path().to_string();
    let stripped = raw_path.strip_prefix("/api/netease").unwrap_or(&raw_path);
    let path = if stripped.is_empty() { "/" } else { stripped }.to_string();
    if path == "/lyric/ttml" {
        if method == Method::GET || method == Method::HEAD || method == Method::POST {
            return ttml_lyric(&ctx, req.uri()).await;
        }
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let needs_body = is_compat_wrapped_path(&path)
        || path == "/song/url/v1"
        || path == "/register/anonimous"
        || is_xeapi_extra_path(&path)
        || path == "/inner/version"
        || path == "/eapi/decrypt"
        || path.starts_with("/cloud/upload/");
    if needs_body && (method == Method::GET || method == Method::POST) {
        let (parts, body) = req.into_parts();
        let body_bytes = if method == Method::POST {
            to_bytes(body, 2 * 1024 * 1024).await.unwrap_or_default()
        } else {
            Bytes::new()
        };
        if is_compat_wrapped_path(&path) {
            return handle_compat_wrapped(&ctx, &path, &parts.headers, &parts.uri, &body_bytes)
                .await;
        }
        if path == "/song/url/v1" {
            return handle_xeapi_song_url_v1(&ctx, &parts.headers, &parts.uri, &body_bytes).await;
        }
        if path == "/register/anonimous" {
            return handle_xeapi_register(&ctx, &parts.headers, &parts.uri, &body_bytes).await;
        }
        if is_xeapi_extra_path(&path) {
            return handle_xeapi_extra(&ctx, &path, &parts.headers, &parts.uri, &body_bytes).await;
        }
        return handle_custom_relpath(&path, &parts.headers, &parts.uri, &body_bytes).await;
    }
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": "API not found" })),
    )
        .into_response()
}

fn has_param(query: &str, key: &str) -> bool {
    url::form_urlencoded::parse(query.as_bytes()).any(|(k, _)| k == key)
}

fn param_is_true(query: &str, key: &str) -> bool {
    url::form_urlencoded::parse(query.as_bytes())
        .any(|(k, v)| k == key && (v.eq_ignore_ascii_case("true") || v == "1"))
}

/// ncm-api-rs already supports `realIP`; the frontend instead sends `randomCNIP=true`.
/// Rewrite that flag into a randomized CN `realIP` before ncm's extractor sees it.
async fn rewrite_random_cn_ip(mut req: Request<Body>, next: Next) -> Response {
    let uri = req.uri().clone();
    if let Some(query) = uri.query() {
        if param_is_true(query, "randomCNIP") && !has_param(query, "realIP") {
            let ip = ncm_api_rs::util::ip::generate_random_chinese_ip();
            let new_pq = format!("{}?{}&realIP={}", uri.path(), query, ip);
            if let Ok(new_uri) = new_pq.parse::<Uri>() {
                *req.uri_mut() = new_uri;
            }
        }
    }
    next.run(req).await
}

/// Rebuild the request URI with a single `cookie` query parameter.
fn with_cookie_param(uri: &Uri, cookie_value: &str) -> Option<Uri> {
    let mut pairs: Vec<(String, String)> = uri
        .query()
        .map(|q| {
            url::form_urlencoded::parse(q.as_bytes())
                .into_owned()
                .collect()
        })
        .unwrap_or_default();
    pairs.retain(|(k, _)| k != "cookie");
    pairs.push(("cookie".to_string(), cookie_value.to_string()));
    let qs = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish();
    let path = uri.path();
    let target = if qs.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{qs}")
    };
    target.parse::<Uri>().ok()
}

/// The Node.js service always attaches the anonymous `MUSIC_A` token when the
/// caller has no `MUSIC_U` login cookie. Many endpoints (dynamic cover, comment
/// hug list, ugc search, ...) require that anonymous login to return 200.
async fn inject_anonymous_cookie(ctx: &ServerContext, req: &mut Request<Body>) {
    let uri = req.uri().clone();
    let cookie = query_param(&uri, "cookie").unwrap_or_default();
    if cookie.contains("MUSIC_U=") || cookie.contains("MUSIC_A=") {
        return;
    }
    let token = match ctx.xeapi.anonymous_token().await {
        Some(token) if !token.is_empty() => Some(token),
        _ => {
            if let Err(error) = ctx.xeapi.ensure_ready(&ctx.direct_client).await {
                ctx.log_error("server", &format!("anonymous token init failed: {error}"));
            }
            ctx.xeapi
                .anonymous_token()
                .await
                .filter(|token| !token.is_empty())
        }
    };
    let Some(token) = token else {
        return;
    };
    let mut merged = cookie;
    if !merged.is_empty() && !merged.ends_with(';') {
        merged.push(';');
    }
    merged.push_str("MUSIC_A=");
    merged.push_str(&token);
    if let Some(new_uri) = with_cookie_param(&uri, &merged) {
        *req.uri_mut() = new_uri;
    }
}

async fn compat_middleware(
    State(ctx): State<Arc<ServerContext>>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    let method = req.method().clone();
    let raw_path = req.uri().path().to_string();
    // Depending on the axum nesting stage, the URI may or may not keep the `/api/netease` prefix.
    let stripped = raw_path.strip_prefix("/api/netease").unwrap_or(&raw_path);
    let path = if stripped.is_empty() { "/" } else { stripped }.to_string();

    if path != "/register/anonimous" {
        inject_anonymous_cookie(&ctx, &mut req).await;
    }

    if path == "/" && (method == Method::GET || method == Method::HEAD) {
        return Json(info_json()).into_response();
    }
    if path == "/lyric/ttml" {
        if method == Method::GET || method == Method::HEAD || method == Method::POST {
            return ttml_lyric(&ctx, req.uri()).await;
        }
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let needs_body = is_compat_wrapped_path(&path)
        || path == "/song/url/v1"
        || path == "/register/anonimous"
        || is_xeapi_extra_path(&path)
        || path == "/inner/version"
        || path == "/eapi/decrypt"
        || path.starts_with("/cloud/upload/");
    if needs_body && (method == Method::GET || method == Method::POST) {
        let (parts, body) = req.into_parts();
        let body_bytes = if method == Method::POST {
            to_bytes(body, 2 * 1024 * 1024).await.unwrap_or_default()
        } else {
            Bytes::new()
        };
        if is_compat_wrapped_path(&path) {
            return handle_compat_wrapped(&ctx, &path, &parts.headers, &parts.uri, &body_bytes)
                .await;
        }
        if path == "/song/url/v1" {
            return handle_xeapi_song_url_v1(&ctx, &parts.headers, &parts.uri, &body_bytes).await;
        }
        if path == "/register/anonimous" {
            return handle_xeapi_register(&ctx, &parts.headers, &parts.uri, &body_bytes).await;
        }
        if is_xeapi_extra_path(&path) {
            return handle_xeapi_extra(&ctx, &path, &parts.headers, &parts.uri, &body_bytes).await;
        }
        return handle_custom_relpath(&path, &parts.headers, &parts.uri, &body_bytes).await;
    }
    next.run(req).await
}

pub fn info_json() -> Value {
    json!({
        "name": "@neteaseapireborn/api",
        "description": "网易云音乐 API Enhanced (Rust / ncm-api-rs)",
        "author": "@MoeFurina",
        "license": "MIT",
        "url": "https://github.com/NeteaseCloudMusicApiEnhanced/api-enhanced"
    })
}

async fn ttml_lyric(ctx: &ServerContext, uri: &Uri) -> Response {
    let Some(id) = query_param(uri, "id").filter(|s| !s.is_empty()) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "id is required" })),
        )
            .into_response();
    };
    let server = ctx
        .host
        .store_get("amllDbServer")
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_AMLL_DB_SERVER.to_string());
    let url = server.replace("%s", &id);
    match ctx.direct_client.get(&url).send().await {
        Ok(resp) if resp.status() == 200 => match resp.text().await {
            Ok(text) => (
                [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
                text,
            )
                .into_response(),
            Err(_) => Json(Value::Null).into_response(),
        },
        Ok(_) => Json(Value::Null).into_response(),
        Err(error) => {
            ctx.log_error("server", &format!("TTML Lyric Fetch Error: {error}"));
            Json(Value::Null).into_response()
        }
    }
}

fn query_from_params(params: &std::collections::HashMap<String, String>) -> Query {
    let mut query = Query::new();
    for (k, v) in params {
        match k.as_str() {
            "cookie" => query.cookie = Some(v.clone()),
            "realIP" => query.real_ip = Some(v.clone()),
            "proxy" => query.proxy = Some(v.clone()),
            "randomCNIP" => {
                query.random_cn_ip = v.eq_ignore_ascii_case("true") || v == "1";
            }
            _ => {
                query.params.insert(k.clone(), v.clone());
            }
        }
    }
    query
}

fn respond_ncm(result: Result<ApiResponse, ncm_api_rs::NcmError>) -> Response {
    match result {
        Ok(resp) => {
            let status = StatusCode::from_u16(resp.status.clamp(100, 599) as u16)
                .unwrap_or(StatusCode::OK);
            let mut response = (status, Json(resp.body)).into_response();
            for cookie in resp.cookie {
                if let Ok(value) = header::HeaderValue::from_str(&cookie) {
                    response.headers_mut().append(header::SET_COOKIE, value);
                }
            }
            response
        }
        Err(err) => {
            let (status, body): (StatusCode, Value) = match &err {
                ncm_api_rs::NcmError::AuthRequired(msg) => (
                    StatusCode::from_u16(301).unwrap_or(StatusCode::OK),
                    json!({ "code": 301, "msg": msg }),
                ),
                ncm_api_rs::NcmError::InvalidParam(msg) => (
                    StatusCode::BAD_REQUEST,
                    json!({ "code": 400, "msg": msg }),
                ),
                ncm_api_rs::NcmError::Api { code, msg } => {
                    let status = StatusCode::from_u16(*code as u16)
                        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                    (status, json!({ "code": code, "msg": msg }))
                }
                other => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({ "code": 500, "msg": other.to_string() }),
                ),
            };
            (status, Json(body)).into_response()
        }
    }
}

fn xeapi_real_ip(params: &std::collections::HashMap<String, String>) -> Option<String> {
    if let Some(ip) = params.get("realIP").filter(|s| !s.is_empty()) {
        return Some(ip.clone());
    }
    let random = params
        .get("randomCNIP")
        .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
        .unwrap_or(false);
    if random {
        return Some(ncm_api_rs::util::ip::generate_random_chinese_ip());
    }
    None
}

fn xeapi_client_for_params(
    ctx: &ServerContext,
    params: &std::collections::HashMap<String, String>,
) -> Result<reqwest::Client, String> {
    match params.get("proxy").map(String::as_str).filter(|p| !p.trim().is_empty()) {
        Some(proxy) => ctx.client_for_proxy(proxy),
        None => Ok(ctx.direct_client.clone()),
    }
}

fn respond_xeapi_body(body: Value) -> Response {
    let code = body.get("code").and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
    });
    let status = match code {
        Some(200) | Some(201) | Some(302) | Some(400) | Some(502) | Some(800) | Some(801)
        | Some(802) | Some(803) => StatusCode::OK,
        Some(c) if (100..600).contains(&c) => {
            StatusCode::from_u16(c as u16).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
        }
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(body)).into_response()
}

async fn handle_xeapi_song_url_v1(
    ctx: &ServerContext,
    headers: &HeaderMap,
    uri: &Uri,
    body: &Bytes,
) -> Response {
    let params = merged_params(headers, uri, body);
    let id = params.get("id").cloned().unwrap_or_default();
    if id.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "code": 400, "msg": "id is required" })),
        )
            .into_response();
    }
    let level = params
        .get("level")
        .cloned()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "standard".to_string());
    let encode_type = if level == "vivid" { "mp3" } else { "flac" };
    let mut fields: Vec<(String, String)> = vec![
        ("ids".to_string(), format!("[{id}]")),
        ("level".to_string(), level.clone()),
        ("encodeType".to_string(), encode_type.to_string()),
    ];
    if level == "sky" {
        let immerse_type = params
            .get("immerseType")
            .cloned()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "c51".to_string());
        fields.push(("immerseType".to_string(), immerse_type));
    }
    let mut cookie = params.get("cookie").cloned().unwrap_or_default();
    if level == "vivid" {
        if !cookie.is_empty() {
            cookie.push_str("; ");
        }
        cookie.push_str("os=android;appver=9.5.61");
    }
    let cookie_opt = if cookie.is_empty() {
        None
    } else {
        Some(cookie.as_str())
    };
    let real_ip = xeapi_real_ip(&params);
    let client = match xeapi_client_for_params(ctx, &params) {
        Ok(c) => c,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "code": 502, "msg": error })),
            )
                .into_response();
        }
    };
    if let Err(error) = ctx.xeapi.ensure_ready(&ctx.direct_client).await {
        ctx.log_error("server", &format!("xeapi config init failed: {error}"));
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "code": 500, "msg": error })),
        )
            .into_response();
    }
    match ctx
        .xeapi
        .request(
            &client,
            "/api/song/enhance/player/url/v1",
            &fields,
            cookie_opt,
            real_ip.as_deref(),
        )
        .await
    {
        Ok(resp) => respond_xeapi_body(resp.body),
        Err(error) => {
            ctx.log_error("server", &format!("xeapi song/url/v1 failed: {error}"));
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "code": 502, "msg": error })),
            )
                .into_response()
        }
    }
}

async fn handle_xeapi_register(
    ctx: &ServerContext,
    headers: &HeaderMap,
    uri: &Uri,
    body: &Bytes,
) -> Response {
    let params = merged_params(headers, uri, body);
    let cookie = params.get("cookie").cloned().filter(|s| !s.is_empty());
    let real_ip = xeapi_real_ip(&params);
    let client = match xeapi_client_for_params(ctx, &params) {
        Ok(c) => c,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "code": 502, "msg": error })),
            )
                .into_response();
        }
    };
    if let Err(error) = ctx.xeapi.ensure_public_key(&ctx.direct_client).await {
        ctx.log_error("server", &format!("xeapi config init failed: {error}"));
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "code": 500, "msg": error })),
        )
            .into_response();
    }
    match ctx
        .xeapi
        .register_anonimous(&client, cookie.as_deref(), real_ip.as_deref())
        .await
    {
        Ok(resp) => respond_xeapi_body(resp.body),
        Err(error) => {
            ctx.log_error("server", &format!("xeapi register/anonimous failed: {error}"));
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "code": 502, "msg": error })),
            )
                .into_response()
        }
    }
}

fn is_xeapi_extra_path(path: &str) -> bool {
    matches!(
        path,
        "/dislike/list" | "/dj/category/list" | "/mlog/mycollect"
    )
}

/// Endpoints added in the Node.js 4.42 release that `ncm-api-rs 0.1.0` does not
/// generate yet, but which only need a plain xeapi call.
async fn handle_xeapi_extra(
    ctx: &ServerContext,
    path: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &Bytes,
) -> Response {
    let params = merged_params(headers, uri, body);
    let cookie = params.get("cookie").cloned().filter(|s| !s.is_empty());
    let real_ip = xeapi_real_ip(&params);
    let client = match xeapi_client_for_params(ctx, &params) {
        Ok(client) => client,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "code": 502, "msg": error })),
            )
                .into_response();
        }
    };
    if let Err(error) = ctx.xeapi.ensure_ready(&ctx.direct_client).await {
        ctx.log_error("server", &format!("xeapi config init failed: {error}"));
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "code": 500, "msg": error })),
        )
            .into_response();
    }
    let (endpoint, fields): (&str, Vec<(String, String)>) = match path {
        "/dislike/list" => ("/api/music/dislike/get", vec![]),
        "/dj/category/list" => ("/api/dj/radio/category/list", vec![]),
        "/mlog/mycollect" => (
            "/api/mlog/mycollect/bytime/get",
            vec![
                (
                    "time".to_string(),
                    params.get("time").cloned().unwrap_or_else(|| "-1".to_string()),
                ),
                (
                    "limit".to_string(),
                    params
                        .get("limit")
                        .cloned()
                        .unwrap_or_else(|| "30".to_string()),
                ),
                (
                    "mlogType".to_string(),
                    params
                        .get("type")
                        .cloned()
                        .unwrap_or_else(|| "3".to_string()),
                ),
            ],
        ),
        _ => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "API not found" })),
            )
                .into_response();
        }
    };
    match ctx
        .xeapi
        .request(
            &client,
            endpoint,
            &fields,
            cookie.as_deref(),
            real_ip.as_deref(),
        )
        .await
    {
        Ok(resp) => respond_xeapi_body(resp.body),
        Err(error) => {
            ctx.log_error("server", &format!("xeapi {path} failed: {error}"));
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "code": 502, "msg": error })),
            )
                .into_response()
        }
    }
}

fn is_compat_wrapped_path(path: &str) -> bool {
    matches!(
        path,
        "/login/qr/key"
            | "/login/qr/create"
            | "/login/qr/check"
            | "/login/status"
            | "/login/refresh"
            | "/login/cellphone"
            | "/login"
            | "/user/detail"
            | "/verify/getQr"
            | "/verify/get/qr"
    )
}

fn append_cookies(response: &mut Response, cookies: &[String]) {
    for cookie in cookies {
        if let Ok(value) = header::HeaderValue::from_str(cookie) {
            response.headers_mut().append(header::SET_COOKIE, value);
        }
    }
}

fn rename_avatar_fields(body: &mut Value) {
    if let Ok(text) = serde_json::to_string(&*body) {
        if text.contains("avatarImgId_str") {
            if let Ok(parsed) =
                serde_json::from_str::<Value>(&text.replace("avatarImgId_str", "avatarImgIdStr"))
            {
                *body = parsed;
            }
        }
    }
}

fn cookie_value(cookie: &str, name: &str) -> Option<String> {
    cookie.split(';').find_map(|part| {
        let (key, value) = part.trim().split_once('=')?;
        (key == name && !value.is_empty()).then(|| value.to_string())
    })
}

/// Mirror the response wrappers that the Node.js API modules add on top of the raw
/// NetEase payloads. `ncm-api-rs` returns raw responses, which breaks front-end code
/// expecting e.g. `res.data.unikey` or `cookie` on login endpoints.
async fn handle_compat_wrapped(
    ctx: &ServerContext,
    path: &str,
    headers: &HeaderMap,
    uri: &Uri,
    body: &Bytes,
) -> Response {
    let params = merged_params(headers, uri, body);
    let query = query_from_params(&params);
    let client = create_client(None);
    match path {
        "/login/qr/key" => match client.login_qr_key(&query).await {
            Ok(resp) => {
                let wrapped = json!({ "code": 200, "data": resp.body });
                let mut response = (StatusCode::OK, Json(wrapped)).into_response();
                append_cookies(&mut response, &resp.cookie);
                response
            }
            Err(err) => respond_ncm(Err(err)),
        },
        "/login/qr/create" => {
            let key = params.get("key").cloned().unwrap_or_default();
            let platform = params.get("platform").map(String::as_str).unwrap_or("pc");
            let mut url = format!("https://music.163.com/login?codekey={key}");
            if platform == "web" {
                let cookie = params.get("cookie").cloned().unwrap_or_default();
                let device = cookie_value(&cookie, "sDeviceId")
                    .unwrap_or_else(|| format!("unknown-{}", rand::random::<u32>() % 1_000_000));
                url.push_str(&format!(
                    "&chainId=v1_{device}_web_login_{}",
                    crate::state::now_ms()
                ));
            }
            let want_image = params
                .get("qrimg")
                .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
                .unwrap_or(false);
            let qrimg = if want_image {
                crate::qr::data_url(&url).unwrap_or_default()
            } else {
                String::new()
            };
            Json(json!({
                "code": 200,
                "data": { "qrurl": url, "qrimg": qrimg }
            }))
            .into_response()
        }
        "/login/qr/check" => match client.login_qr_check(&query).await {
            Ok(mut resp) => {
                if let Value::Object(ref mut map) = resp.body {
                    map.insert("cookie".to_string(), json!(resp.cookie.join(";")));
                }
                let mut response = (StatusCode::OK, Json(resp.body)).into_response();
                append_cookies(&mut response, &resp.cookie);
                response
            }
            Err(ncm_api_rs::NcmError::Api { code, msg }) => {
                // 800/801/802/803 are normal QR polling states, not HTTP failures.
                let mut body = json!({ "code": code, "msg": msg });
                if let Value::Object(ref mut map) = body {
                    map.insert("cookie".to_string(), json!(""));
                }
                (StatusCode::OK, Json(body)).into_response()
            }
            Err(_) => (StatusCode::OK, Json(json!({}))).into_response(),
        },
        "/login/status" => match client.login_status(&query).await {
            Ok(resp) => {
                let ok = resp.body.get("code").and_then(Value::as_i64) == Some(200);
                let body = if ok {
                    json!({ "data": resp.body })
                } else {
                    resp.body
                };
                let mut response = (StatusCode::OK, Json(body)).into_response();
                append_cookies(&mut response, &resp.cookie);
                response
            }
            Err(err) => respond_ncm(Err(err)),
        },
        "/login/refresh" => match client.login_refresh(&query).await {
            Ok(mut resp) => {
                if resp.body.get("code").and_then(Value::as_i64) == Some(200) {
                    if let Value::Object(ref mut map) = resp.body {
                        map.insert("cookie".to_string(), json!(resp.cookie.join(";")));
                    }
                }
                respond_ncm(Ok(resp))
            }
            Err(err) => respond_ncm(Err(err)),
        },
        "/login/cellphone" => match client.login_cellphone(&query).await {
            Ok(mut resp) => {
                if resp.body.get("code").and_then(Value::as_i64) == Some(200) {
                    rename_avatar_fields(&mut resp.body);
                    if let Value::Object(ref mut map) = resp.body {
                        map.insert("cookie".to_string(), json!(resp.cookie.join(";")));
                    }
                }
                respond_ncm(Ok(resp))
            }
            Err(err) => respond_ncm(Err(err)),
        },
        "/login" => match client.login(&query).await {
            Ok(mut resp) => {
                if resp.body.get("code").and_then(Value::as_i64) == Some(200) {
                    rename_avatar_fields(&mut resp.body);
                    if let Value::Object(ref mut map) = resp.body {
                        map.insert("cookie".to_string(), json!(resp.cookie.join(";")));
                    }
                }
                respond_ncm(Ok(resp))
            }
            Err(err) => respond_ncm(Err(err)),
        },
        "/user/detail" => match client.user_detail(&query).await {
            Ok(mut resp) => {
                rename_avatar_fields(&mut resp.body);
                respond_ncm(Ok(resp))
            }
            Err(err) => respond_ncm(Err(err)),
        },
        "/verify/getQr" => match client.verify_get_qr(&query).await {
            Ok(mut resp) => {
                if let Some(qrurl) = resp
                    .body
                    .pointer("/data/qrurl")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                {
                    let qrimg = crate::qr::data_url(&qrurl).unwrap_or_default();
                    if let Some(data) = resp.body.get_mut("data").and_then(Value::as_object_mut) {
                        data.insert("qrimg".to_string(), Value::String(qrimg));
                    }
                }
                respond_ncm(Ok(resp))
            }
            Err(err) => respond_ncm(Err(err)),
        },
        _ => {
            let _ = ctx;
            (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "API not found" })),
            )
                .into_response()
        }
    }
}

async fn handle_custom_relpath(path: &str, headers: &HeaderMap, uri: &Uri, body: &Bytes) -> Response {
    let params = merged_params(headers, uri, body);
    let query = query_from_params(&params);
    let client = create_client(None);
    match path {
        "/inner/version" => respond_ncm(client.inner_version().await),
        "/eapi/decrypt" => respond_ncm(client.eapi_decrypt(&query)),
        "/cloud/upload/check" => respond_ncm(client.cloud_upload_check(&query).await),
        "/cloud/upload/info" => respond_ncm(client.cloud_upload_info(&query).await),
        "/cloud/upload/publish" => respond_ncm(client.cloud_publish(&query).await),
        "/cloud/upload/token/check" => respond_ncm(client.cloud_upload_token_check(&query).await),
        "/cloud/upload/token/alloc" => respond_ncm(client.cloud_upload_token_alloc(&query).await),
        "/cloud/upload/complete/info" => {
            respond_ncm(client.cloud_upload_complete_info(&query).await)
        }
        "/cloud/upload/complete/pub" => {
            respond_ncm(client.cloud_upload_complete_pub(&query).await)
        }
        _ => (StatusCode::NOT_FOUND, Json(json!({ "error": "API not found" }))).into_response(),
    }
}
