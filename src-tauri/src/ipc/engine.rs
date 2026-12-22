use serde_json::{json, Value};

use crate::host_tools;
use crate::logger;

/// 检测宿主机是否安装 mpv（通过终端命令查询 PATH 与版本）。
/// FFmpeg 已改为应用内置的 WASM 引擎，不再需要检测宿主机 ffmpeg。
pub async fn handle_invoke(_channel: &str, _args: &[Value]) -> Result<Value, String> {
    let mpv = tokio::task::spawn_blocking(|| host_tools::detect_tool("mpv"))
        .await
        .map_err(|e| format!("host engine check failed: {e}"))?;

    logger::info(
        "process",
        &format!(
            "宿主机 mpv 检测: {} ({})",
            if mpv.installed { "可用" } else { "未检测到" },
            mpv.path.as_deref().unwrap_or("-"),
        ),
    );

    Ok(json!({
        "mpv": mpv,
        "platform": std::env::consts::OS,
    }))
}
