use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;


#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MusicTrack {
    pub id: String,
    pub path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: f64,
    pub cover: Option<String>,
    pub mtime: f64,
    pub size: i64,
    pub bitrate: Option<f64>,
    pub track_number: Option<i32>,
}

pub struct LocalMusicService {
    db_path: Mutex<PathBuf>,
    json_path: Mutex<PathBuf>,
    cover_dir: Mutex<PathBuf>,
    is_refreshing: AtomicBool,
    initialized: Mutex<bool>,
}

impl LocalMusicService {
    pub fn new() -> Self {
        Self {
            db_path: Mutex::new(PathBuf::new()),
            json_path: Mutex::new(PathBuf::new()),
            cover_dir: Mutex::new(PathBuf::new()),
            is_refreshing: AtomicBool::new(false),
            initialized: Mutex::new(false),
        }
    }

    pub fn configure(&self, cache_path: &Path) {
        let local = cache_path.join("local-data");
        *self.db_path.lock().unwrap() = local.join("library.db");
        *self.json_path.lock().unwrap() = local.join("library.json");
        *self.cover_dir.lock().unwrap() = local.join("covers");
    }

    pub fn codir(&self) -> PathBuf {
        self.cover_dir.lock().unwrap().clone()
    }

    fn ensure_initialized(&self) -> Result<(), String> {
        let db_path = self.db_path.lock().unwrap().clone();
        if db_path.as_os_str().is_empty() {
            return Ok(());
        }
        let cover_dir = self.cover_dir.lock().unwrap().clone();
        fs::create_dir_all(&cover_dir).map_err(|e| e.to_string())?;
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        if *self.initialized.lock().unwrap() && db_path.exists() {
            // 检查路径是否变更
            let meta_ok = fs::metadata(&db_path).is_ok();
            if meta_ok {
                return Ok(());
            }
        }
        let conn = Connection::open(&db_path).map_err(|e| e.to_string())?;
        conn.pragma_update(None, "journal_mode", "WAL").ok();
        conn.pragma_update(None, "synchronous", "NORMAL").ok();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS tracks (
                id TEXT PRIMARY KEY,
                path TEXT NOT NULL UNIQUE,
                title TEXT,
                artist TEXT,
                album TEXT,
                duration REAL,
                cover TEXT,
                mtime REAL,
                size INTEGER,
                bitrate REAL,
                track_number INTEGER
            );
            CREATE TABLE IF NOT EXISTS audio_analysis (
                path TEXT PRIMARY KEY,
                data TEXT NOT NULL,
                mtime REAL,
                size INTEGER
            );
            CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);
            CREATE INDEX IF NOT EXISTS idx_tracks_artist ON tracks (artist);
            CREATE INDEX IF NOT EXISTS idx_tracks_album ON tracks (album);",
        )
        .map_err(|e| e.to_string())?;
        drop(conn);
        self.migrate_from_json_if_needed(&db_path)?;
        *self.initialized.lock().unwrap() = true;
        Ok(())
    }

    fn migrate_from_json_if_needed(&self, db_path: &Path) -> Result<(), String> {
        let json_path = self.json_path.lock().unwrap().clone();
        let conn = Connection::open(db_path).map_err(|e| e.to_string())?;
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))
            .unwrap_or(0);
        if count > 0 || !json_path.exists() {
            return Ok(());
        }
        if let Ok(text) = fs::read_to_string(&json_path) {
            if let Ok(parsed) = serde_json::from_str::<Value>(&text) {
                if let Some(tracks) = parsed.get("tracks").and_then(|t| t.as_object()) {
                    for (_, t) in tracks {
                        if let Ok(track) = serde_json::from_value::<MusicTrack>(t.clone()) {
                            let _ = insert_track(&conn, &track);
                        }
                    }
                }
            }
            let bak = json_path.with_extension("json.bak");
            let _ = fs::rename(&json_path, bak);
        }
        Ok(())
    }

    pub fn get_analysis(&self, key: &str) -> Option<(String, f64, i64)> {
        let _ = self.ensure_initialized();
        let db_path = self.db_path.lock().unwrap().clone();
        let conn = Connection::open(&db_path).ok()?;
        conn.query_row(
            "SELECT data, mtime, size FROM audio_analysis WHERE path = ?1",
            params![key],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?, row.get::<_, i64>(2)?)),
        )
        .ok()
    }

    pub fn save_analysis(&self, key: &str, data: &str, mtime: f64, size: i64) {
        let _ = self.ensure_initialized();
        let db_path = self.db_path.lock().unwrap().clone();
        if let Ok(conn) = Connection::open(&db_path) {
            let _ = conn.execute(
                "INSERT OR REPLACE INTO audio_analysis (path, data, mtime, size) VALUES (?1,?2,?3,?4)",
                params![key, data, mtime, size],
            );
        }
    }

    pub fn get_all_tracks(&self) -> Vec<MusicTrack> {
        let _ = self.ensure_initialized();
        let db_path = self.db_path.lock().unwrap().clone();
        let Ok(conn) = Connection::open(&db_path) else { return vec![] };
        let Ok(mut stmt) = conn.prepare("SELECT id, path, title, artist, album, duration, cover, mtime, size, bitrate, track_number FROM tracks") else { return vec![] };
        let rows = stmt.query_map([], row_to_track).ok();
        rows.map(|r| r.flatten().collect()).unwrap_or_default()
    }

    pub fn get_tracks_in_path(&self, dir_path: &str) -> Vec<MusicTrack> {
        let _ = self.ensure_initialized();
        let db_path = self.db_path.lock().unwrap().clone();
        let Ok(conn) = Connection::open(&db_path) else { return vec![] };
        let path_with_sep = if dir_path.ends_with('/') || dir_path.ends_with('\\') {
            dir_path.to_string()
        } else {
            format!("{dir_path}/")
        };
        let unix_base = path_with_sep.replace('\\', "/");
        let win_base = path_with_sep.replace('/', "\\");
        let escape_like = |s: &str| {
            s.replace('^', "^^")
                .replace('%', "^%")
                .replace('_', "^_")
        };
        let unix_path = format!("{}%", escape_like(&unix_base));
        let win_path = format!("{}%", escape_like(&win_base));
        let Ok(mut stmt) = conn.prepare("SELECT id, path, title, artist, album, duration, cover, mtime, size, bitrate, track_number FROM tracks WHERE path LIKE ?1 ESCAPE '^' OR path LIKE ?2 ESCAPE '^'") else { return vec![] };
        let rows = stmt.query_map(params![unix_path, win_path], row_to_track).ok();
        rows.map(|r| r.flatten().collect()).unwrap_or_default()
    }

    /// 扫描目录，按原语义返回全部曲目（ignore_delete=false）或仅该目录曲目
    pub fn scan(
        &self,
        dir_paths: &[String],
        ignore_delete: bool,
        on_progress: Option<Box<dyn Fn(i64, i64) + Send + Sync>>,
        on_batch: Option<Box<dyn Fn(Vec<MusicTrack>) + Send + Sync>>,
    ) -> Result<Vec<MusicTrack>, String> {
        if self.is_refreshing.swap(true, Ordering::SeqCst) {
            return Err("SCAN_IN_PROGRESS".into());
        }
        let result = (|| -> Result<Vec<MusicTrack>, String> {
            self.ensure_initialized()?;
            let db_path = self.db_path.lock().unwrap().clone();
            let cover_dir = self.cover_dir.lock().unwrap().clone();
            if dir_paths.is_empty() {
                if !ignore_delete {
                    if let Ok(conn) = Connection::open(&db_path) {
                        let _ = conn.execute("DELETE FROM tracks", []);
                        let _ = conn.execute("VACUUM", []);
                    }
                }
                return Ok(self.get_all_tracks());
            }
            let db_path_cb = db_path.clone();
            let on_progress = Arc::new(on_progress);
            let on_batch = Arc::new(on_batch);
            let op = on_progress.clone();
            let ob = on_batch.clone();
            let ignore_del = ignore_delete;
            native_tools::scan_music_library(
                db_path.to_string_lossy().to_string(),
                dir_paths.to_vec(),
                cover_dir.to_string_lossy().to_string(),
                Arc::new(move |event| match event.event.as_str() {
                    "progress" => {
                        if let (Some(p), Some(cb)) = (&event.progress, op.as_ref()) {
                            cb(p.current as i64, p.total as i64);
                        }
                    }
                    "batch" => {
                        if let Some(tracks) = event.tracks {
                            if let Ok(conn) = Connection::open(&db_path_cb) {
                                let _ = conn.execute_batch("BEGIN");
                                for t in &tracks {
                                    let mt = MusicTrack {
                                        id: t.id.clone(),
                                        path: t.path.clone(),
                                        title: t.title.clone(),
                                        artist: t.artist.clone(),
                                        album: t.album.clone(),
                                        duration: t.duration,
                                        cover: t.cover.clone(),
                                        mtime: t.mtime,
                                        size: t.size,
                                        bitrate: Some(t.bitrate),
                                        track_number: t.track_number,
                                    };
                                    let _ = insert_track(&conn, &mt);
                                }
                                let _ = conn.execute_batch("COMMIT");
                            }
                            if let Some(cb) = ob.as_ref() {
                                let converted: Vec<MusicTrack> = tracks
                                    .into_iter()
                                    .map(|t| MusicTrack {
                                        id: t.id,
                                        path: t.path,
                                        title: t.title,
                                        artist: t.artist,
                                        album: t.album,
                                        duration: t.duration,
                                        cover: t.cover,
                                        mtime: t.mtime,
                                        size: t.size,
                                        bitrate: Some(t.bitrate),
                                        track_number: t.track_number,
                                    })
                                    .collect();
                                cb(converted);
                            }
                        }
                    }
                    "end" => {
                        if !ignore_del {
                            if let (Some(paths), Ok(conn)) = (event.deleted_paths, Connection::open(&db_path_cb)) {
                                for p in paths {
                                    let _ = conn.execute("DELETE FROM tracks WHERE path = ?1", params![p]);
                                }
                            }
                        }
                    }
                    _ => {}
                }),
            )
            .map_err(|e| e.to_string())?;
            if ignore_delete {
                Ok(self.get_tracks_in_path(&dir_paths[0]))
            } else {
                Ok(self.get_all_tracks())
            }
        })();
        self.is_refreshing.store(false, Ordering::SeqCst);
        result
    }
}

fn row_to_track(row: &rusqlite::Row) -> rusqlite::Result<MusicTrack> {
    Ok(MusicTrack {
        id: row.get(0)?,
        path: row.get(1)?,
        title: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
        artist: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
        album: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
        duration: row.get::<_, Option<f64>>(5)?.unwrap_or(0.0),
        cover: row.get(6)?,
        mtime: row.get::<_, Option<f64>>(7)?.unwrap_or(0.0),
        size: row.get::<_, Option<i64>>(8)?.unwrap_or(0),
        bitrate: row.get(9)?,
        track_number: row.get(10)?,
    })
}

fn insert_track(conn: &Connection, t: &MusicTrack) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO tracks (id, path, title, artist, album, duration, cover, mtime, size, bitrate, track_number) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![
            t.id,
            t.path,
            t.title,
            t.artist,
            t.album,
            t.duration,
            t.cover,
            t.mtime,
            t.size,
            t.bitrate,
            t.track_number
        ],
    )?;
    Ok(())
}

pub fn process_music_list(tracks: Vec<MusicTrack>, cover_dir: &Path) -> Vec<Value> {
    tracks
        .into_iter()
        .map(|track| {
            let cover = track.cover.as_ref().map(|c| {
                let full = cover_dir.join(c);
                splayer_server::media_url(
                    "local-file",
                    &format!("path={}", urlencoding::encode(&full.to_string_lossy())),
                )
            });
            json!({
                "id": track.id,
                "path": track.path,
                "title": track.title,
                "artist": track.artist,
                "album": track.album,
                "duration": track.duration,
                "cover": cover,
                "mtime": track.mtime,
                "size": track.size,
                "bitrate": track.bitrate,
                "track_number": track.track_number,
                "trackNumber": track.track_number,
                "name": track.title,
                "quality": track.bitrate.unwrap_or(0.0)
            })
        })
        .collect()
}

mod urlencoding {
    pub fn encode(s: &str) -> String {
        let mut out = String::new();
        for b in s.bytes() {
            let c = b as char;
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~') {
                out.push(c);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out
    }
}

#[allow(dead_code)]
pub fn tracks_from_value_map(map: &HashMap<String, Value>) -> Vec<MusicTrack> {
    map.values()
        .filter_map(|v| serde_json::from_value(v.clone()).ok())
        .collect()
}
use std::sync::Mutex;
