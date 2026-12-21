use serde_json::json;
use std::sync::Arc;
use tauri::{
    image::Image,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager,
};

use crate::logger;
use crate::AppState;

fn load_menu_icon(app: &AppHandle, name: &str, is_light: bool) -> Option<Image<'static>> {
    let state = app.state::<Arc<AppState>>();
    let suffix = if is_light { "light" } else { "dark" };
    let path = state
        .paths
        .resources_dir
        .join("tray")
        .join(format!("{name}-{suffix}.png"));
    let bytes = std::fs::read(&path).ok()?;
    let img = image::load_from_memory(&bytes).ok()?.resize(16, 16, image::imageops::FilterType::Lanczos3);
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some(Image::new_owned(rgba.into_raw(), w, h))
}

fn load_tray_icon(app: &AppHandle) -> Option<Image<'static>> {
    let state = app.state::<Arc<AppState>>();
    let file = if cfg!(target_os = "windows") {
        "tray.ico"
    } else if cfg!(target_os = "macos") {
        "tray-light.png"
    } else {
        "tray@32.png"
    };
    let path = state.paths.resources_dir.join("tray").join(file);
    let bytes = std::fs::read(&path).ok()?;
    let img = image::load_from_memory(&bytes).ok()?.resize(20, 20, image::imageops::FilterType::Lanczos3);
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some(Image::new_owned(rgba.into_raw(), w, h))
}

fn repeat_label(mode: &str) -> &'static str {
    match mode {
        "one" => "单曲循环",
        "off" => "不循环",
        _ => "列表循环",
    }
}

fn build_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let state = app.state::<Arc<AppState>>();
    let tray_state = state.tray.lock().unwrap().clone_data();
    let is_light = tray_state.is_light;
    let is_mac = cfg!(target_os = "macos");
    let is_win = cfg!(target_os = "windows");
    let store = state.store.lock().unwrap();
    let mac_lyric_enabled = store
        .get("macos.statusBarLyric.enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    drop(store);
    let menu = Menu::new(app)?;
    // 1 name
    let item_name = MenuItem::with_id(
        app,
        "name",
        &tray_state.play_name,
        true,
        None::<&str>,
    )?;
    menu.append(&item_name)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    let like_label = if tray_state.like_song { "从我喜欢中移除" } else { "添加到我喜欢" };
    let item_like = MenuItem::with_id(app, "toggle-like-song", like_label, true, None::<&str>)?;
    menu.append(&item_like)?;
    let shuffle_label = if tray_state.shuffle_mode == "heartbeat" { "心动模式" } else { "随机播放" };
    let item_shuffle = CheckMenuItem::with_id(
        app,
        "shuffle",
        shuffle_label,
        true,
        tray_state.shuffle_mode != "off",
        None::<&str>,
    )?;
    menu.append(&item_shuffle)?;
    let item_repeat = Submenu::with_id(
        app,
        "repeatMode",
        repeat_label(&tray_state.repeat_mode),
        true,
    )?;
    for (id, label, key) in [
        ("repeat-list", "列表循环", "list"),
        ("repeat-one", "单曲循环", "one"),
        ("repeat-off", "关闭循环", "off"),
    ] {
        let checked = tray_state.repeat_mode == key;
        let sub_item = CheckMenuItem::with_id(app, id, label, true, checked, None::<&str>)?;
        item_repeat.append(&sub_item)?;
    }
    menu.append(&item_repeat)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    let item_prev = MenuItem::with_id(app, "playPrev", "上一曲", true, None::<&str>)?;
    menu.append(&item_prev)?;
    let play_label = if tray_state.play_state == "pause" { "播放" } else { "暂停" };
    let item_play = MenuItem::with_id(app, "playOrPause", play_label, true, None::<&str>)?;
    menu.append(&item_play)?;
    let item_next = MenuItem::with_id(app, "playNext", "下一曲", true, None::<&str>)?;
    menu.append(&item_next)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    let desktop_label = if tray_state.desktop_lyric_show { "关闭桌面歌词" } else { "开启桌面歌词" };
    let item_desktop = MenuItem::with_id(app, "toggle-desktop-lyric", desktop_label, true, None::<&str>)?;
    menu.append(&item_desktop)?;
    let lock_label = if tray_state.desktop_lyric_lock { "解锁桌面歌词" } else { "锁定桌面歌词" };
    let item_lock = MenuItem::with_id(
        app,
        "toggle-desktop-lyric-lock",
        lock_label,
        tray_state.desktop_lyric_show,
        None::<&str>,
    )?;
    menu.append(&item_lock)?;
    let taskbar_on = if is_mac { mac_lyric_enabled } else { tray_state.taskbar_lyric_show };
    let taskbar_label = format!(
        "{}{}歌词",
        if taskbar_on { "关闭" } else { "开启" },
        if is_mac { "状态栏" } else { "任务栏" }
    );
    let item_taskbar = MenuItem::with_id(
        app,
        "toggle-taskbar-lyric",
        taskbar_label,
        is_win || is_mac,
        None::<&str>,
    )?;
    menu.append(&item_taskbar)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    let item_setting = MenuItem::with_id(app, "setting", "全局设置", true, None::<&str>)?;
    menu.append(&item_setting)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    let item_exit = MenuItem::with_id(app, "exit", "退出", true, None::<&str>)?;
    menu.append(&item_exit)?;
    let _ = (is_light, load_menu_icon, logger::info);
    Ok(menu)
}

pub fn init_tray(app: &AppHandle) {
    let state = app.state::<Arc<AppState>>();
    let is_light = app
        .get_webview_window("main")
        .and_then(|w| w.theme().ok())
        .map(|t| t != tauri::Theme::Dark)
        .unwrap_or(true);
    state.tray.lock().unwrap().is_light = is_light;
    let menu = match build_menu(app) {
        Ok(m) => m,
        Err(e) => {
            logger::error("tray", &format!("build menu failed: {e}"));
            return;
        }
    };
    let mut builder = TrayIconBuilder::with_id("main")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip("SPlayer")
        .on_menu_event(|app, event| {
            handle_tray_menu_event(app, event.id().as_ref());
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.show();
                }
            }
        });
    if let Some(icon) = load_tray_icon(app) {
        builder = builder.icon(icon);
    }
    match builder.build(app) {
        Ok(_) => logger::info("tray", "Tray initialized"),
        Err(e) => logger::error("tray", &format!("Tray init failed: {e}")),
    }
}

pub fn refresh_tray(app: &AppHandle) {
    let Some(tray) = app.tray_by_id("main") else { return };
    match build_menu(app) {
        Ok(menu) => {
            let _ = tray.set_menu(Some(menu));
        }
        Err(e) => logger::warn("tray", &format!("refresh tray menu failed: {e}")),
    }
}

pub fn set_tray_title(app: &AppHandle, title: &str) {
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_title(Some(title));
        let _ = tray.set_tooltip(Some(title));
    }
}

fn handle_tray_menu_event(app: &AppHandle, id: &str) {
    let state = app.state::<Arc<AppState>>();
    let emit_main = |channel: &str, args: Vec<serde_json::Value>| {
        if app.get_webview_window("main").is_some() {
            crate::ipc::emit_to(app, "main", channel, args);
        }
    };
    match id {
        "name" => {
            crate::windows::show_main_window(app);
        }
        "toggle-like-song" => emit_main("toggle-like-song", vec![]),
        "shuffle" => emit_main("toggleShuffle", vec![]),
        "repeat-list" => emit_main("changeRepeat", vec![json!("list")]),
        "repeat-one" => emit_main("changeRepeat", vec![json!("one")]),
        "repeat-off" => emit_main("changeRepeat", vec![json!("off")]),
        "playPrev" => emit_main("playPrev", vec![]),
        "playOrPause" => {
            let play_state = state.tray.lock().unwrap().play_state.clone();
            if play_state == "pause" {
                emit_main("play", vec![]);
            } else {
                emit_main("pause", vec![]);
            }
        }
        "playNext" => emit_main("playNext", vec![]),
        "toggle-desktop-lyric" => emit_main("desktop-lyric:toggle", vec![]),
        "toggle-desktop-lyric-lock" => {
            let desktop_lock = state.tray.lock().unwrap().desktop_lyric_lock;
            let mut store = state.store.lock().unwrap();
            let mut cfg = store.get("lyric.config").unwrap_or_else(|| json!({}));
            if let Some(obj) = cfg.as_object_mut() {
                obj.insert("isLock".into(), json!(!desktop_lock));
            }
            store.set("lyric.config", cfg.clone());
            drop(store);
            if let Some(win) = app.get_webview_window("lyric") {
                use tauri::Emitter;
                let _ = win.emit(
                    "splayer://ipc/desktop-lyric:update-option",
                    json!({"args": [cfg]}),
                );
            }
        }
        "toggle-taskbar-lyric" => emit_main("toggle-taskbar-lyric", vec![]),
        "setting" => {
            crate::windows::show_main_window(app);
            emit_main("openSetting", vec![]);
        }
        "exit" => {
            let app_clone = app.clone();
            tauri::async_runtime::spawn(async move {
                crate::quit_app(&app_clone).await;
            });
        }
        _ => {}
    }
}

impl crate::state::TrayState {
    pub fn clone_data(&self) -> TrayData {
        TrayData {
            play_name: self.play_name.clone(),
            play_state: self.play_state.clone(),
            like_song: self.like_song,
            shuffle_mode: self.shuffle_mode.clone(),
            repeat_mode: self.repeat_mode.clone(),
            desktop_lyric_show: self.desktop_lyric_show,
            desktop_lyric_lock: self.desktop_lyric_lock,
            taskbar_lyric_show: self.taskbar_lyric_show,
            is_light: self.is_light,
            current_song_title: self.current_song_title.clone(),
        }
    }
}

pub struct TrayData {
    pub play_name: String,
    pub play_state: String,
    pub like_song: bool,
    pub shuffle_mode: String,
    pub repeat_mode: String,
    pub desktop_lyric_show: bool,
    pub desktop_lyric_lock: bool,
    pub taskbar_lyric_show: bool,
    pub is_light: bool,
    pub current_song_title: Option<String>,
}
