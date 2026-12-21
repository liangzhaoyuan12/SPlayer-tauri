use serde_json::Value;
use tauri::AppHandle;

use crate::logger;

pub fn handle_send(app: &AppHandle, channel: &str, args: &[Value]) {
    let _ = app;
    let protocol = args
        .first()
        .and_then(|v| v.as_str())
        .unwrap_or("orpheus")
        .to_string();
    match channel {
        "register-protocol" => {
            #[cfg(target_os = "windows")]
            {
                use std::process::Command;
                let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                let base = format!("HKCU\\Software\\Classes\\{protocol}");
                let _ = Command::new("reg").args(["add", &base, "/ve", "/d", &protocol, "/f"]).status();
                let _ = Command::new("reg").args(["add", &base, "/v", "URL Protocol", "/d", "", "/f"]).status();
                let _ = Command::new("reg")
                    .args(["add", &format!("{base}\\shell\\open\\command"), "/ve", "/d", &format!("\"{}\" \"%1\"", exe), "/f"])
                    .status();
            }
            #[cfg(target_os = "macos")]
            {
                let _ = tauri_plugin_deep_link::DeepLinkExt::deep_link(app).register(&protocol);
            }
            #[cfg(target_os = "linux")]
            {
                let _ = std::process::Command::new("xdg-mime")
                    .args(["default", "splayer.desktop", &format!("x-scheme-handler/{protocol}")])
                    .status();
            }
            logger::info("process", &format!("Registered custom protocol {protocol}"));
        }
        "unregister-protocol" => {
            #[cfg(target_os = "windows")]
            {
                use std::process::Command;
                let base = format!("HKCU\\Software\\Classes\\{protocol}");
                let _ = Command::new("reg").args(["delete", &base, "/f"]).status();
            }
            #[cfg(target_os = "macos")]
            {
                let _ = tauri_plugin_deep_link::DeepLinkExt::deep_link(app).unregister(&protocol);
            }
            logger::info("process", &format!("Unregistered custom protocol {protocol}"));
        }
        _ => {}
    }
}
