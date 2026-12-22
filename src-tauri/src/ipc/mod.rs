use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, EventTarget, Manager, WebviewWindow};

use crate::logger;
use crate::AppState;
use std::sync::Arc;

pub mod api;
pub mod cache;
pub mod engine;
pub mod file;
pub mod lyric;
pub mod media;
pub mod mpv;
pub mod protocol;
pub mod shortcut;
pub mod socket;
pub mod store;
pub mod system;
pub mod taskbar;
pub mod update;

pub fn str_arg(args: &[Value], idx: usize) -> String {
    args.get(idx).and_then(|v| v.as_str()).unwrap_or("").to_string()
}
pub fn opt_str_arg(args: &[Value], idx: usize) -> Option<String> {
    args.get(idx).and_then(|v| v.as_str()).map(|s| s.to_string())
}
pub fn f64_arg(args: &[Value], idx: usize) -> f64 {
    args.get(idx).and_then(|v| v.as_f64()).unwrap_or(0.0)
}
pub fn bool_arg(args: &[Value], idx: usize) -> bool {
    args.get(idx).and_then(|v| v.as_bool()).unwrap_or(false)
}

pub fn emit_to(app: &AppHandle, label: &str, channel: &str, args: Vec<Value>) {
    let event = format!("splayer://ipc/{channel}");
    let payload = json!({ "args": args });
    if let Some(win) = app.get_webview_window(label) {
        let _ = win.emit(&event, payload);
    } else {
        let _ = app.emit_to(EventTarget::webview_window(label), &event, payload);
    }
}

pub fn window_exists(app: &AppHandle, label: &str) -> bool {
    app.get_webview_window(label).is_some()
}

#[tauri::command]
pub async fn ipc_invoke(
    window: WebviewWindow,
    channel: String,
    args: Vec<Value>,
) -> Result<Value, String> {
    handle_invoke(window.app_handle(), window.label(), &channel, args).await
}

#[tauri::command]
pub async fn ipc_send(
    window: WebviewWindow,
    channel: String,
    args: Vec<Value>,
) -> Result<(), String> {
    handle_send(window.app_handle(), window.label(), &channel, args).await;
    Ok(())
}

#[tauri::command]
pub async fn win_set_title(window: WebviewWindow, title: String) -> Result<(), String> {
    if window.label() == "login" {
        if let Some(cookie) = extract_music_u_from_title(&title) {
            if let Some(app) = window.app_handle().get_webview_window("main").as_ref() {
                let _ = app;
            }
            crate::ipc::lyric::handle_login_cookie(window.app_handle(), &cookie);
        }
    }
    let _ = window.set_title(&title);
    Ok(())
}

fn extract_music_u_from_title(title: &str) -> Option<String> {
    let marker = "MUSIC_U=";
    if let Some(idx) = title.find(marker) {
        let rest = &title[idx..];
        let end = rest.find(';').unwrap_or(rest.len());
        if end > marker.len() {
            return Some(rest[..end + if rest.as_bytes().get(end) == Some(&b';') { 1 } else { 0 }].to_string());
        }
    }
    None
}

#[tauri::command]
pub async fn start_dragging(window: WebviewWindow) -> Result<(), String> {
    window.start_dragging().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn open_external(url: String) -> Result<(), String> {
    open_url(&url)
}

pub fn open_url(url: &str) -> Result<(), String> {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Ok(());
    }
    let _ = open::that_detached(url);
    Ok(())
}

pub async fn handle_invoke(
    app: &AppHandle,
    from: &str,
    channel: &str,
    args: Vec<Value>,
) -> Result<Value, String> {
    match channel {
        "store-get" | "store-set" | "store-has" | "store-delete" | "store-reset"
        | "store-export" | "store-import" => store::handle_invoke(app, channel, &args).await,
        "win-state" | "set-zoom-factor" | "get-zoom-factor" => {
            crate::windows::handle_invoke(app, from, channel, &args).await
        }
        "file-exists" | "save-file" | "get-default-dir" | "local-music-sync"
        | "get-downloaded-songs" | "get-music-metadata" | "set-music-metadata"
        | "get-music-lyric" | "get-music-cover" | "read-local-lyric" | "delete-file"
        | "choose-image" | "choose-path" | "download-file" | "cancel-download"
        | "check-if-same-path" | "check-if-subfolder" | "analyze-audio"
        | "analyze-audio-head" | "suggest-transition" | "suggest-long-mix" => {
            file::handle_invoke(app, from, channel, &args).await
        }
        "cache-list" | "cache-get" | "cache-put" | "cache-remove" | "cache-clear"
        | "cache-clear-all" | "cache-size" | "music-cache-check" | "music-cache-download" => {
            cache::handle_invoke(app, channel, &args).await
        }
        "desktop-lyric:get-option" | "desktop-lyric:get-bounds" | "desktop-lyric:get-screen-size"
        | "desktop-lyric:get-virtual-screen-bounds" => {
            lyric::handle_invoke(app, from, channel, &args).await
        }
        "mpv-check-installed" | "mpv-start" | "mpv-play" | "mpv-get-audio-devices"
        | "mpv-set-audio-device" | "mpv-get-current-audio-device" => {
            mpv::handle_invoke(app, channel, &args).await
        }
        "socket-start" | "socket-stop" | "socket-status" | "socket-test-port" => {
            socket::handle_invoke(app, channel, &args).await
        }
        "is-shortcut-registered" | "register-all-shortcut" => {
            shortcut::handle_invoke(app, channel, &args).await
        }
        "taskbar:get-option" => taskbar::handle_get_option(app),
        "test-proxy" => system::handle_invoke(app, channel, &args).await,
        "get-all-fonts" => system::handle_invoke(app, channel, &args).await,
        "check-audio-engines" => engine::handle_invoke(channel, &args).await,
        _ => Err(format!("No handler registered for '{channel}'")),
    }
}

pub async fn handle_send(app: &AppHandle, from: &str, channel: &str, args: Vec<Value>) {
    match channel {
        // 窗口与系统
        "win-loaded" | "win-min" | "win-max" | "win-restore" | "win-hide" | "win-show"
        | "win-reload" | "win-restart" | "win-show-main" | "send-to-main-win"
        | "set-bar-progress" | "set-bar-mode" | "set-bar" | "open-dev-tools"
        | "open-login-web" | "open-setting" | "quit-app" | "restart-app" | "open-folder"
        | "open-log-file" | "renderer-log" | "reset-setting" | "set-proxy" | "remove-proxy"
        | "prevent-sleep" => {
            system::handle_send(app, from, channel, &args).await;
        }
        // 桌面歌词
        "desktop-lyric:toggle" | "desktop-lyric:update-data" | "desktop-lyric:set-option"
        | "desktop-lyric:move" | "desktop-lyric:resize" | "desktop-lyric:set-height"
        | "desktop-lyric:toggle-fixed-size" | "desktop-lyric:request-data"
        | "desktop-lyric:close" | "desktop-lyric:toggle-lock" => {
            lyric::handle_send(app, from, channel, &args).await;
        }
        // 播放/歌词/进度广播（歌词窗口 + WebSocket + 托盘）
        "play-status-change" | "play-lyric-change" | "play-song-change" | "set-progress"
        | "play-mode-change" | "like-status-change" => {
            let app_for_socket = app.clone();
            let ch = channel.to_string();
            let args_for_socket = args.clone();
            let app2 = app.clone();
            let ch2 = channel.to_string();
            let args2 = args.clone();
            lyric::handle_send(&app2, from, &ch2, &args2).await;
            taskbar::handle_broadcast(app, channel, &args);
            // 转发 WebSocket 广播（异步）
            tauri::async_runtime::spawn(async move {
                let state = app_for_socket.state::<Arc<AppState>>();
                if ch == "play-status-change"
                    || ch == "play-lyric-change"
                    || ch == "play-song-change"
                    || ch == "set-progress"
                {
                    if let Some(message) =
                        splayer_server::socket::build_broadcast_message(&ch, &args_for_socket)
                    {
                        state.server.socket.broadcast_text(&message.to_string());
                    }
                }
            });
        }
        // 媒体集成
        "media-update-metadata" | "media-update-play-state" | "media-update-playback-rate"
        | "media-update-volume" | "media-update-timeline" | "media-update-play-mode"
        | "discord-enable" | "discord-disable" | "discord-update-config" => {
            media::handle_send(app, channel, &args);
        }
        // MPV
        "mpv-stop" | "mpv-pause" | "mpv-resume" | "mpv-seek" | "mpv-set-volume"
        | "mpv-set-rate" => {
            mpv::handle_send(app, channel, &args);
        }
        // 任务栏 / macOS 状态栏歌词
        "taskbar:set-option" | "taskbar:set-visible" | "taskbar:sync-state"
        | "taskbar:sync-tick" | "taskbar:request-data" | "macos-lyric:toggle" => {
            taskbar::handle_send(app, channel, &args).await;
        }
        // 更新
        "check-update" | "start-download-update" | "install-update" => {
            update::handle_send(app, channel, &args).await;
        }
        // 快捷键
        "unregister-all-shortcut" => shortcut::handle_send(app, channel, &args),
        // 协议
        "register-protocol" | "unregister-protocol" => protocol::handle_send(app, channel, &args),
        "return-track-info" => {
            if let Some(value) = args.first().cloned() {
                crate::bridge::complete_track_info(app, value);
            }
        }
        "win-state-change" | "desktop-lyric:update-option"
        | "close-player" | "openSetting" | "lyricsScroll" => {}
        other => {
            logger::debug("ipc", &format!("unhandled ipc send: {other}"));
        }
    }
}
