use std::sync::Arc;

use tauri::{AppHandle, WebviewWindow};

use crate::logger;
use crate::AppState;

pub fn create_taskbar_lyric_window(app: &AppHandle, state: &Arc<AppState>) -> Option<WebviewWindow> {
    if !cfg!(target_os = "windows") {
        logger::info("windows", "任务栏歌词仅支持 Windows");
        return None;
    }
    #[cfg(target_os = "windows")]
    {
        let url_str = format!("{}/windows/taskbar-lyric/index.html", state.origin());
        let url = tauri::Url::parse(&url_str).ok()?;
        let builder = tauri::WebviewWindowBuilder::new(app, "taskbar-lyric", tauri::WebviewUrl::External(url))
            .title("Taskbar Lyric")
            .inner_size(3000.0, 200.0)
            .min_inner_size(0.0, 0.0)
            .transparent(true)
            .shadow(false)
            .decorations(false)
            .resizable(false)
            .maximizable(false)
            .minimizable(false)
            .skip_taskbar(true)
            .always_on_top(true)
            .visible(false);
        match builder.build() {
            Ok(win) => Some(win),
            Err(e) => {
                logger::error("windows", &format!("任务栏歌词窗口创建失败: {e}"));
                None
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (app, state);
        None
    }
}
