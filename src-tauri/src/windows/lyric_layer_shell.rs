//! Linux 原生 Wayland 下的 layer-shell 适配。
//!
//! 运行时动态加载 `libgtk-layer-shell`，避免把该库作为编译期硬依赖；
//! 仅在合成器支持 `zwlr_layer_shell_v1` 时将桌面歌词窗口转换为 Overlay 层 surface，
//! 其余原生 Wayland 环境（如 GNOME/Mutter）由调用方降级为普通 xdg_toplevel 窗口。

use std::cell::RefCell;
use std::ffi::{c_char, c_int, c_void};
use std::sync::mpsc;
use std::time::Duration;

use gtk::prelude::*;
use once_cell::sync::OnceCell;
use tauri::{AppHandle, Manager, WebviewWindow};

use crate::logger;

type GtkLayerIsSupported = unsafe extern "C" fn() -> c_int;
type GtkLayerInitForWindow = unsafe extern "C" fn(*mut c_void);
type GtkLayerSetLayer = unsafe extern "C" fn(*mut c_void, c_int);
type GtkLayerSetNamespace = unsafe extern "C" fn(*mut c_void, *const c_char);
type GtkLayerSetAnchor = unsafe extern "C" fn(*mut c_void, c_int, c_int);
type GtkLayerSetMargin = unsafe extern "C" fn(*mut c_void, c_int, c_int);
type GtkLayerSetExclusiveZone = unsafe extern "C" fn(*mut c_void, c_int);
type GtkLayerSetKeyboardMode = unsafe extern "C" fn(*mut c_void, c_int);
type GtkLayerSetMonitor = unsafe extern "C" fn(*mut c_void, *mut c_void);

const LAYER_SHELL_LAYER_OVERLAY: c_int = 3;
const EDGE_LEFT: c_int = 0;
const EDGE_RIGHT: c_int = 1;
const EDGE_TOP: c_int = 2;
const EDGE_BOTTOM: c_int = 3;
const KEYBOARD_MODE_NONE: c_int = 0;

struct LayerShellApi {
    is_supported: GtkLayerIsSupported,
    init_for_window: GtkLayerInitForWindow,
    set_layer: GtkLayerSetLayer,
    set_namespace: Option<GtkLayerSetNamespace>,
    set_anchor: GtkLayerSetAnchor,
    set_margin: GtkLayerSetMargin,
    set_exclusive_zone: GtkLayerSetExclusiveZone,
    set_keyboard_mode: Option<GtkLayerSetKeyboardMode>,
    set_monitor: Option<GtkLayerSetMonitor>,
}

// SAFETY: 结构体内仅保存从动态库取得的函数指针，本身不持有可变全局状态。
unsafe impl Send for LayerShellApi {}
unsafe impl Sync for LayerShellApi {}

static LAYER_SHELL_API: OnceCell<Option<LayerShellApi>> = OnceCell::new();

thread_local! {
    /// 记录当前 layer surface 绑定的显示器，避免拖动过程中每帧重复切换 monitor
    static CURRENT_MONITOR: RefCell<Option<gtk::gdk::Monitor>> = const { RefCell::new(None) };
}

fn load_api() -> Option<LayerShellApi> {
    let candidates = ["libgtk-layer-shell.so.0", "libgtk-layer-shell.so"];
    for name in candidates {
        let Ok(lib) = (unsafe { libloading::Library::new(name) }) else {
            continue;
        };
        macro_rules! load_sym {
            ($sym:literal, $ty:ty) => {{
                match unsafe { lib.get::<$ty>(concat!($sym, "\0").as_bytes()) } {
                    Ok(sym) => Some(*sym),
                    Err(_) => None,
                }
            }};
        }
        let is_supported = load_sym!("gtk_layer_is_supported", GtkLayerIsSupported);
        let init_for_window = load_sym!("gtk_layer_init_for_window", GtkLayerInitForWindow);
        let set_layer = load_sym!("gtk_layer_set_layer", GtkLayerSetLayer);
        let set_anchor = load_sym!("gtk_layer_set_anchor", GtkLayerSetAnchor);
        let set_margin = load_sym!("gtk_layer_set_margin", GtkLayerSetMargin);
        let set_exclusive_zone = load_sym!("gtk_layer_set_exclusive_zone", GtkLayerSetExclusiveZone);
        let set_namespace = load_sym!("gtk_layer_set_namespace", GtkLayerSetNamespace);
        let set_keyboard_mode = load_sym!("gtk_layer_set_keyboard_mode", GtkLayerSetKeyboardMode);
        let set_monitor = load_sym!("gtk_layer_set_monitor", GtkLayerSetMonitor);

        let (Some(is_supported), Some(init_for_window), Some(set_layer), Some(set_anchor), Some(set_margin), Some(set_exclusive_zone)) =
            (is_supported, init_for_window, set_layer, set_anchor, set_margin, set_exclusive_zone)
        else {
            continue;
        };

        // 动态库句柄需要与函数指针同生命周期，故意泄漏以保持符号有效
        std::mem::forget(lib);
        return Some(LayerShellApi {
            is_supported,
            init_for_window,
            set_layer,
            set_namespace,
            set_anchor,
            set_margin,
            set_exclusive_zone,
            set_keyboard_mode,
            set_monitor,
        });
    }
    None
}

fn api() -> Option<&'static LayerShellApi> {
    LAYER_SHELL_API.get_or_init(load_api).as_ref()
}

/// 当前环境是否同时满足：原生 Wayland + 已加载 gtk-layer-shell + 合成器支持 layer shell
pub fn is_supported() -> bool {
    if !crate::ipc::lyric::is_native_wayland() {
        return false;
    }
    let Some(api) = api() else { return false };
    // gtk_layer_is_supported 需要 GTK 已初始化，调用方均保证在主线程执行
    gtk::is_initialized_main_thread() && unsafe { (api.is_supported)() != 0 }
}

fn window_ptr(gtk_window: &gtk::ApplicationWindow) -> *mut c_void {
    gtk_window.as_ptr() as *mut c_void
}

fn apply_position(
    api: &LayerShellApi,
    gtk_window: &gtk::ApplicationWindow,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) {
    let Some(display) = gtk::gdk::Display::default() else { return };
    let width = if width.is_finite() && width > 0.0 { width } else { 800.0 };
    let height = if height.is_finite() && height > 0.0 { height } else { 136.0 };
    let center_x = (x + width / 2.0).round() as i32;
    let center_y = (y + height / 2.0).round() as i32;
    let monitor = display
        .monitor_at_point(center_x, center_y)
        .or_else(|| display.primary_monitor())
        .or_else(|| {
            if display.n_monitors() > 0 {
                display.monitor(0)
            } else {
                None
            }
        });
    let Some(monitor) = monitor else { return };
    let geometry = monitor.geometry();
    let (monitor_x, monitor_y, monitor_w, monitor_h) = (
        geometry.x() as f64,
        geometry.y() as f64,
        geometry.width() as f64,
        geometry.height() as f64,
    );

    let monitor_changed = CURRENT_MONITOR.with(|slot| {
        let mut slot = slot.borrow_mut();
        let changed = slot.as_ref().map(|m| m != &monitor).unwrap_or(true);
        if changed {
            *slot = Some(monitor.clone());
        }
        changed
    });
    if monitor_changed {
        if let Some(set_monitor) = api.set_monitor {
            // SAFETY: 两个指针都来自存活中的 GTK / GDK 对象
            unsafe {
                set_monitor(window_ptr(gtk_window), monitor.as_ptr() as *mut c_void);
            }
        }
    }

    // layer surface 以锚点为基准设置边距；这里固定锚定左上角，
    // 把全局逻辑坐标换算为相对当前显示器左上角的边距。
    let mut margin_left = (x - monitor_x).round() as i32;
    let mut margin_top = (y - monitor_y).round() as i32;
    if monitor_w > 0.0 {
        let max_left = (monitor_w - width).max(0.0).round() as i32;
        margin_left = margin_left.clamp(0, max_left);
    } else {
        margin_left = margin_left.max(0);
    }
    if monitor_h > 0.0 {
        let max_top = (monitor_h - height).max(0.0).round() as i32;
        margin_top = margin_top.clamp(0, max_top);
    } else {
        margin_top = margin_top.max(0);
    }

    // SAFETY: gtk_window 为有效的 GtkWindow 指针
    unsafe {
        (api.set_margin)(window_ptr(gtk_window), EDGE_LEFT, margin_left);
        (api.set_margin)(window_ptr(gtk_window), EDGE_TOP, margin_top);
    }
}

fn init_now(
    win: &WebviewWindow,
    x: Option<f64>,
    y: Option<f64>,
    width: f64,
    height: f64,
) -> bool {
    let Some(api) = api() else { return false };
    if unsafe { (api.is_supported)() } == 0 {
        return false;
    }
    let Ok(gtk_window) = win.gtk_window() else {
        logger::warn("windows", "无法获取桌面歌词窗口的 GTK 句柄，跳过 layer-shell 初始化");
        return false;
    };

    // tao 在 Wayland 无边框窗口上会挂一个空的 CSD 标题栏占位，
    // 转为 layer surface 前移除，避免影响表面尺寸与定位。
    let _ = gtk_window.set_titlebar(gtk::Widget::NONE);
    gtk_window.set_decorated(false);

    let width = if width.is_finite() && width > 0.0 { width } else { 800.0 };
    let height = if height.is_finite() && height > 0.0 { height } else { 136.0 };

    // 未保存过坐标时默认放在主显示器底部居中
    let (default_x, default_y) = gtk::gdk::Display::default()
        .and_then(|d| d.primary_monitor().or_else(|| if d.n_monitors() > 0 { d.monitor(0) } else { None }))
        .map(|m| {
            let g = m.geometry();
            (
                g.x() as f64 + (g.width() as f64 - width) / 2.0,
                g.y() as f64 + g.height() as f64 - height - 60.0,
            )
        })
        .unwrap_or((0.0, 0.0));
    let x = x.filter(|v| v.is_finite()).unwrap_or(default_x);
    let y = y.filter(|v| v.is_finite()).unwrap_or(default_y);

    // SAFETY: 调用 gtk-layer-shell 官方 C API；窗口尚未 realize/show，
    // 满足 gtk_layer_init_for_window 须在窗口映射前调用的要求。
    unsafe {
        (api.init_for_window)(window_ptr(&gtk_window));
        (api.set_layer)(window_ptr(&gtk_window), LAYER_SHELL_LAYER_OVERLAY);
        if let Some(set_namespace) = api.set_namespace {
            set_namespace(window_ptr(&gtk_window), c"splayer-lyric".as_ptr());
        }
        // -1 表示不占用工作区（不请求 exclusivity），作为悬浮歌词不应挤压其他窗口
        (api.set_exclusive_zone)(window_ptr(&gtk_window), -1);
        if let Some(set_keyboard_mode) = api.set_keyboard_mode {
            set_keyboard_mode(window_ptr(&gtk_window), KEYBOARD_MODE_NONE);
        }
        (api.set_anchor)(window_ptr(&gtk_window), EDGE_LEFT, 1);
        (api.set_anchor)(window_ptr(&gtk_window), EDGE_TOP, 1);
        (api.set_anchor)(window_ptr(&gtk_window), EDGE_RIGHT, 0);
        (api.set_anchor)(window_ptr(&gtk_window), EDGE_BOTTOM, 0);
    }
    apply_position(api, &gtk_window, x, y, width, height);
    logger::info(
        "windows",
        &format!("桌面歌词窗口已切换为 Wayland Overlay layer surface（位置 {x:.0}, {y:.0}）"),
    );
    true
}

/// 在 GTK 主线程上初始化歌词窗口为 layer-shell Overlay surface。
/// 返回 true 表示成功启用；false 时调用方应降级为普通 xdg_toplevel 窗口。
pub fn init_for_lyric_window(
    win: &WebviewWindow,
    x: Option<f64>,
    y: Option<f64>,
    width: f64,
    height: f64,
) -> bool {
    if !crate::ipc::lyric::is_native_wayland() {
        return false;
    }
    if gtk::is_initialized_main_thread() {
        return init_now(win, x, y, width, height);
    }
    // 若当前不在主线程，投递到主线程并等待结果，确保状态在窗口显示前就绪
    let win_clone = win.clone();
    let (tx, rx) = mpsc::channel();
    if win
        .run_on_main_thread(move || {
            let ok = init_now(&win_clone, x, y, width, height);
            let _ = tx.send(ok);
        })
        .is_err()
    {
        return false;
    }
    rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false)
}

fn apply_position_to_lyric(app: &AppHandle, x: f64, y: f64, width: f64, height: f64) {
    let Some(win) = app.get_webview_window("lyric") else { return };
    let Ok(gtk_window) = win.gtk_window() else { return };
    let Some(api) = api() else { return };
    apply_position(api, &gtk_window, x, y, width, height);
}

/// 更新 layer surface 的显示器边距，用于原生 Wayland 下的自定义拖动。
pub fn update_position(app: &AppHandle, x: f64, y: f64, width: f64, height: f64) {
    if gtk::is_initialized_main_thread() {
        apply_position_to_lyric(app, x, y, width, height);
        return;
    }
    let app_for_task = app.clone();
    let app_for_call = app.clone();
    let _ = app_for_call.run_on_main_thread(move || {
        apply_position_to_lyric(&app_for_task, x, y, width, height);
    });
}

/// 清除缓存的显示器状态（窗口销毁时调用）
pub fn reset_state() {
    CURRENT_MONITOR.with(|slot| {
        *slot.borrow_mut() = None;
    });
}
