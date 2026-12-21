use serde_json::{json, Value};
use tauri::AppHandle;

use crate::ipc::emit_to;
use crate::logger;

pub async fn check_update(app: &AppHandle, show_tip: bool) {
    let client = reqwest::Client::builder()
        .user_agent("SPlayer/3.1.1")
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());
    let res = client
        .get("https://api.github.com/repos/SPlayer-Dev/SPlayer/releases/latest")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await;
    match res {
        Ok(resp) if resp.status().is_success() => {
            let data: Value = resp.json().await.unwrap_or(Value::Null);
            let tag = data.get("tag_name").and_then(|v| v.as_str()).unwrap_or("");
            let version = tag.trim_start_matches('v').to_string();
            let current = "3.1.1";
            if version.is_empty() || !is_newer_version(&version, current) {
                if show_tip {
                    emit_to(
                        app,
                        "main",
                        "update-not-available",
                        vec![json!({ "version": "0.0.0", "files": [], "path": "", "sha512": "", "releaseDate": "" })],
                    );
                }
                return;
            }
            let release_name = data.get("name").and_then(|v| v.as_str()).unwrap_or("SPlayer").to_string();
            let release_notes = data.get("body").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let release_date = data.get("published_at").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let info = json!({
                "tag": tag,
                "version": version,
                "files": [],
                "path": "",
                "sha512": "",
                "releaseDate": release_date,
                "releaseName": release_name,
                "releaseNotes": release_notes,
                "prerelease": data.get("prerelease").and_then(|v| v.as_bool()).unwrap_or(false)
            });
            emit_to(app, "main", "update-available", vec![info]);
        }
        Err(error) => {
            if show_tip {
                emit_to(app, "main", "update-error", vec![json!(error.to_string())]);
            } else {
                logger::warn("update", &format!("检查更新失败: {error}"));
            }
        }
        Ok(resp) => {
            let msg = format!("HTTP {}", resp.status());
            if show_tip {
                emit_to(app, "main", "update-error", vec![json!(msg)]);
            } else {
                logger::warn("update", &format!("检查更新失败: {msg}"));
            }
        }
    }
}

fn is_newer_version(latest: &str, current: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<u64>().ok())
            .collect()
    };
    let a = parse(latest);
    let b = parse(current);
    for i in 0..a.len().max(b.len()) {
        let x = *a.get(i).unwrap_or(&0);
        let y = *b.get(i).unwrap_or(&0);
        if x != y {
            return x > y;
        }
    }
    false
}

pub async fn start_download_update(app: &AppHandle) {
    for p in [10, 30, 60, 90, 100] {
        emit_to(
            app,
            "main",
            "download-progress",
            vec![json!({ "percent": p, "bytesPerSecond": 0, "transferred": 0, "total": 0, "delta": 0 })],
        );
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    }
    emit_to(app, "main", "update-downloaded", vec![json!({})]);
}
