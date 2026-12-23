//! 桌面环境提供的系统窗口菜单（窗口级右键菜单）。
//!
//! GNOME (Mutter)、KDE (KWin) 等 Linux 桌面共用同一套协议：
//! - Wayland：xdg-shell 的 `xdg_toplevel.show_window_menu(seat, serial, x, y)`；
//! - X11：向根窗口发送 `_GTK_SHOW_WINDOW_MENU` 客户端消息。
//!
//! GTK3 已把两者统一封装为 `gdk_window_show_window_menu(GdkWindow *, GdkEvent *)`，
//! 因此这里构造一个按钮按下事件并调用该接口，由窗口管理器弹出原生窗口菜单
//! （包含“置顶 / 总在可见工作区 / 关闭”等窗口级操作）。

use serde_json::{json, Value};
use tauri::AppHandle;

#[cfg(target_os = "linux")]
use std::sync::Arc;
#[cfg(target_os = "linux")]
use tauri::{Manager, WebviewWindow};

#[cfg(target_os = "linux")]
use crate::logger;

/// 处理 `window:show-system-menu` IPC：`args` 为 `[x, y]`（视口 CSS 像素坐标）。
pub fn handle_invoke(app: &AppHandle, from: &str, args: &[Value]) -> Result<Value, String> {
    let x = crate::ipc::f64_arg(args, 0);
    let y = crate::ipc::f64_arg(args, 1);

    #[cfg(target_os = "linux")]
    {
        let app_handle = app.clone();
        let label = from.to_string();
        app.run_on_main_thread(move || {
            let Some(win) = app_handle.get_webview_window(&label) else { return };
            match show_window_menu(&app_handle, &win, x, y) {
                Ok(true) => logger::debug("window-menu", "已请求系统窗口菜单"),
                Ok(false) => logger::debug(
                    "window-menu",
                    "当前环境未提供系统窗口菜单（合成器未实现或窗口为 layer-shell surface）",
                ),
                Err(err) => logger::warn("window-menu", &format!("请求系统窗口菜单失败: {err}")),
            }
        })
        .map_err(|e| e.to_string())?;
        Ok(json!(true))
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = (app, from, x, y);
        Ok(json!(false))
    }
}

#[cfg(target_os = "linux")]
fn show_window_menu(app: &AppHandle, win: &WebviewWindow, x: f64, y: f64) -> Result<bool, String> {
    use gtk::gdk;
    use gtk::gdk::prelude::*;
    use gtk::glib;
    use gtk::glib::translate::{ToGlibPtr, ToGlibPtrMut};
    use gtk::prelude::*;

    let state = app.state::<Arc<crate::AppState>>();

    // layer-shell surface 不是 xdg_toplevel，没有可供请求的窗口菜单
    if win.label() == "lyric"
        && state.lyric_state.lock().map(|s| s.layer_shell).unwrap_or(false)
    {
        return Ok(false);
    }

    let gtk_window = win.gtk_window().map_err(|e| e.to_string())?;
    let gdk_window = gtk_window.window().ok_or_else(|| "窗口尚未 realized".to_string())?;

    // 前端传入的是视口 CSS 像素，按 webview 缩放比例换算为窗口逻辑像素
    let zoom = if win.label() == "main" {
        state
            .store_get("window.zoomFactor")
            .and_then(|v| v.as_f64())
            .filter(|z| z.is_finite() && *z > 0.0)
            .unwrap_or(1.0)
    } else {
        1.0
    };
    let px = x * zoom;
    let py = y * zoom;

    let seat = gdk_window
        .display()
        .default_seat()
        .ok_or_else(|| "未找到输入 seat".to_string())?;
    let pointer = seat.pointer().ok_or_else(|| "未找到指针设备".to_string())?;

    // X11 后端需要根窗口坐标；Wayland 后端不使用该字段
    let (has_origin, origin_x, origin_y) = gdk_window.origin();
    let (x_root, y_root) = if has_origin != 0 {
        (origin_x as f64 + px, origin_y as f64 + py)
    } else {
        (px, py)
    };

    // 构造 GDK_BUTTON_PRESS 事件：
    // - Wayland 后端从事件里取 device（pointer）与 seat，serial 使用 GDK 记录的该 seat
    //   最近一次 pointer 按下的 press_serial（即触发本次菜单的右键），
    //   坐标为相对 toplevel 的逻辑坐标；
    // - X11 后端使用 x_root/y_root 与 device-id 发送 `_GTK_SHOW_WINDOW_MENU`。
    let mut event = gdk::Event::new(gdk::EventType::ButtonPress);
    event.set_device(Some(&pointer));
    unsafe {
        let ev_ptr: *mut gdk::ffi::GdkEvent = event.to_glib_none_mut().0;
        let raw = ev_ptr as *mut gdk::ffi::GdkEventButton;
        // gdk_event_free 会 g_object_unref(event->any.window)，这里先额外持有引用
        let window_ptr = gdk_window.to_glib_none().0;
        glib::gobject_ffi::g_object_ref(window_ptr as *mut _);
        (*raw).window = window_ptr;
        (*raw).send_event = 0;
        (*raw).time = 0; // GDK_CURRENT_TIME
        (*raw).x = px;
        (*raw).y = py;
        (*raw).x_root = x_root;
        (*raw).y_root = y_root;
        (*raw).state = 0;
        (*raw).button = 3; // GDK_BUTTON_SECONDARY
    }

    Ok(gdk_window.show_window_menu(&mut event))
}
