use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static LOG_FILE: OnceLock<Mutex<PathBuf>> = OnceLock::new();

pub fn init_logger(log_dir: &std::path::Path, dev: bool) {
    let date = crate::paths::utc_date_string();
    let log_file = log_dir.join(format!("{date}.log"));
    let _ = fs::create_dir_all(log_dir);
    let _ = LOG_FILE.set(Mutex::new(log_file));
    crate::paths::clean_old_logs(log_dir);
    if dev {
        info("process", "🚀 SPlayer Tauri dev startup");
    } else {
        info("process", "🚀 SPlayer Tauri startup");
    }
}

fn write_line(scope: &str, level: &str, message: &str) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let millis = now.subsec_millis();
    let date = crate::paths::utc_date_string();
    let line = format!(
        "[{}T{}.{:03}Z] [{}] [{}] {}",
        date,
        format_hms(secs),
        millis,
        scope,
        level,
        message
    );
    // console output
    println!("{line}");
    // file output only info and above
    if level == "error" || level == "warn" || level == "info" || level == "log" {
        if let Some(lock) = LOG_FILE.get() {
            if let Ok(path) = lock.lock() {
                // rotate if over 2MB
                if let Ok(meta) = fs::metadata(&*path) {
                    if meta.len() > 2 * 1024 * 1024 {
                        let old = path.with_extension("log.old");
                        let _ = fs::rename(&*path, &old);
                    }
                }
                let today = crate::paths::utc_date_string();
                let mut target = path.clone();
                if let Some(parent) = path.parent() {
                    let current_name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or_default();
                    if !current_name.starts_with(&today) {
                        target = parent.join(format!("{today}.log"));
                        if let Ok(mut guard) = lock.lock() {
                            *guard = target.clone();
                        }
                    }
                }
                if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&target) {
                    let _ = writeln!(file, "{line}");
                }
            }
        }
    }
}

fn format_hms(total_secs: u64) -> String {
    let s = total_secs % 86_400;
    let h = s / 3600;
    let m = (s % 3600) / 60;
    let sec = s % 60;
    format!("{h:02}:{m:02}:{sec:02}")
}

pub fn info(scope: &str, message: &str) {
    write_line(scope, "info", message);
}
pub fn warn(scope: &str, message: &str) {
    write_line(scope, "warn", message);
}
pub fn error(scope: &str, message: &str) {
    write_line(scope, "error", message);
}
pub fn log(scope: &str, message: &str) {
    write_line(scope, "log", message);
}
pub fn debug(scope: &str, message: &str) {
    write_line(scope, "debug", message);
}
