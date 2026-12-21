use serde_json::{json, Value};
use std::sync::Arc;
use tauri::{AppHandle, Manager};
use tauri::window::{ProgressBarState, ProgressBarStatus};

use crate::logger;
use crate::AppState;

pub async fn handle_invoke(app: &AppHandle, channel: &str, args: &[Value]) -> Result<Value, String> {
    match channel {
        "test-proxy" => {
            let cfg = args.first().cloned().unwrap_or(Value::Null);
            let protocol = cfg.get("protocol").and_then(|v| v.as_str()).unwrap_or("http");
            let server = cfg.get("server").and_then(|v| v.as_str()).unwrap_or("");
            let port = cfg.get("port").and_then(|v| v.as_u64()).unwrap_or(0);
            let proxy = format!("{protocol}://{server}:{port}");
            let client = reqwest::Client::builder()
                .proxy(reqwest::Proxy::all(&proxy).map_err(|e| e.to_string())?)
                .timeout(std::time::Duration::from_secs(10))
                .build()
                .map_err(|e| e.to_string())?;
            match client.get("https://www.baidu.com").send().await {
                Ok(resp) => Ok(json!(resp.status().as_u16() == 200)),
                Err(_) => Ok(json!(false)),
            }
        }
        "get-all-fonts" => {
            let mut db = fontdb::Database::new();
            db.load_system_fonts();
            let mut names: Vec<String> = db
                .faces()
                .filter_map(|f| f.families.first().map(|(name, _)| name.clone()))
                .collect();
            names.sort();
            names.dedup();
            Ok(json!(names))
        }
        _ => {
            let _ = app;
            Err(format!("Unknown system invoke {channel}"))
        }
    }
}

pub async fn handle_send(app: &AppHandle, from: &str, channel: &str, args: &[Value]) {
    let state = app.state::<Arc<AppState>>();
    match channel {
        "win-loaded" => {
            crate::windows::handle_win_loaded(app, &state);
        }
        "win-min" => {
            if let Some(win) = app.get_webview_window(from) {
                let _ = win.minimize();
            }
        }
        "win-max" => {
            if let Some(win) = app.get_webview_window(from) {
                let _ = win.maximize();
            }
        }
        "win-restore" => {
            if let Some(win) = app.get_webview_window(from) {
                let _ = win.unmaximize();
                let _ = win.unminimize();
            }
        }
        "win-hide" => {
            if let Some(win) = app.get_webview_window(from) {
                let _ = win.hide();
            }
        }
        "win-show" => {
            if let Some(win) = app.get_webview_window(from) {
                let _ = win.show();
                let _ = win.set_focus();
            }
        }
        "win-reload" => {
            if let Some(win) = app.get_webview_window(from) {
                let _ = win.eval("window.location.reload()");
            }
        }
        "win-show-main" => {
            crate::windows::show_main_window(app);
        }
        "win-restart" | "restart-app" => {
            crate::restart_app(app).await;
        }
        "send-to-main-win" => {
            let event_name = super::str_arg(args, 0);
            let rest = if args.len() > 1 { args[1..].to_vec() } else { vec![] };
            if app.get_webview_window("main").is_some() {
                crate::ipc::emit_to(app, "main", &event_name, rest);
            }
        }
        "set-bar-progress" => {
            let val = args.first().cloned().unwrap_or(Value::Null);
            let mut progress = state.progress.lock().unwrap();
            if val.as_str() == Some("none") {
                progress.0 = -1.0;
            } else if let Some(v) = val.as_f64() {
                progress.0 = v / 100.0;
            }
            let (p, mode) = progress.clone();
            drop(progress);
            apply_progress_bar(app, p, &mode);
        }
        "set-bar-mode" => {
            let mode = super::str_arg(args, 0);
            let mut progress = state.progress.lock().unwrap();
            progress.1 = mode;
            let (p, m) = progress.clone();
            drop(progress);
            apply_progress_bar(app, p, &m);
        }
        "set-bar" => {
            let val = args.first().cloned().unwrap_or(Value::Null);
            let mut progress = state.progress.lock().unwrap();
            if let Some(obj) = val.as_object() {
                let p = obj.get("progress").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let mode = obj.get("mode").and_then(|v| v.as_str()).unwrap_or("normal");
                progress.0 = p / 100.0;
                progress.1 = mode.to_string();
            } else if let Some(s) = val.as_str() {
                match s {
                    "none" => progress.0 = -1.0,
                    "indeterminate" => {
                        progress.0 = 2.0;
                        progress.1 = "indeterminate".into();
                    }
                    "error" => progress.1 = "error".into(),
                    "paused" => progress.1 = "paused".into(),
                    _ => progress.0 = -1.0,
                }
            } else if let Some(v) = val.as_f64() {
                progress.0 = v / 100.0;
            } else {
                progress.0 = -1.0;
            }
            let (p, m) = progress.clone();
            drop(progress);
            apply_progress_bar(app, p, &m);
        }
        "open-dev-tools" => {
            if let Some(win) = app.get_webview_window("main") {
                win.open_devtools();
            }
        }
        "open-login-web" => {
            crate::windows::create_login_window(app, &state);
        }
        "open-setting" => {
            crate::windows::show_main_window(app);
            if app.get_webview_window("main").is_some() {
                crate::ipc::emit_to(app, "main", "openSetting", args.to_vec());
            }
        }
        "open-folder" => {
            let path = super::str_arg(args, 0);
            let target = std::path::Path::new(&path);
            let reveal = if target.is_dir() {
                target.to_path_buf()
            } else {
                target.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| target.to_path_buf())
            };
            let _ = open::that_detached(reveal);
        }
        "open-log-file" => {
            let dir = state.paths.logs_dir.clone();
            let _ = open::that_detached(dir);
            logger::info("renderer", "Opened log directory");
        }
        "renderer-log" => {
            let level = super::str_arg(args, 0);
            let message = super::str_arg(args, 1);
            let rest = args.get(2).cloned().unwrap_or(Value::Null);
            let msg = if rest.as_array().map(|a| !a.is_empty()).unwrap_or(false) {
                format!("{message} {rest}")
            } else {
                message
            };
            match level.as_str() {
                "warn" => logger::warn("renderer", &msg),
                "error" => logger::error("renderer", &msg),
                "debug" => logger::debug("renderer", &msg),
                _ => logger::info("renderer", &msg),
            }
        }
        "reset-setting" => {
            state.store.lock().unwrap().reset(None);
            logger::info("ipc", "Reset setting successfully");
        }
        "set-proxy" => {
            let cfg = args.first().cloned().unwrap_or(Value::Null);
            let protocol = cfg.get("protocol").and_then(|v| v.as_str()).unwrap_or("http");
            let server = cfg.get("server").and_then(|v| v.as_str()).unwrap_or("");
            let port = cfg.get("port").and_then(|v| v.as_u64()).unwrap_or(0);
            let proxy_rules = format!("{protocol}://{server}:{port}");
            state.store_set("proxy", json!(proxy_rules));
            state
                .socket
                .post_internal("/__internal/proxy", json!({ "url": proxy_rules }))
                .await;
            logger::info("ipc", &format!("Set proxy: {proxy_rules}"));
        }
        "remove-proxy" => {
            state.store_set("proxy", json!(""));
            state
                .socket
                .post_internal("/__internal/proxy", json!({ "url": "" }))
                .await;
            logger::info("ipc", "Remove proxy successfully");
        }
        "prevent-sleep" => {
            let val = super::bool_arg(args, 0);
            let was = state.prevent_sleep.swap(val, std::sync::atomic::Ordering::SeqCst);
            if val && !was {
                #[cfg(target_os = "windows")]
                {
                    unsafe {
                        #[link(name = "kernel32")]
                        extern "system" {
                            fn SetThreadExecutionState(flags: u32) -> u32;
                        }
                        SetThreadExecutionState(0x8000_0002 | 0x0000_0001);
                    }
                }
                #[cfg(target_os = "macos")]
                {
                    if let Ok(child) = std::process::Command::new("caffeinate").args(["-d", "-i"]).spawn() {
                        *state.prevent_sleep_child.lock().unwrap() = Some(child);
                    }
                }
                #[cfg(target_os = "linux")]
                {
                    if let Ok(child) = std::process::Command::new("systemd-inhibit")
                        .args(["--what=idle:sleep", "--who=SPlayer", "--why=Playing", "sleep", "infinity"])
                        .spawn()
                    {
                        *state.prevent_sleep_child.lock().unwrap() = Some(child);
                    }
                }
                logger::info("ipc", "System sleep prevention started");
            } else if !val && was {
                #[cfg(target_os = "windows")]
                {
                    unsafe {
                        #[link(name = "kernel32")]
                        extern "system" {
                            fn SetThreadExecutionState(flags: u32) -> u32;
                        }
                        SetThreadExecutionState(0x8000_0000);
                    }
                }
                if let Some(mut child) = state.prevent_sleep_child.lock().unwrap().take() {
                    let _ = child.kill();
                }
                logger::info("ipc", "System sleep prevention stopped");
            }
        }
        "quit-app" => {
            crate::quit_app(app).await;
        }
        _ => {}
    }
}

fn apply_progress_bar(app: &AppHandle, progress: f64, mode: &str) {
    let Some(win) = app.get_webview_window("main") else { return };
    let state = if progress < 0.0 {
        ProgressBarState {
            status: None,
            progress: None,
        }
    } else {
        let status = match mode {
            "paused" => ProgressBarStatus::Paused,
            "error" => ProgressBarStatus::Error,
            "indeterminate" => ProgressBarStatus::Indeterminate,
            _ => ProgressBarStatus::Normal,
        };
        let percent = if mode == "indeterminate" {
            None
        } else {
            Some((progress.clamp(0.0, 1.0) * 100.0).round() as u64)
        };
        ProgressBarState {
            status: Some(status),
            progress: percent,
        }
    };
    let _ = win.set_progress_bar(state);
}
