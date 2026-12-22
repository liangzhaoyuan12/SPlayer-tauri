// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // WebKitGTK（Tauri 在 Linux 上的 WebView）默认不暴露 SharedArrayBuffer，
    // 即使页面已通过 COOP/COEP 进入跨源隔离状态也是如此，
    // 导致前端 checkIsolationSupport() 恒为 false、FFmpeg(WASM) 引擎被禁用。
    // 必须在 WebKit 创建 WebProcess 之前设置，因此放在进程启动最前面。
    #[cfg(target_os = "linux")]
    if std::env::var_os("JSC_useSharedArrayBuffer").is_none() {
        // SAFETY: 此刻尚未创建任何线程或子进程，设置环境变量安全。
        unsafe {
            std::env::set_var("JSC_useSharedArrayBuffer", "true");
        }
    }

    splayer_tauri_lib::run()
}
