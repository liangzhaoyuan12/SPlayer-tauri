use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, LogicalPosition, LogicalSize, Manager, Size, WebviewWindow};

use crate::ipc::emit_to;
use crate::AppState;

/// 当前是否运行在原生 Wayland 后端（而非 X11 / XWayland）
pub fn is_native_wayland() -> bool {
    #[cfg(target_os = "linux")]
    {
        // GTK 初始化后直接询问 GDK 实际使用的后端，避免环境变量与实际后端不一致
        if gtk::is_initialized_main_thread() {
            if let Some(display) = gtk::gdk::Display::default() {
                use gtk::prelude::*;
                return display.backend().is_wayland();
            }
        }
        let has_wayland = std::env::var_os("WAYLAND_DISPLAY")
            .map(|v| !v.is_empty())
            .unwrap_or(false);
        match std::env::var("GDK_BACKEND") {
            Ok(v) if !v.trim().is_empty() => {
                for backend in v.split(',') {
                    match backend.trim().to_ascii_lowercase().as_str() {
                        "x11" => return false,
                        "wayland" => return has_wayland,
                        "*" => break,
                        _ => {}
                    }
                }
                has_wayland
            }
            // 未显式指定 GDK_BACKEND 时 GTK 默认优先 Wayland
            _ => has_wayland,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// 光标位置查询是否可靠：tao 在 Wayland 后端下恒定返回 (0,0)，不能用于命中判断
fn can_poll_cursor() -> bool {
    #[cfg(target_os = "linux")]
    {
        !is_native_wayland()
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

/// 当前光标是否位于歌词窗口的物理矩形内
fn cursor_inside_window(win: &WebviewWindow) -> Option<bool> {
    let cursor = win.cursor_position().ok()?;
    let pos = win.outer_position().ok()?;
    let size = win.outer_size().ok()?;
    let left = pos.x as f64;
    let top = pos.y as f64;
    let right = left + size.width as f64;
    let bottom = top + size.height as f64;
    Some(cursor.x >= left && cursor.x < right && cursor.y >= top && cursor.y < bottom)
}

/// 计算并应用点击穿透状态：
/// - 未锁定时始终可交互；
/// - 锁定且光标在窗口外时点击穿透；
/// - 锁定但光标进入窗口区域时恢复可交互，使用户能悬停并点击解锁按钮。
fn desired_cursor_ignore(win: &WebviewWindow, locked: bool) -> bool {
    if !locked || !can_poll_cursor() {
        return false;
    }
    // 仅在确认光标已离开窗口时才开启点击穿透；查询失败时保持可交互，
    // 避免窗口进入无法悬停/解锁的死锁状态
    cursor_inside_window(win).map(|inside| !inside).unwrap_or(false)
}

fn apply_cursor_ignore(win: &WebviewWindow, locked: bool) {
    let ignore = desired_cursor_ignore(win, locked);
    let _ = win.set_ignore_cursor_events(ignore);
    crate::windows::ensure_lyric_topmost(win);
}

/// 启动桌面歌词光标监听线程：
/// 在锁定状态下根据光标位置动态切换点击穿透，并定期重新声明窗口置顶，
/// 解决 Tauri 下 set_ignore_cursor_events 无法转发鼠标移动事件、导致锁定后
/// 解锁按钮永远无法悬停/点击，以及窗口偶发丢失置顶的问题。
pub fn start_lyric_cursor_watch(app: &AppHandle, state: &Arc<AppState>) {
    let generation = {
        let mut ls = state.lyric_state.lock().unwrap();
        ls.cursor_watch_gen = ls.cursor_watch_gen.wrapping_add(1);
        ls.cursor_watch_gen
    };
    let app_handle = app.clone();
    std::thread::spawn(move || {
        let mut last_ignore: Option<bool> = None;
        let mut last_topmost = Instant::now();
        loop {
            std::thread::sleep(Duration::from_millis(30));
            let state = app_handle.state::<Arc<AppState>>();
            if state.lyric_state.lock().unwrap().cursor_watch_gen != generation {
                break;
            }
            let Some(win) = app_handle.get_webview_window("lyric") else { break };
            let locked = state.lyric_state.lock().unwrap().is_locked;
            let ignore = desired_cursor_ignore(&win, locked);
            if last_ignore != Some(ignore) {
                let _ = win.set_ignore_cursor_events(ignore);
                last_ignore = Some(ignore);
                crate::windows::ensure_lyric_topmost(&win);
            }
            // 仅 Windows 需要定期重布置顶（扩展样式被重写后 topmost 可能丢失）；
            // Linux/macOS 由窗口管理器维护置顶状态，且 Linux 下用户可通过系统窗口菜单
            // （xdg_toplevel.show_window_menu / _GTK_SHOW_WINDOW_MENU）自行取消或开启置顶，
            // 定期重设会覆盖用户的选择。
            if cfg!(windows) && last_topmost.elapsed() >= Duration::from_secs(1) {
                crate::windows::ensure_lyric_topmost(&win);
                last_topmost = Instant::now();
            }
        }
    });
}

/// 更新桌面歌词锁定状态（按钮、托盘菜单、设置项共用的唯一入口）
pub fn set_lyric_lock(app: &AppHandle, state: &Arc<AppState>, lock: bool) {
    state.lyric_state.lock().unwrap().is_locked = lock;
    state.tray.lock().unwrap().desktop_lyric_lock = lock;
    crate::services::tray::refresh_tray(app);
    state.store_set("lyric.config.isLock", json!(lock));
    let config = state.store_get("lyric.config").unwrap_or_else(|| json!({}));
    if let Some(win) = app.get_webview_window("lyric") {
        let _ = win.emit(
            "splayer://ipc/desktop-lyric:update-option",
            json!({"args": [config.clone()]}),
        );
        apply_cursor_ignore(&win, lock);
    }
    if app.get_webview_window("main").is_some() {
        emit_to(app, "main", "desktop-lyric:update-option", vec![config]);
    }
}

pub fn handle_login_cookie(app: &AppHandle, cookie: &str) {
    emit_to(app, "main", "send-cookies", vec![json!(cookie)]);
}

pub async fn handle_invoke(
    app: &AppHandle,
    _from: &str,
    channel: &str,
    _args: &[Value],
) -> Result<Value, String> {
    let state = app.state::<Arc<AppState>>();
    match channel {
        "desktop-lyric:get-option" => {
            let config = state.store_get("lyric.config").unwrap_or_else(|| json!({}));
            if let Some(win) = app.get_webview_window("lyric") {
                let _ = win.emit("splayer://ipc/desktop-lyric:update-option", json!({"args": [config.clone()]}));
            }
            Ok(config)
        }
        "desktop-lyric:get-platform" => {
            let layer_shell = state.lyric_state.lock().unwrap().layer_shell;
            Ok(json!({
                "wayland": is_native_wayland(),
                "layerShell": layer_shell,
            }))
        }
        "desktop-lyric:get-bounds" => {
            let Some(win) = app.get_webview_window("lyric") else { return Ok(json!({})) };
            // layer-shell 窗口由合成器按锚点与边距定位，outer_position 在 Wayland 下不可靠，
            // 直接返回应用内部保存的逻辑位置（与桌面歌词拖动坐标体系一致）。
            if state.lyric_state.lock().unwrap().layer_shell {
                let cfg = state.store_get("lyric").unwrap_or_else(|| json!({}));
                let x = cfg.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let y = cfg.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let width = cfg.get("width").and_then(|v| v.as_f64()).unwrap_or(800.0);
                let height = cfg.get("height").and_then(|v| v.as_f64()).unwrap_or(136.0);
                return Ok(json!({
                    "x": x,
                    "y": y,
                    "width": width,
                    "height": height
                }));
            }
            let scale = win.scale_factor().unwrap_or(1.0);
            let pos = win.outer_position().ok();
            let size = win.inner_size().ok();
            match (pos, size) {
                (Some(pos), Some(size)) => Ok(json!({
                    "x": pos.x as f64 / scale,
                    "y": pos.y as f64 / scale,
                    "width": size.width as f64 / scale,
                    "height": size.height as f64 / scale
                })),
                _ => Ok(json!({})),
            }
        }
        "desktop-lyric:get-screen-size" => {
            let monitor = if let Some(win) = app.get_webview_window("main") {
                win.primary_monitor().ok().flatten()
            } else {
                None
            };
            if let Some(m) = monitor {
                let scale = m.scale_factor();
                let area = m.work_area();
                Ok(json!({
                    "width": area.size.width as f64 / scale,
                    "height": area.size.height as f64 / scale
                }))
            } else {
                Ok(json!({"width": 1920, "height": 1080}))
            }
        }
        "desktop-lyric:get-virtual-screen-bounds" => {
            let monitors = app
                .get_webview_window("main")
                .and_then(|w| w.available_monitors().ok())
                .unwrap_or_default();
            if monitors.is_empty() {
                return Ok(json!({"minX": 0, "minY": 0, "maxX": 1920, "maxY": 1080}));
            }
            let mut min_x = f64::MAX;
            let mut min_y = f64::MAX;
            let mut max_x = f64::MIN;
            let mut max_y = f64::MIN;
            for m in monitors {
                let scale = m.scale_factor();
                let area = m.work_area();
                let x = area.position.x as f64 / scale;
                let y = area.position.y as f64 / scale;
                let w = area.size.width as f64 / scale;
                let h = area.size.height as f64 / scale;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x + w);
                max_y = max_y.max(y + h);
            }
            Ok(json!({"minX": min_x, "minY": min_y, "maxX": max_x, "maxY": max_y}))
        }
        _ => Err(format!("Unknown lyric invoke {channel}")),
    }
}

pub async fn handle_send(app: &AppHandle, _from: &str, channel: &str, args: &[Value]) {
    let state = app.state::<Arc<AppState>>();
    match channel {
        "desktop-lyric:toggle" => {
            let val = super::bool_arg(args, 0);
            let _guard = state.lyric_window_lock.lock().unwrap();
            state.tray.lock().unwrap().desktop_lyric_show = val;
            crate::services::tray::refresh_tray(app);
            if val {
                let existing = app.get_webview_window("lyric");
                let mut created = false;
                let lyric_win = if existing.is_none() {
                    created = true;
                    crate::windows::create_lyric_window(app, &state)
                } else {
                    existing
                };
                if let Some(win) = lyric_win {
                    crate::windows::ensure_lyric_topmost(&win);
                    if created {
                        start_lyric_cursor_watch(app, &state);
                        let is_locked = state.lyric_state.lock().unwrap().is_locked;
                        apply_cursor_ignore(&win, is_locked);
                    }
                }
            } else if let Some(win) = app.get_webview_window("lyric") {
                let _ = win.close();
            }
        }
        "desktop-lyric:update-data" => {
            if let Some(win) = app.get_webview_window("lyric") {
                let data = args.first().cloned().unwrap_or(Value::Null);
                let _ = win.emit("splayer://ipc/desktop-lyric:update-data", json!({"args": [data]}));
            }
        }
        "desktop-lyric:set-option" => {
            let option = args.first().cloned().unwrap_or(Value::Null);
            let callback = args.get(1).and_then(|v| v.as_bool()).unwrap_or(false);
            if option.is_null() {
                return;
            }
            let prev = state.store_get("lyric.config").unwrap_or_else(|| json!({}));
            let mut new_option = option.clone();
            if let (Some(prev_obj), Some(new_obj)) = (prev.as_object(), option.as_object()) {
                let mut merged = prev_obj.clone();
                for (k, v) in new_obj {
                    merged.insert(k.clone(), v.clone());
                }
                new_option = Value::Object(merged);
            }
            state.store_set("lyric.config", new_option.clone());
            // 如果配置中的锁定状态发生变化，同步后端状态与点击穿透
            if let Some(lock) = new_option.get("isLock").and_then(|v| v.as_bool()) {
                let locked = state.lyric_state.lock().unwrap().is_locked;
                if locked != lock {
                    state.lyric_state.lock().unwrap().is_locked = lock;
                    state.tray.lock().unwrap().desktop_lyric_lock = lock;
                    crate::services::tray::refresh_tray(app);
                    if let Some(win) = app.get_webview_window("lyric") {
                        apply_cursor_ignore(&win, lock);
                    }
                }
            }
            if callback {
                if let Some(win) = app.get_webview_window("lyric") {
                    let _ = win.emit(
                        "splayer://ipc/desktop-lyric:update-option",
                        json!({"args": [new_option.clone()]}),
                    );
                }
            }
            if app.get_webview_window("main").is_some() {
                emit_to(app, "main", "desktop-lyric:update-option", vec![new_option]);
            }
        }
        "play-status-change" => {
            let status = args.first().cloned().unwrap_or(Value::Null);
            {
                let mut tray = state.tray.lock().unwrap();
                tray.play_state = if status.as_bool().unwrap_or(false) { "play".into() } else { "pause".into() };
                let mut cur = state.current_play_state.lock().unwrap();
                *cur = status.as_bool().unwrap_or(false);
            }
            if let Some(win) = app.get_webview_window("lyric") {
                let _ = win.emit(
                    "splayer://ipc/desktop-lyric:update-data",
                    json!({"args": [{"playStatus": status}]}),
                );
            }
            crate::services::tray::refresh_tray(app);
        }
        "play-lyric-change" => {
            let lyric_data = args.first().cloned().unwrap_or(Value::Null);
            if lyric_data.is_null() {
                return;
            }
            if let Some(win) = app.get_webview_window("lyric") {
                let _ = win.emit(
                    "splayer://ipc/desktop-lyric:update-data",
                    json!({"args": [lyric_data]}),
                );
            }
        }
        "desktop-lyric:move" => {
            let x = super::f64_arg(args, 0);
            let y = super::f64_arg(args, 1);
            let width = super::f64_arg(args, 2);
            let height = super::f64_arg(args, 3);
            let layer_shell = state.lyric_state.lock().unwrap().layer_shell;
            if let Some(win) = app.get_webview_window("lyric") {
                if layer_shell {
                    // layer-shell 不支持客户端 set_position，通过更新锚点边距移动
                    #[cfg(target_os = "linux")]
                    crate::windows::lyric_layer_shell::update_position(app, x, y, width, height);
                } else {
                    let _ = win.set_position(LogicalPosition::new(x, y));
                }
                let _ = win.set_size(Size::Logical(LogicalSize::new(width, height)));
            }
            let mut store = state.store.lock().unwrap();
            store.set("lyric.x", json!(x));
            store.set("lyric.y", json!(y));
            store.set("lyric.width", json!(width));
            store.set("lyric.height", json!(height));
        }
        "desktop-lyric:resize" => {
            let width = super::f64_arg(args, 0);
            let height = super::f64_arg(args, 1);
            if let Some(win) = app.get_webview_window("lyric") {
                let _ = win.set_size(Size::Logical(LogicalSize::new(width, height)));
            }
            state.store_set("lyric.width", json!(width));
            state.store_set("lyric.height", json!(height));
        }
        "desktop-lyric:set-height" => {
            let height = super::f64_arg(args, 0);
            if let Some(win) = app.get_webview_window("lyric") {
                if let Ok(size) = win.inner_size() {
                    let scale = win.scale_factor().unwrap_or(1.0);
                    let width = size.width as f64 / scale;
                    let _ = win.set_size(Size::Logical(LogicalSize::new(width, height)));
                }
            }
            state.store_set("lyric.height", json!(height));
        }
        "desktop-lyric:toggle-fixed-size" => {
            let options = args.first().cloned().unwrap_or(Value::Null);
            let width = options.get("width").and_then(|v| v.as_f64()).unwrap_or(800.0);
            let height = options.get("height").and_then(|v| v.as_f64()).unwrap_or(180.0);
            let fixed = options.get("fixed").and_then(|v| v.as_bool()).unwrap_or(false);
            if let Some(win) = app.get_webview_window("lyric") {
                if fixed {
                    let _ = win.set_max_size(Some(Size::Logical(LogicalSize::new(width, height))));
                } else {
                    let _ = win.set_max_size(Some(Size::Logical(LogicalSize::new(1400.0, 360.0))));
                }
            }
        }
        "desktop-lyric:request-data" => {
            if app.get_webview_window("lyric").is_some() && app.get_webview_window("main").is_some() {
                emit_to(app, "main", "desktop-lyric:request-data", vec![]);
            }
        }
        "desktop-lyric:start-drag" => {
            // 原生 Wayland 不允许客户端直接设置窗口坐标，
            // 交给合成器执行交互式移动（xdg_toplevel.move）
            if let Some(win) = app.get_webview_window("lyric") {
                let _ = win.start_dragging();
            }
        }
        "desktop-lyric:close" => {
            if let Some(win) = app.get_webview_window("lyric") {
                let _ = win.close();
            }
        }
        "desktop-lyric:toggle-lock" => {
            let options = args.first().cloned().unwrap_or(Value::Null);
            let lock = options.get("lock").and_then(|v| v.as_bool()).unwrap_or(false);
            let temp = options.get("temp").and_then(|v| v.as_bool()).unwrap_or(false);
            // 临时解锁已不再需要：锁定态的点击穿透由光标监听线程动态处理，
            // 避免前后端状态不一致与鼠标事件丢失。
            if temp {
                return;
            }
            set_lyric_lock(app, &state, lock);
        }
        _ => {}
    }
}
