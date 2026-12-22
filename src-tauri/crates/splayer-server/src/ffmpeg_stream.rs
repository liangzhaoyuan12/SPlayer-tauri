use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::StreamExt;
use serde_json::json;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio_util::io::ReaderStream;

use crate::host_tools;
use crate::http_util::query_param;
use crate::state::ServerContext;

pub fn routes() -> Router<Arc<ServerContext>> {
    Router::new().route("/api/ffmpeg-stream", get(ffmpeg_stream_handler))
}

fn is_local_api_url(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
    else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or("");
    host.starts_with("localhost") || host.starts_with("127.0.0.1")
}

fn parse_duration_line(line: &str) -> Option<f64> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("Duration:")?.trim();
    if rest.starts_with("N/A") {
        return Some(0.0);
    }
    let time_part = rest.split(',').next()?.trim();
    let mut parts = time_part.split(':');
    let hours: f64 = parts.next()?.trim().parse().ok()?;
    let minutes: f64 = parts.next()?.trim().parse().ok()?;
    let seconds: f64 = parts.next()?.trim().parse().ok()?;
    if !hours.is_finite() || !minutes.is_finite() || !seconds.is_finite() {
        return None;
    }
    Some(hours * 3600.0 + minutes * 60.0 + seconds)
}

fn parse_f64_param(raw: Option<String>, default: f64) -> f64 {
    raw.and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(default)
}

fn parse_u32_param(raw: Option<String>, default: u32) -> u32 {
    raw.and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(default)
}

async fn ffmpeg_stream_handler(
    State(ctx): State<Arc<ServerContext>>,
    req: Request<Body>,
) -> Response {
    if req.method() != Method::GET {
        return (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(json!({ "error": "method not allowed" })),
        )
            .into_response();
    }

    let uri = req.uri();
    let Some(url) = query_param(uri, "url") else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "url is required" })),
        )
            .into_response();
    };
    if !is_local_api_url(&url) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "url must be a local API url" })),
        )
            .into_response();
    }

    let start = parse_f64_param(query_param(uri, "start"), 0.0)
        .max(0.0)
        .min(86_400.0);
    let rate = parse_f64_param(query_param(uri, "rate"), 1.0).clamp(0.5, 2.0);
    let sample_rate = parse_u32_param(query_param(uri, "sr"), 48_000).clamp(8_000, 96_000);

    let ffmpeg_program = host_tools::resolve_tool_program("ffmpeg");
    ctx.log_debug(
        "ffmpeg",
        &format!("stream start url={url} start={start:.3} rate={rate:.3} sr={sample_rate}"),
    );

    let mut cmd = Command::new(&ffmpeg_program);
    cmd.arg("-hide_banner")
        .arg("-nostdin")
        .arg("-loglevel")
        .arg("info");
    if start > 0.0005 {
        cmd.arg("-ss").arg(format!("{start:.6}"));
    }
    cmd.arg("-i")
        .arg(&url)
        .args(["-vn", "-sn", "-dn", "-map", "0:a:0"]);
    if (rate - 1.0).abs() > 0.001 {
        cmd.arg("-af").arg(format!("atempo={rate:.4}"));
    }
    cmd.args([
        "-ac",
        "2",
        "-ar",
        &sample_rate.to_string(),
        "-f",
        "f32le",
        "-acodec",
        "pcm_f32le",
        "pipe:1",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .kill_on_drop(true);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": format!("无法启动 ffmpeg: {err}") })),
            )
                .into_response();
        }
    };

    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill().await;
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "无法读取 ffmpeg 输出" })),
        )
            .into_response();
    };
    let Some(stderr) = child.stderr.take() else {
        let _ = child.kill().await;
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "无法读取 ffmpeg 错误输出" })),
        )
            .into_response();
    };

    let (probe_tx, probe_rx) = tokio::sync::oneshot::channel::<Result<f64, String>>();
    let mut probe_tx = Some(probe_tx);
    let log_ctx = ctx.clone();
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        let mut errors: Vec<String> = Vec::new();
        while let Ok(Some(line)) = lines.next_line().await {
            if probe_tx.is_some() {
                if let Some(duration) = parse_duration_line(&line) {
                    if let Some(tx) = probe_tx.take() {
                        let _ = tx.send(Ok(duration));
                    }
                }
            }
            let lower = line.to_ascii_lowercase();
            if errors.len() < 4
                && (lower.contains("error")
                    || lower.contains("invalid data")
                    || lower.contains("failed")
                    || lower.contains("no such file"))
            {
                errors.push(line.trim().chars().take(240).collect());
                log_ctx.log_warn("ffmpeg", line.trim());
            }
        }
        if let Some(tx) = probe_tx.take() {
            let msg = if errors.is_empty() {
                "ffmpeg 未输出有效音频信息".to_string()
            } else {
                errors.join("; ")
            };
            let _ = tx.send(Err(msg));
        }
    });

    let duration = match tokio::time::timeout(Duration::from_millis(1500), probe_rx).await {
        Ok(Ok(Ok(duration))) => duration,
        Ok(Ok(Err(message))) => {
            let _ = child.kill().await;
            return (
                StatusCode::BAD_GATEWAY,
                Json(json!({ "error": message })),
            )
                .into_response();
        }
        _ => 0.0,
    };

    let done_ctx = ctx.clone();
    let body_stream = futures_util::stream::unfold(
        (child, ReaderStream::with_capacity(stdout, 32 * 1024)),
        move |(mut child, mut reader)| {
            let done_ctx = done_ctx.clone();
            async move {
                match reader.next().await {
                    Some(Ok(bytes)) => Some((Ok::<_, std::io::Error>(bytes), (child, reader))),
                    Some(Err(err)) => Some((Err(err), (child, reader))),
                    None => {
                        match child.wait().await {
                            Ok(status) if !status.success() => {
                                done_ctx.log_warn(
                                    "ffmpeg",
                                    &format!("ffmpeg 进程退出状态: {status}"),
                                );
                            }
                            Err(err) => done_ctx.log_warn(
                                "ffmpeg",
                                &format!("等待 ffmpeg 进程失败: {err}"),
                            ),
                            _ => {}
                        }
                        None
                    }
                }
            }
        },
    );

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-splayer-audio-sample-rate", sample_rate.to_string())
        .header("x-splayer-audio-channels", "2")
        .header("x-splayer-audio-duration", format!("{duration:.3}"))
        .body(Body::from_stream(body_stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
