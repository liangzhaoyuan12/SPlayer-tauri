use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tauri::{
    webview::PageLoadEvent, AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

use crate::ipc::emit_to;
use crate::logger;
use crate::store::Store;
use crate::AppState;

pub mod taskbar_lyric;
pub mod window_menu;
#[cfg(target_os = "linux")]
pub mod lyric_layer_shell;

/// 强制将桌面歌词窗口重新置顶。
/// 说明：Tauri/tao 的 `set_always_on_top(true)` 在标志位已为 true 时是空操作，
/// 而 `set_ignore_cursor_events` 等操作会重写窗口扩展样式，可能使窗口丢失 topmost，
/// 因此这里在 Windows 上仍调用内置 always_on_top，并直接用 SetWindowPos(HWND_TOPMOST) 兜底重布置顶。
/// Linux 原生 Wayland 不支持客户端置顶（layer-shell 已通过 Overlay 层保证置顶，普通 xdg_toplevel 则按降级方案显示），
/// 因此原生 Wayland 下跳过无效调用。
pub fn ensure_lyric_topmost(win: &WebviewWindow) {
    // 原生 Wayland 协议不支持客户端置顶，调用 GTK set_keep_above 为空操作，
    // 直接跳过以避免无意义调用与告警刷屏
    #[cfg(target_os = "linux")]
    if crate::ipc::lyric::is_native_wayland() {
        return;
    }
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, HWND_TOPMOST, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        };
        let _ = win.set_always_on_top(true);
        if let Ok(hwnd) = win.hwnd() {
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                );
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = win.set_always_on_top(true);
    }
}

pub fn create_main_window(app: &AppHandle, state: &Arc<AppState>) -> Option<WebviewWindow> {
    let store = state.store.lock().unwrap();
    let win_cfg = store.get("window").unwrap_or_else(|| json!({}));
    let width = win_cfg.get("width").and_then(|v| v.as_f64()).unwrap_or(1280.0);
    let height = win_cfg.get("height").and_then(|v| v.as_f64()).unwrap_or(800.0);
    let borderless = win_cfg
        .get("useBorderless")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let maximized = win_cfg.get("maximized").and_then(|v| v.as_bool()).unwrap_or(false);
    let zoom = win_cfg.get("zoomFactor").and_then(|v| v.as_f64());
    drop(store);
    let builder = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("SPlayer")
        .inner_size(width, height)
        .min_inner_size(800.0, 600.0)
        .decorations(!borderless)
        .visible(false)
        .resizable(true)
        .on_navigation(move |url| {
            let host = url.host_str().unwrap_or_default();
            if url.scheme() == "about"
                || url.scheme() == "tauri"
                || host == "tauri.localhost"
                || (cfg!(debug_assertions)
                    && (url.scheme() == "http" || url.scheme() == "https")
                    && host == "localhost")
            {
                return true;
            }
            if url.scheme() == "http" || url.scheme() == "https" {
                let _ = open::that_detached(url.as_str());
            }
            false
        })
        .on_new_window(|url, _| {
            if url.scheme() == "http" || url.scheme() == "https" {
                let _ = open::that_detached(url.as_str());
            }
            tauri::webview::NewWindowResponse::Deny
        })
        .on_page_load(|window, payload| {
            if payload.event() == PageLoadEvent::Finished {
                let _ = window.show();
            }
        });
    match builder.build() {
        Ok(win) => {
            if maximized {
                let _ = win.maximize();
            }
            if let Some(z) = zoom {
                let _ = win.set_zoom(z);
            }
            let app_for_event = app.clone();
            win.on_window_event(move |event| {
                let app = app_for_event.clone();
                let state = app.state::<Arc<AppState>>();
                match event {
                    tauri::WindowEvent::CloseRequested { api, .. } => {
                        if !state.is_quitting() {
                            api.prevent_close();
                            if let Some(w) = app.get_webview_window("main") {
                                let _ = w.hide();
                            }
                        }
                    }
                    tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Moved(_) => {
                        if let Some(w) = app.get_webview_window("main") {
                            save_main_bounds(&state, &w);
                        }
                    }
                    tauri::WindowEvent::Focused(true) => {
                        if let Some(w) = app.get_webview_window("main") {
                            save_main_bounds(&state, &w);
                        }
                    }
                    _ => {}
                }
            });
            let app_mon = app.clone();
            std::thread::spawn(move || {
                let mut last_max = false;
                loop {
                    std::thread::sleep(Duration::from_millis(150));
                    let Some(w) = app_mon.get_webview_window("main") else { break };
                    let maximized = w.is_maximized().unwrap_or(false);
                    if maximized != last_max {
                        last_max = maximized;
                        let state = app_mon.state::<Arc<AppState>>();
                        save_main_bounds(&state, &w);
                        emit_to(&app_mon, "main", "win-state-change", vec![json!(maximized)]);
                    }
                }
            });
            Some(win)
        }
        Err(e) => {
            logger::error("windows", &format!("Failed to create main window: {e}"));
            None
        }
    }
}

fn save_main_bounds(state: &AppState, win: &WebviewWindow) {
    if win.is_fullscreen().unwrap_or(false) {
        return;
    }
    let Ok(scale) = win.scale_factor() else { return };
    let (x, y) = match win.outer_position() {
        Ok(pos) => (pos.x as f64 / scale, pos.y as f64 / scale),
        Err(_) => return,
    };
    let (w, h) = match win.inner_size() {
        Ok(size) => (size.width as f64 / scale, size.height as f64 / scale),
        Err(_) => return,
    };
    let maximized = win.is_maximized().unwrap_or(false);
    let mut store = state.store.lock().unwrap();
    let mut current = store.get("window").unwrap_or_else(|| json!({}));
    if let Some(obj) = current.as_object_mut() {
        obj.insert("x".into(), json!(x));
        obj.insert("y".into(), json!(y));
        obj.insert("width".into(), json!(w));
        obj.insert("height".into(), json!(h));
        obj.insert("maximized".into(), json!(maximized));
    }
    store.set("window", current);
}

pub fn create_lyric_window(app: &AppHandle, state: &Arc<AppState>) -> Option<WebviewWindow> {
    let store = state.store.lock().unwrap();
    let cfg = store.get("lyric").unwrap_or_else(|| json!({}));
    let width = cfg.get("width").and_then(|v| v.as_f64()).unwrap_or(800.0);
    let height = cfg.get("height").and_then(|v| v.as_f64()).unwrap_or(136.0);
    let x = cfg.get("x").and_then(|v| v.as_f64());
    let y = cfg.get("y").and_then(|v| v.as_f64());
    drop(store);
    // 原生 Wayland 下客户端置顶无效：若合成器支持 layer-shell 则后续切换到 Overlay 层 surface，
    // 否则按方案降级为普通 xdg_toplevel 窗口，不请求 always_on_top。
    let native_wayland = crate::ipc::lyric::is_native_wayland();
    let mut builder = WebviewWindowBuilder::new(
        app,
        "lyric",
        WebviewUrl::App("index.html?win=desktop-lyric#/desktop-lyric".into()),
    )
        .title("SPlayer - 桌面歌词")
        .inner_size(width, height)
        .min_inner_size(640.0, 140.0)
        .max_inner_size(1400.0, 360.0)
        .transparent(true)
        .shadow(false)
        .decorations(false)
        .always_on_top(!native_wayland)
        .skip_taskbar(true)
        .resizable(true)
        .minimizable(false)
        .maximizable(false)
        .visible(false);
    if let (Some(x), Some(y)) = (x, y) {
        builder = builder.position(x, y);
    } else {
        builder = builder.center();
    }
    let builder = builder.on_page_load(|window, payload| {
        if payload.event() == PageLoadEvent::Finished {
            let _ = window.set_title("SPlayer - 桌面歌词");
            let _ = window.set_zoom(1.0);
            let _ = window.show();
            ensure_lyric_topmost(&window);
        }
    });
    match builder.build() {
        Ok(win) => {
            #[cfg(target_os = "linux")]
            {
                let enabled = crate::windows::lyric_layer_shell::init_for_lyric_window(
                    &win, x, y, width, height,
                );
                state.lyric_state.lock().unwrap().layer_shell = enabled;
                if native_wayland && !enabled {
                    logger::info(
                        "windows",
                        "合成器不支持 zwlr_layer_shell_v1，桌面歌词降级为普通 xdg_toplevel 窗口（不置顶，使用 start_dragging 原生拖动）",
                    );
                }
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (native_wayland, x, y);
            }
            let app_handle = app.clone();
            win.on_window_event(move |event| {
                let app = app_handle.clone();
                let state = app.state::<Arc<AppState>>();
                match event {
                    tauri::WindowEvent::CloseRequested { .. } => {}
                    tauri::WindowEvent::Destroyed => {
                        {
                            let mut ls = state.lyric_state.lock().unwrap();
                            ls.cursor_watch_gen = ls.cursor_watch_gen.wrapping_add(1);
                            ls.layer_shell = false;
                        }
                        #[cfg(target_os = "linux")]
                        crate::windows::lyric_layer_shell::reset_state();
                        {
                            let mut tray = state.tray.lock().unwrap();
                            tray.desktop_lyric_show = false;
                        }
                        crate::services::tray::refresh_tray(&app);
                        emit_to(&app, "main", "desktop-lyric:close", vec![]);
                    }
                    tauri::WindowEvent::Resized(size) => {
                        let scale = app
                            .get_webview_window("lyric")
                            .and_then(|w| w.scale_factor().ok())
                            .unwrap_or(1.0);
                        let w = size.width as f64 / scale;
                        let h = size.height as f64 / scale;
                        let mut store = state.store.lock().unwrap();
                        let mut lyric = store.get("lyric").unwrap_or_else(|| json!({}));
                        if let Some(obj) = lyric.as_object_mut() {
                            obj.insert("width".into(), json!(w));
                            obj.insert("height".into(), json!(h));
                        }
                        store.set("lyric", lyric);
                    }
                    _ => {}
                }
            });
            Some(win)
        }
        Err(e) => {
            logger::error("windows", &format!("Failed to create lyric window: {e}"));
            None
        }
    }
}

pub fn create_login_window(app: &AppHandle, state: &Arc<AppState>) -> Option<WebviewWindow> {
    let login_data_dir = state.paths.user_data_dir.join("login-webview");
    let _ = std::fs::remove_dir_all(&login_data_dir);
    let _ = std::fs::create_dir_all(&login_data_dir);
    let url = tauri::Url::parse("https://music.163.com/#/login/").ok()?;
    let builder = WebviewWindowBuilder::new(app, "login", WebviewUrl::External(url))
        .title("登录网易云音乐（ 若遇到无响应请关闭后重试 ）")
        .inner_size(1280.0, 800.0)
        .decorations(true)
        .center()
        .visible(false)
        .data_directory(login_data_dir);
    let builder = builder.on_page_load(|window, payload| {
        if payload.event() == PageLoadEvent::Finished {
            let _ = window.show();
        }
    });
    let win = match builder.build() {
        Ok(w) => w,
        Err(e) => {
            logger::error("windows", &format!("Failed to create login window: {e}"));
            return None;
        }
    };
    let app_handle = app.clone();
    win.on_window_event(move |event| {
        if let tauri::WindowEvent::Destroyed = event {
            let state = app_handle.state::<Arc<AppState>>();
            let mut task = state.login_task.lock().unwrap();
            if let Some(handle) = task.take() {
                handle.abort();
            }
        }
    });
    let app_poll = app.clone();
    let handle = tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let Some(login_win) = app_poll.get_webview_window("login") else { break };
            let _ = login_win.set_title("登录网易云音乐（ 若遇到无响应请关闭后重试 ）");
            if let Ok(cookies) = login_win.cookies() {
                if let Some(cookie) = cookies.iter().find(|c| c.name() == "MUSIC_U") {
                    let value = format!("MUSIC_U={};", cookie.value());
                    emit_to(&app_poll, "main", "send-cookies", vec![json!(value)]);
                    let _ = login_win.destroy();
                    break;
                }
            }
        }
    });
    *state.login_task.lock().unwrap() = Some(handle);
    Some(win)
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
        emit_to(app, "main", "lyricsScroll", vec![]);
    }
}

pub fn handle_win_loaded(app: &AppHandle, state: &Arc<AppState>) {
    let Some(main_win) = app.get_webview_window("main") else { return };
    let _ = main_win.show();
    let _ = main_win.set_focus();
    emit_to(app, "main", "lyricsScroll", vec![]);
    if state.first_launch.swap(false, Ordering::SeqCst) {
        let app_handle = app.clone();
        let _ = main_win.set_always_on_top(true);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            if let Some(w) = app_handle.get_webview_window("main") {
                let _ = w.set_always_on_top(false);
                let _ = w.set_focus();
            }
        });
    }
    crate::services::taskbar::init_thumbar(app);
    if !state.protocol_processed.swap(true, Ordering::SeqCst) {
        crate::services::taskbar::process_protocol_from_args(app, &std::env::args().collect::<Vec<_>>());
    }
}

pub async fn handle_invoke(
    app: &AppHandle,
    from: &str,
    channel: &str,
    args: &[Value],
) -> Result<Value, String> {
    match channel {
        "win-state" => {
            let maximized = app
                .get_webview_window("main")
                .and_then(|w| w.is_maximized().ok())
                .unwrap_or(false);
            Ok(json!(maximized))
        }
        "set-zoom-factor" => {
            let factor = crate::ipc::f64_arg(args, 0);
            let Some(win) = app.get_webview_window(from) else { return Ok(Value::Null) };
            let safe = factor.clamp(0.5, 2.0);
            let _ = win.set_zoom(safe);
            let state = app.state::<Arc<AppState>>();
            let mut store = state.store.lock().unwrap();
            let mut cfg = store.get("window").unwrap_or_else(|| json!({}));
            if let Some(obj) = cfg.as_object_mut() {
                obj.insert("zoomFactor".into(), json!(safe));
            }
            store.set("window", cfg);
            Ok(json!(true))
        }
        "get-zoom-factor" => {
            let state = app.state::<Arc<AppState>>();
            let zoom = state
                .store_get("window.zoomFactor")
                .and_then(|v| v.as_f64())
                .unwrap_or(1.0);
            let _ = (from, args);
            Ok(json!(zoom))
        }
        _ => Err(format!("Unknown window invoke {channel}")),
    }
}

#[allow(dead_code)]
fn read_window_config(store: &Store) -> Value {
    store.get("window").unwrap_or_else(|| json!({}))
}
