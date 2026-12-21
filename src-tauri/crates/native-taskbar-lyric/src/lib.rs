//! Windows 任务栏歌词原生模块（Tauri/Rust 进程内版本）

use std::ffi::c_void;
use std::sync::Arc;

use serde::Serialize;
use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::IsWindow};

/// 任务列表和歌词之间的微小间距
pub const GAP: i32 = 10;

#[macro_use]
mod logger;
mod registry_watcher;
mod service;
mod strategy;
mod taskbar_created_watcher;
mod tray_watcher;
mod uia;
mod uia_watcher;
mod utils;

#[derive(Debug, Clone, Serialize)]
pub struct JsRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct JsAvailableSpace {
    pub left: JsRect,
    pub right: JsRect,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JsExtraLayoutInfo {
    /// "win10" | "win11"
    pub system_type: String,
    pub is_centered: bool,
    pub is_light: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct JsTaskbarLayout {
    pub space: JsAvailableSpace,
    pub extra: JsExtraLayoutInfo,
}

impl From<strategy::TaskbarLayout> for JsTaskbarLayout {
    fn from(layout: strategy::TaskbarLayout) -> Self {
        Self {
            space: JsAvailableSpace {
                left: JsRect {
                    x: layout.space.left.x,
                    y: layout.space.left.y,
                    width: layout.space.left.width,
                    height: layout.space.left.height,
                },
                right: JsRect {
                    x: layout.space.right.x,
                    y: layout.space.right.y,
                    width: layout.space.right.width,
                    height: layout.space.right.height,
                },
            },
            extra: JsExtraLayoutInfo {
                system_type: match layout.extra.system_type {
                    strategy::SystemType::Win10 => "win10".to_string(),
                    strategy::SystemType::Win11 => "win11".to_string(),
                },
                is_centered: layout.extra.is_centered,
                is_light: layout.extra.is_light,
            },
        }
    }
}

pub(crate) fn take_valid_hwnd(hwnd_ptr: usize) -> Option<HWND> {
    let hwnd = HWND(hwnd_ptr as *mut c_void);
    if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        Some(hwnd)
    } else {
        warn!("无效 HWND (0x{hwnd_ptr:x})，跳过");
        None
    }
}

pub type VoidCallback = Arc<dyn Fn() + Send + Sync>;
pub type LayoutCallback = Arc<dyn Fn(JsTaskbarLayout) + Send + Sync>;

pub struct TaskbarService {
    inner: service::TaskbarService,
}

impl TaskbarService {
    pub fn new(callback: LayoutCallback) -> anyhow::Result<Self> {
        Ok(Self { inner: service::TaskbarService::new(callback)? })
    }
    pub fn embed_window_by_ptr(&self, hwnd_ptr: usize) {
        self.inner.embed_window_by_ptr(hwnd_ptr as f64);
    }
    pub fn update(&self, lyric_width: i32) {
        self.inner.update(lyric_width);
    }
    pub fn reinit(&self) {
        self.inner.reinit();
    }
    pub fn stop(&self) {
        self.inner.stop();
    }
}

pub struct UiaWatcher {
    inner: uia_watcher::UiaWatcher,
}
impl UiaWatcher {
    pub fn new(callback: VoidCallback) -> anyhow::Result<Self> {
        Ok(Self { inner: uia_watcher::UiaWatcher::new(Box::new(move || callback()))? })
    }
    pub fn stop(&mut self) {
        self.inner.stop();
    }
}

pub struct TrayWatcher {
    inner: tray_watcher::TrayWatcher,
}
impl TrayWatcher {
    pub fn new(callback: VoidCallback) -> anyhow::Result<Self> {
        Ok(Self { inner: tray_watcher::TrayWatcher::new(Box::new(move || callback()))? })
    }
    pub fn stop(&mut self) {
        self.inner.stop();
    }
}

pub struct TaskbarCreatedWatcher {
    inner: taskbar_created_watcher::TaskbarCreatedWatcher,
}
impl TaskbarCreatedWatcher {
    pub fn new(callback: VoidCallback) -> anyhow::Result<Self> {
        Ok(Self {
            inner: taskbar_created_watcher::TaskbarCreatedWatcher::new(Box::new(move || callback()))?,
        })
    }
    pub fn stop(&mut self) {
        self.inner.stop();
    }
}

pub struct RegistryWatcher {
    inner: registry_watcher::RegistryWatcher,
}
impl RegistryWatcher {
    pub fn new(sub_key: String, callback: VoidCallback) -> anyhow::Result<Self> {
        Ok(Self { inner: registry_watcher::RegistryWatcher::new(sub_key, callback)? })
    }
    pub fn stop(&self) {
        self.inner.stop();
    }
}
