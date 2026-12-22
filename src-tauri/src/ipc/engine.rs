use serde_json::{json, Value};

use crate::host_tools;
use crate::logger;

/// 检测宿主机是否安装 ffmpeg / mpv（通过终端命令查询 PATH 与版本）
pub async fn handle_invoke(_channel: &str, _args: &[Value]) -> Result<Value, String> {
    let (ffmpeg, mpv) = tokio::task::spawn_blocking(|| {
        (
            host_tools::detect_tool("ffmpeg"),
            host_tools::detect_tool("mpv"),
        )
    })
    .await
    .map_err(|e| format!("host engine check failed: {e}"))?;

    logger::info(
        "process",
        &format!(
            "宿主机引擎检测: ffmpeg={} ({}), mpv={} ({})",
            if ffmpeg.installed { "可用" } else { "未检测到" },
            ffmpeg.path.as_deref().unwrap_or("-"),
            if mpv.installed { "可用" } else { "未检测到" },
            mpv.path.as_deref().unwrap_or("-"),
        ),
    );

    Ok(json!({
        "ffmpeg": ffmpeg,
        "mpv": mpv,
        "platform": std::env::consts::OS,
    }))
}
