use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

use crate::logger;
use crate::services::tray;
use crate::AppState;

pub fn init_thumbar(app: &AppHandle) {
    if cfg!(target_os = "windows") {
        logger::info("thumbar", "ThumbarButtons Startup");
        // Windows 缩略图工具栏通过原生 Win32 ITaskbarList3 实现；
        // 在非 Windows 上不执行任何操作，点击事件协议保持一致。
    } else {
        let _ = app;
    }
}

pub fn process_protocol_from_args(app: &AppHandle, args: &[String]) {
    for (i, arg) in args.iter().enumerate() {
        if i == 0 && !arg.contains("orpheus://") {
            continue;
        }
        if arg.starts_with("orpheus://") {
            emit_protocol_url(app, arg);
            return;
        }
    }
}

pub fn emit_protocol_url(app: &AppHandle, url: &str) {
    if app.get_webview_window("main").is_some() {
        crate::ipc::emit_to(app, "main", "protocol-url", vec![json!(url)]);
    }
}

pub fn handle_protocol_args(app: &AppHandle, argv: &[String]) -> bool {
    for arg in argv {
        if arg.starts_with("orpheus://") {
            emit_protocol_url(app, arg);
            return true;
        }
    }
    false
}

pub fn handle_get_option(app: &AppHandle) -> Result<Value, String> {
    let state = app.state::<Arc<AppState>>();
    Ok(state.store_get("taskbarLyric").unwrap_or_else(|| json!({})))
}

pub async fn handle_send(app: &AppHandle, channel: &str, args: &[Value]) {
    let state = app.state::<Arc<AppState>>();
    match channel {
        "taskbar:set-option" => {
            let option = args.first().cloned().unwrap_or(Value::Null);
            let push = args.get(1).and_then(|v| v.as_bool()).unwrap_or(true);
            if let Some(obj) = option.as_object() {
                let allow = [
                    "position",
                    "autoMaxWidth",
                    "maxWidth",
                    "colorMode",
                    "doubleLine",
                    "showTranslation",
                    "showCover",
                    "wordByWord",
                    "fontSize",
                    "fontFamily",
                ];
                let mut layout_affected = false;
                let mut config = state.store_get("taskbarLyric").unwrap_or_else(|| json!({}));
                for (k, v) in obj {
                    if !allow.contains(&k.as_str()) {
                        continue;
                    }
                    state.store_set(&format!("taskbarLyric.{k}"), v.clone());
                    if let Some(cfg_obj) = config.as_object_mut() {
                        cfg_obj.insert(k.clone(), v.clone());
                    }
                    if k == "position" || k == "autoMaxWidth" || k == "maxWidth" {
                        layout_affected = true;
                    }
                }
                if push {
                    if let Some(win) = app.get_webview_window("taskbar-lyric") {
                        let _ = win.emit(
                            "splayer://ipc/taskbarLyric:configChange",
                            json!({"args": [config.clone()]}),
                        );
                    }
                }
                if layout_affected {
                    apply_taskbar_lyric_layout(app, &state);
                }
            }
        }
        "taskbar:set-visible" => {
            let visible = crate::ipc::bool_arg(args, 0);
            set_taskbar_lyric_visible(app, &state, visible);
        }
        "taskbar:sync-state" => {
            if cfg!(target_os = "macos") {
                let payload = args.first().cloned().unwrap_or(Value::Null);
                handle_mac_sync_state(app, &state, payload);
            } else if let Some(win) = app.get_webview_window("taskbar-lyric") {
                let _ = win.emit("splayer://ipc/taskbar:sync-state", json!({"args": args.to_vec()}));
            }
        }
        "taskbar:sync-tick" => {
            if cfg!(target_os = "macos") {
                let payload = args.first().cloned().unwrap_or(Value::Null);
                handle_mac_sync_tick(app, &state, payload);
            } else if let Some(win) = app.get_webview_window("taskbar-lyric") {
                let _ = win.emit("splayer://ipc/taskbar:sync-tick", json!({"args": args.to_vec()}));
            }
        }
        "taskbar:request-data" => {
            if cfg!(target_os = "macos") {
                if app.get_webview_window("main").is_some() {
                    crate::ipc::emit_to(app, "main", "taskbar:request-data", vec![]);
                }
            } else {
                if app.get_webview_window("main").is_some() {
                    crate::ipc::emit_to(app, "main", "taskbar:request-data", vec![]);
                }
                apply_taskbar_lyric_layout(app, &state);
            }
        }
        "macos-lyric:toggle" => {
            let show = crate::ipc::bool_arg(args, 0);
            state.store_set("macos.statusBarLyric.enabled", json!(show));
            state.mac_lyric_enabled.store(show, Ordering::SeqCst);
            tray::refresh_tray(app);
            if app.get_webview_window("main").is_some() {
                crate::ipc::emit_to(app, "main", "setting:update-macos-lyric-enabled", vec![json!(show)]);
                if show {
                    crate::ipc::emit_to(app, "main", "taskbar:request-data", vec![]);
                } else {
                    let title = current_song_title(&state);
                    tray::set_tray_title(app, &title);
                    stop_mac_interpolation(&state);
                }
            } else if !show {
                let title = current_song_title(&state);
                tray::set_tray_title(app, &title);
                stop_mac_interpolation(&state);
            }
        }
        _ => {}
    }
}

pub fn handle_broadcast(app: &AppHandle, channel: &str, args: &[Value]) {
    let state = app.state::<Arc<AppState>>();
    match channel {
        "play-status-change" => {
            let playing = args.first().and_then(|v| v.as_bool()).unwrap_or(false);
            {
                let mut tray_state = state.tray.lock().unwrap();
                tray_state.play_state = if playing { "play".into() } else { "pause".into() };
            }
            if let Some(win) = app.get_webview_window("lyric") {
                let _ = win.emit("splayer://ipc/play-status-change", json!({"args": args.to_vec()}));
            }
            tray::refresh_tray(app);
        }
        "play-song-change" => {
            let options = args.first().cloned().unwrap_or(Value::Null);
            let title = options
                .get("title")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("SPlayer")
                .to_string();
            let mac_enabled = state.mac_lyric_enabled.load(Ordering::SeqCst);
            {
                let mut tray_state = state.tray.lock().unwrap();
                tray_state.current_song_title = Some(title.clone());
                let mut play_name = title.clone();
                if play_name.chars().count() > 20 {
                    play_name = format!("{}...", play_name.chars().take(20).collect::<String>());
                }
                tray_state.play_name = play_name;
            }
            if !(cfg!(target_os = "macos") && mac_enabled) {
                tray::set_tray_title(app, &title);
            }
            tray::refresh_tray(app);
        }
        "play-mode-change" => {
            let data = args.first().cloned().unwrap_or(Value::Null);
            {
                let mut tray_state = state.tray.lock().unwrap();
                if let Some(repeat) = data.get("repeatMode").and_then(|v| v.as_str()) {
                    tray_state.repeat_mode = repeat.to_string();
                }
                if let Some(shuffle) = data.get("shuffleMode").and_then(|v| v.as_str()) {
                    tray_state.shuffle_mode = shuffle.to_string();
                }
            }
            tray::refresh_tray(app);
        }
        "like-status-change" => {
            let like = args.first().and_then(|v| v.as_bool()).unwrap_or(false);
            state.tray.lock().unwrap().like_song = like;
            tray::refresh_tray(app);
        }
        "set-progress" => {
            let data = args.first().cloned().unwrap_or(Value::Null);
            if let Some(current) = data.get("currentTime").and_then(|v| v.as_f64()) {
                *state.mac_current_time.lock().unwrap() = current;
                *state.mac_last_update_time.lock().unwrap() = Instant::now();
                if state.mac_lyric_enabled.load(Ordering::SeqCst) {
                    update_mac_status_bar(app, &state, true);
                }
            }
        }
        _ => {}
    }
}

fn current_song_title(state: &AppState) -> String {
    state
        .tray
        .lock()
        .unwrap()
        .current_song_title
        .clone()
        .unwrap_or_else(|| "SPlayer".into())
}

pub fn set_taskbar_lyric_visible(app: &AppHandle, state: &Arc<AppState>, visible: bool) {
    if visible {
        if cfg!(target_os = "windows") {
            if app.get_webview_window("taskbar-lyric").is_none() {
                crate::windows::taskbar_lyric::create_taskbar_lyric_window(app, state);
            }
            state.store_set("windowStates.taskbarLyric.visible", json!(true));
            state.tray.lock().unwrap().taskbar_lyric_show = true;
            tray::refresh_tray(app);
        } else {
            logger::info("windows", "任务栏歌词仅支持 Windows（macOS 使用状态栏歌词）");
        }
    } else {
        if let Some(win) = app.get_webview_window("taskbar-lyric") {
            let _ = win.close();
        }
        if !state.is_quitting() {
            state.store_set("windowStates.taskbarLyric.visible", json!(false));
        }
        state.tray.lock().unwrap().taskbar_lyric_show = false;
        tray::refresh_tray(app);
    }
}

pub fn apply_taskbar_lyric_layout(app: &AppHandle, state: &Arc<AppState>) {
    let Some(win) = app.get_webview_window("taskbar-lyric") else { return };
    let cfg = state.store_get("taskbarLyric").unwrap_or_else(|| json!({}));
    let max_width = cfg.get("maxWidth").and_then(|v| v.as_f64()).unwrap_or(400.0) as i32;
    let auto_max = cfg.get("autoMaxWidth").and_then(|v| v.as_bool()).unwrap_or(true);
    let position = cfg.get("position").and_then(|v| v.as_str()).unwrap_or("auto");
    // 简化布局：基于主屏工作区底部计算
    let monitor = app
        .get_webview_window("main")
        .and_then(|w| w.primary_monitor().ok().flatten());
    let (work_x, work_y, work_w, work_h, scale) = match monitor {
        Some(m) => {
            let area = m.work_area();
            (
                area.position.x as f64 / m.scale_factor(),
                area.position.y as f64 / m.scale_factor(),
                area.size.width as f64 / m.scale_factor(),
                area.size.height as f64 / m.scale_factor(),
                m.scale_factor(),
            )
        }
        None => (0.0, 0.0, 1920.0, 1080.0, 1.0),
    };
    // 可用空间：简化左右半侧（居中任务栏时均分，否则根据 position 选一侧）
    let is_centered = true;
    let left_w = (work_w / 2.0 - 200.0).max(0.0);
    let right_w = (work_w / 2.0 - 200.0).max(0.0);
    let anchor = match position {
        "left" => "left",
        "right" => "right",
        _ => {
            if is_centered {
                if left_w >= right_w { "left" } else { "right" }
            } else if right_w > 0.0 {
                "right"
            } else {
                "left"
            }
        }
    };
    let avail = if anchor == "left" { left_w } else { right_w };
    if avail < 120.0 {
        let _ = win.hide();
        return;
    }
    let window_w = if auto_max {
        avail
    } else {
        (max_width as f64).min(avail)
    };
    let window_x = if anchor == "right" {
        work_x + work_w - window_w
    } else {
        work_x
    };
    let window_h = 40.0;
    let window_y = work_y + work_h - window_h;
    let _ = win.set_position(tauri::LogicalPosition::new(window_x, window_y));
    let _ = win.set_size(tauri::Size::Logical(tauri::LogicalSize::new(window_w, window_h)));
    let _ = win.show();
    let _ = scale;
    let _ = win.emit(
        "splayer://ipc/taskbarLyric:layout",
        json!({"args": [{
            "isCentered": is_centered,
            "systemType": if cfg!(target_os = "windows") { "win11" } else { "win10" },
            "isLight": false,
            "anchor": anchor
        }]}),
    );
}

fn find_current_lyric_index(current_time: f64, lines: &[Value], offset: f64) -> i32 {
    let target = current_time - offset + 300.0;
    for i in (0..lines.len()).rev() {
        if let Some(start) = lines[i].get("startTime").and_then(|v| v.as_f64()) {
            if start <= target {
                return i as i32;
            }
        }
    }
    -1
}

fn update_mac_status_bar(app: &AppHandle, state: &Arc<AppState>, force: bool) {
    if !state.mac_lyric_enabled.load(Ordering::SeqCst) {
        let title = current_song_title(state);
        tray::set_tray_title(app, &title);
        return;
    }
    let lines = state.mac_lyric_lines.lock().unwrap().clone();
    if lines.is_empty() {
        let title = current_song_title(state);
        tray::set_tray_title(app, &title);
        return;
    }
    let current_time = *state.mac_current_time.lock().unwrap();
    let offset = *state.mac_offset.lock().unwrap();
    let index = find_current_lyric_index(current_time, &lines, offset);
    {
        let mut last = state.mac_last_lyric_index.lock().unwrap();
        if !force && *last == index {
            return;
        }
        *last = index;
    }
    let title = if index != -1 && (index as usize) < lines.len() {
        let words = lines[index as usize].get("words");
        let s = if let Some(arr) = words.and_then(|w| w.as_array()) {
            arr.iter()
                .filter_map(|w| w.get("word").and_then(|x| x.as_str()))
                .collect::<String>()
                .trim()
                .to_string()
        } else if let Some(text) = words.and_then(|w| w.as_str()) {
            text.trim().to_string()
        } else {
            String::new()
        };
        if s.is_empty() {
            current_song_title(state)
        } else {
            s
        }
    } else {
        current_song_title(state)
    };
    tray::set_tray_title(app, &title);
}

fn handle_mac_sync_state(app: &AppHandle, state: &Arc<AppState>, payload: Value) {
    let ty = payload.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let data = payload.get("data").cloned().unwrap_or(Value::Null);
    match ty {
        "lyrics-loaded" => {
            if let Some(lines) = data.get("lines").and_then(|v| v.as_array()) {
                *state.mac_lyric_lines.lock().unwrap() = lines.clone();
                *state.mac_last_lyric_index.lock().unwrap() = -1;
                update_mac_status_bar(app, state, true);
            }
        }
        "playback-state" => {
            let playing = data.get("isPlaying").and_then(|v| v.as_bool()).unwrap_or(false);
            state.mac_is_playing.store(playing, Ordering::SeqCst);
            if !playing {
                stop_mac_interpolation(state);
                update_mac_status_bar(app, state, true);
            }
        }
        "full-hydration" => {
            if let Some(lines) = data
                .get("lyrics")
                .and_then(|l| l.get("lines"))
                .and_then(|v| v.as_array())
            {
                *state.mac_lyric_lines.lock().unwrap() = lines.clone();
                *state.mac_last_lyric_index.lock().unwrap() = -1;
            }
            if let Some(playback) = data.get("playback") {
                let playing = playback.get("isPlaying").and_then(|v| v.as_bool()).unwrap_or(false);
                state.mac_is_playing.store(playing, Ordering::SeqCst);
                if let Some(tick) = playback.get("tick").and_then(|v| v.as_array()) {
                    if let Some(ct) = tick.first().and_then(|v| v.as_f64()) {
                        *state.mac_current_time.lock().unwrap() = ct;
                    }
                    if let Some(offset) = tick.get(2).and_then(|v| v.as_f64()) {
                        *state.mac_offset.lock().unwrap() = offset;
                    }
                }
            }
            update_mac_status_bar(app, state, true);
            if state.mac_is_playing.load(Ordering::SeqCst) {
                start_mac_interpolation(app.clone(), state.clone());
            }
        }
        _ => {}
    }
}

fn handle_mac_sync_tick(app: &AppHandle, state: &Arc<AppState>, payload: Value) {
    let arr = payload.as_array().cloned().unwrap_or_default();
    let current = arr.first().and_then(|v| v.as_f64());
    if let Some(current_time) = current {
        let current_stored = *state.mac_current_time.lock().unwrap();
        let playing = state.mac_is_playing.load(Ordering::SeqCst);
        if !((current_time - current_stored).abs() <= 100.0 && playing) {
            *state.mac_current_time.lock().unwrap() = current_time;
            *state.mac_last_update_time.lock().unwrap() = Instant::now();
        }
    }
    if let Some(offset) = arr.get(2).and_then(|v| v.as_f64()) {
        *state.mac_offset.lock().unwrap() = offset;
    }
    update_mac_status_bar(app, state, true);
    if state.mac_is_playing.load(Ordering::SeqCst) {
        start_mac_interpolation(app.clone(), state.clone());
    }
}

fn stop_mac_interpolation(state: &Arc<AppState>) {
    state.mac_timer_running.store(false, Ordering::SeqCst);
    if let Some(handle) = state.mac_timer.lock().unwrap().take() {
        handle.abort();
    }
}

fn start_mac_interpolation(app: AppHandle, state: Arc<AppState>) {
    stop_mac_interpolation(&state);
    state.mac_timer_running.store(true, Ordering::SeqCst);
    {
        let mut last = state.mac_last_update_time.lock().unwrap();
        *last = Instant::now();
    }
    let state_task = state.clone();
    let handle = tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(50)).await;
            if !state_task.mac_timer_running.load(Ordering::SeqCst) {
                break;
            }
            let elapsed = {
                let mut last = state_task.mac_last_update_time.lock().unwrap();
                let now = Instant::now();
                let elapsed = now.duration_since(*last).as_secs_f64() * 1000.0;
                *last = now;
                elapsed
            };
            {
                let mut ct = state_task.mac_current_time.lock().unwrap();
                *ct += elapsed;
            }
            update_mac_status_bar(&app, &state_task, false);
        }
    });
    *state.mac_timer.lock().unwrap() = Some(handle);
}

pub fn restore_taskbar_lyric(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    let visible = state
        .store_get("windowStates.taskbarLyric.visible")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if visible {
        set_taskbar_lyric_visible(app, &state, true);
    }
}
