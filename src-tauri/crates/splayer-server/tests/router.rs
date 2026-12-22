use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use splayer_server::{build_router, HostBridge, ServerContext, StandaloneHost};
use tower::ServiceExt;

fn make_ctx(renderer_dir: Option<PathBuf>, token: &str) -> Arc<ServerContext> {
    let host: Arc<dyn HostBridge> = Arc::new(StandaloneHost::default());
    ServerContext::new(host, token.to_string(), true, renderer_dir, 25884)
}

async fn body_string(response: axum::response::Response) -> String {
    let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap_or_default();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[tokio::test]
async fn api_info_and_netease_compat_routes() {
    let app = build_router(make_ctx(None, ""));
    let resp = app
        .clone()
        .oneshot(Request::builder().uri("/api").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let text = body_string(resp).await;
    assert!(text.contains("NeteaseCloudMusicApi"));
    assert!(text.contains("QQMusicAPI"));

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/netease")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let text = body_string(resp).await;
    assert!(text.contains("@neteaseapireborn/api"));

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/netease/inner/version")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let text = body_string(resp).await;
    assert!(text.contains("\"code\":200"));

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/netease/does-not-exist")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    let text = body_string(resp).await;
    assert!(text.contains("API not found"));
}

#[tokio::test]
async fn local_file_range_and_isolation_headers() {
    let dir = std::env::temp_dir().join(format!("splayer-server-test-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let index = dir.join("index.html");
    std::fs::write(&index, b"<html>hello</html>").unwrap();
    let file = dir.join("audio.bin");
    std::fs::write(&file, b"0123456789").unwrap();

    let app = build_router(make_ctx(Some(dir.clone()), "tok"));

    let resp = app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers()
            .get("cross-origin-opener-policy")
            .and_then(|v| v.to_str().ok()),
        Some("same-origin")
    );

    let path = splayer_server::http_util::encode_uri_component(file.to_string_lossy().as_ref());
    let resp = app
        .oneshot(
            Request::builder()
                .uri(format!("/api/local-file?path={path}"))
                .header("Range", "bytes=2-5")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        resp.headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes 2-5/10")
    );
    let text = body_string(resp).await;
    assert_eq!(text, "2345");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn internal_auth_and_proxy_setting() {
    let ctx = make_ctx(None, "secret");
    let app = build_router(ctx.clone());

    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/__internal/proxy")
                .header("content-type", "application/json")
                .body(Body::from("{\"url\":\"http://127.0.0.1:1\"}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);

    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/__internal/proxy")
                .header("content-type", "application/json")
                .header("x-splayer-token", "secret")
                .body(Body::from("{\"url\":\"\"}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(ctx.resolve_proxy(), "");
}

#[tokio::test]
async fn control_status_works_with_host() {
    let app = build_router(make_ctx(None, ""));
    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/control/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let text = body_string(resp).await;
    assert!(text.contains("获取状态成功"));
}
