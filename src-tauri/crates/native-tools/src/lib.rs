//! 适用于 `SPlayer` 的工具原生模块（Tauri/Rust 进程内版本）

mod analysis;
mod download;
mod scanner;

pub use analysis::*;
pub use download::*;
pub use scanner::*;

#[cfg(target_os = "windows")]
use windows::{core::w, Win32::UI::WindowsAndMessaging::RegisterWindowMessageW};

pub fn get_taskbar_created_message_id() -> u32 {
    #[cfg(target_os = "windows")]
    {
        unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
    }

    #[cfg(not(target_os = "windows"))]
    {
        0
    }
}
