use std::sync::Arc;

use splayer_server::{build_router, dispatch, HostBridge, ServerContext, StandaloneHost};
use tower::ServiceExt;

fn make_ctx() -> Arc<ServerContext> {
    let host: Arc<dyn HostBridge> = Arc::new(StandaloneHost::default());
    ServerContext::new(host)
}

#[tokio::test]
async fn api_info_and_netease_compat_routes() {
    let app = build_router(make_ctx());
    let resp = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/api")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("NeteaseCloudMusicApi"));
    assert!(text.contains("QQMusicAPI"));

    let resp = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/netease")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("@neteaseapireborn/api"));

    let resp = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/netease/inner/version")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("\"code\":200"));

    let resp = app
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/netease/does-not-exist")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), axum::http::StatusCode::NOT_FOUND);
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("API not found"));
}

#[tokio::test]
async fn root_is_not_served_anymore() {
    let app = build_router(make_ctx());
    let resp = app
        .oneshot(
            axum::http::Request::builder()
                .uri("/")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), axum::http::StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn local_file_range_via_dispatch() {
    let dir = std::env::temp_dir().join(format!("splayer-server-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("audio.bin");
    std::fs::write(&file, b"0123456789").unwrap();

    let ctx = make_ctx();
    let path = splayer_server::http_util::encode_uri_component(file.to_string_lossy().as_ref());
    let resp = dispatch(
        ctx,
        "GET",
        &format!("/api/local-file?path={path}"),
        vec![("Range".to_string(), "bytes=2-5".to_string())],
        vec![],
    )
    .await
    .unwrap();
    assert_eq!(resp.status, 206);
    let content_range = resp
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-range"))
        .map(|(_, v)| v.as_str());
    assert_eq!(content_range, Some("bytes 2-5/10"));
    assert_eq!(String::from_utf8_lossy(&resp.body), "2345");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn control_status_works_with_host() {
    let app = build_router(make_ctx());
    let resp = app
        .oneshot(
            axum::http::Request::builder()
                .uri("/api/control/status")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), axum::http::StatusCode::OK);
    let bytes = axum::body::to_bytes(resp.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("获取状态成功"));
}

#[tokio::test]
async fn proxy_setting_is_in_process() {
    let ctx = make_ctx();
    ctx.set_proxy("http://127.0.0.1:1".to_string());
    assert_eq!(ctx.resolve_proxy(), "http://127.0.0.1:1");
    ctx.set_proxy(String::new());
    assert_eq!(ctx.resolve_proxy(), "");
    let _ = make_ctx;
}
