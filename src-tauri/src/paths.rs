use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct AppPaths {
    pub user_data_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub log_file: PathBuf,
    pub config_file: PathBuf,
    pub webview_data_dir: PathBuf,
    pub dev: bool,
    pub resources_dir: PathBuf,
}

pub fn utc_date_string() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (secs / 86_400) as i64;
    // Howard Hinnant's civil_from_days algorithm
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

fn resolve_user_data_dir() -> PathBuf {
    if let Ok(portable) = env::var("PORTABLE_EXECUTABLE_DIR") {
        if !portable.trim().is_empty() {
            let dir = PathBuf::from(portable).join("UserData");
            let _ = fs::create_dir_all(&dir);
            return dir;
        }
    }
    if cfg!(target_os = "windows") {
        let base = env::var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| dirs_home().join("AppData").join("Roaming"));
        base.join("SPlayer")
    } else if cfg!(target_os = "macos") {
        dirs_home()
            .join("Library")
            .join("Application Support")
            .join("SPlayer")
    } else {
        let base = env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| dirs_home().join(".config"));
        base.join("SPlayer")
    }
}

pub fn dirs_home() -> PathBuf {
    if cfg!(target_os = "windows") {
        env::var("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."))
    } else {
        env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."))
    }
}

fn resolve_logs_dir(user_data: &Path, dev: bool) -> PathBuf {
    let base = if cfg!(target_os = "macos") {
        dirs_home()
            .join("Library")
            .join("Logs")
            .join("SPlayer")
    } else {
        user_data.join("logs")
    };
    if dev {
        user_data.join("logs").join("dev")
    } else {
        base
    }
}

impl AppPaths {
    pub fn new(resources_dir: PathBuf) -> Self {
        let dev = cfg!(debug_assertions);
        let user_data_dir = resolve_user_data_dir();
        let _ = fs::create_dir_all(&user_data_dir);
        let logs_dir = resolve_logs_dir(&user_data_dir, dev);
        let _ = fs::create_dir_all(&logs_dir);
        let log_file = logs_dir.join(format!("{}.log", utc_date_string()));
        let config_file = user_data_dir.join("config.json");
        let webview_data_dir = user_data_dir.join("WebViewData");
        let _ = fs::create_dir_all(&webview_data_dir);
        Self {
            user_data_dir,
            logs_dir,
            log_file,
            config_file,
            webview_data_dir,
            dev,
            resources_dir,
        }
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.user_data_dir.join("DataCache")
    }

    pub fn default_documents_dir(&self) -> PathBuf {
        dirs_home().join("Documents")
    }
    pub fn default_downloads_dir(&self) -> PathBuf {
        dirs_home().join("Downloads")
    }
    pub fn default_pictures_dir(&self) -> PathBuf {
        dirs_home().join("Pictures")
    }
    pub fn default_music_dir(&self) -> PathBuf {
        dirs_home().join("Music")
    }
    pub fn default_videos_dir(&self) -> PathBuf {
        dirs_home().join("Videos")
    }

    pub fn default_dir_by_type(&self, kind: &str) -> String {
        match kind {
            "documents" => self.default_documents_dir(),
            "downloads" => self.default_downloads_dir(),
            "pictures" => self.default_pictures_dir(),
            "music" => self.default_music_dir(),
            "videos" => self.default_videos_dir(),
            _ => self.default_downloads_dir(),
        }
        .to_string_lossy()
        .to_string()
    }
}

pub fn clean_old_logs(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let now = std::time::SystemTime::now();
    let keep = std::time::Duration::from_secs(30 * 24 * 60 * 60);
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        if let Ok(modified) = meta.modified() {
            if let Ok(age) = now.duration_since(modified) {
                if age > keep {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }
}

pub fn normalize_lexical(path: &std::path::Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut out = std::path::PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

pub const fn sidecar_port() -> u16 {
    25884
}
