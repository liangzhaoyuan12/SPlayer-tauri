use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tauri::AppHandle;

use crate::paths::AppPaths;
use crate::services::cache::CacheService;
use crate::services::local_db::LocalMusicService;
use crate::services::mpv::MpvService;
use crate::services::shortcut::ShortcutService;
use crate::services::socket::SocketClient;
use crate::store::Store;

pub struct TrayState {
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

impl Default for TrayState {
    fn default() -> Self {
        Self {
            play_name: "未播放歌曲".into(),
            play_state: "pause".into(),
            like_song: false,
            shuffle_mode: "off".into(),
            repeat_mode: "list".into(),
            desktop_lyric_show: false,
            desktop_lyric_lock: false,
            taskbar_lyric_show: false,
            is_light: false,
            current_song_title: None,
        }
    }
}

pub struct LyricState {
    pub is_locked: bool,
    pub move_handler_bound: bool,
}

pub struct AppState {
    pub paths: AppPaths,
    pub store: Mutex<Store>,
    pub bridge_url: Mutex<String>,
    pub bridge_token: String,
    pub sidecar_port: u16,
    pub sidecar_child: Mutex<Option<Child>>,
    pub mpv: Arc<MpvService>,
    pub cache: Arc<CacheService>,
    pub local_music: Arc<LocalMusicService>,
    pub socket: SocketClient,
    pub shortcut: Arc<ShortcutService>,
    pub downloads: Mutex<HashMap<String, Arc<native_tools::DownloadTask>>>,
    pub local_scan_events: Arc<Mutex<Option<Box<dyn Fn(String, Value) + Send + Sync>>>>,
    pub analysis_inflight: Mutex<HashMap<String, Arc<tokio::sync::OnceCell<Value>>>>,
    pub track_waiters: Mutex<Vec<std::sync::mpsc::Sender<Value>>>,
    pub quitting: AtomicBool,
    pub protocol_processed: AtomicBool,
    pub first_launch: AtomicBool,
    pub prevent_sleep: AtomicBool,
    pub prevent_sleep_child: Mutex<Option<std::process::Child>>,
    pub tray: Mutex<TrayState>,
    pub lyric_state: Mutex<LyricState>,
    pub login_task: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    pub progress: Mutex<(f64, String)>,
    pub current_play_state: Mutex<bool>,
    pub current_like_song: AtomicBool,
    pub mac_lyric_enabled: AtomicBool,
    pub mac_lyric_lines: Mutex<Vec<Value>>,
    pub mac_is_playing: AtomicBool,
    pub mac_current_time: Mutex<f64>,
    pub mac_offset: Mutex<f64>,
    pub mac_last_update_time: Mutex<std::time::Instant>,
    pub mac_last_lyric_index: Mutex<i32>,
    pub mac_timer: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    pub mac_timer_running: AtomicBool,
    pub ws_auto_started: AtomicBool,
}

impl AppState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        app: &AppHandle,
        paths: AppPaths,
        store: Store,
        bridge_token: String,
        sidecar_port: u16,
    ) -> Self {
        let mpv = MpvService::new(&paths.user_data_dir);
        mpv.set_app(app.clone());
        let local_music = Arc::new(LocalMusicService::new());
        let cache_path = store
            .get("cachePath")
            .and_then(|v| v.as_str().map(|s| PathBuf::from(s)))
            .unwrap_or_else(|| paths.user_data_dir.join("DataCache"));
        local_music.configure(&cache_path);
        let initial_lock = store
            .get("lyric.config.isLock")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mac_enabled = store
            .get("macos.statusBarLyric.enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let _ = app;
        Self {
            paths,
            store: Mutex::new(store),
            bridge_url: Mutex::new(String::new()),
            bridge_token,
            sidecar_port,
            sidecar_child: Mutex::new(None),
            mpv,
            cache: Arc::new(CacheService::new()),
            local_music,
            socket: SocketClient::new(),
            shortcut: Arc::new(ShortcutService::new()),
            downloads: Mutex::new(HashMap::new()),
            local_scan_events: Arc::new(Mutex::new(None)),
            analysis_inflight: Mutex::new(HashMap::new()),
            track_waiters: Mutex::new(Vec::new()),
            quitting: AtomicBool::new(false),
            protocol_processed: AtomicBool::new(false),
            first_launch: AtomicBool::new(true),
            prevent_sleep: AtomicBool::new(false),
            prevent_sleep_child: Mutex::new(None),
            tray: Mutex::new(TrayState::default()),
            lyric_state: Mutex::new(LyricState {
                is_locked: initial_lock,
                move_handler_bound: false,
            }),
            login_task: Mutex::new(None),
            progress: Mutex::new((-1.0, "normal".into())),
            current_play_state: Mutex::new(false),
            current_like_song: AtomicBool::new(false),
            mac_lyric_enabled: AtomicBool::new(mac_enabled),
            mac_lyric_lines: Mutex::new(Vec::new()),
            mac_is_playing: AtomicBool::new(false),
            mac_current_time: Mutex::new(0.0),
            mac_offset: Mutex::new(0.0),
            mac_last_update_time: Mutex::new(std::time::Instant::now()),
            mac_last_lyric_index: Mutex::new(-1),
            mac_timer: Mutex::new(None),
            mac_timer_running: AtomicBool::new(false),
            ws_auto_started: AtomicBool::new(false),
        }
    }

    pub fn is_quitting(&self) -> bool {
        self.quitting.load(Ordering::SeqCst)
    }

    pub fn set_quitting(&self, val: bool) {
        self.quitting.store(val, Ordering::SeqCst);
    }

    pub fn store_get(&self, key: &str) -> Option<Value> {
        self.store.lock().unwrap().get(key)
    }

    pub fn store_set(&self, key: &str, value: Value) {
        self.store.lock().unwrap().set(key, value);
    }

    pub fn origin(&self) -> String {
        if self.paths.dev {
            "http://localhost:14558".into()
        } else {
            format!("http://localhost:{}", self.sidecar_port)
        }
    }
}
