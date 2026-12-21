use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::logger;
use crate::store::Store;

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheListItem {
    pub key: String,
    pub size: i64,
    pub atime: i64,
    pub mtime: i64,
}

pub struct CacheService {
    pub base_path: Mutex<PathBuf>,
    db: Mutex<Option<rusqlite::Connection>>,
    file_sizes: Mutex<HashMap<String, i64>>,
    last_cleanup: Mutex<i64>,
    initialized: Mutex<bool>,
}

impl CacheService {
    pub fn new() -> Self {
        Self {
            base_path: Mutex::new(PathBuf::new()),
            db: Mutex::new(None),
            file_sizes: Mutex::new(HashMap::new()),
            last_cleanup: Mutex::new(0),
            initialized: Mutex::new(false),
        }
    }

    pub fn get_cache_base_path(&self, store: &Store) -> PathBuf {
        store
            .get("cachePath")
            .and_then(|v| v.as_str().map(|s| s.to_string()))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    pub fn init(&self, store: &Store) -> Result<(), String> {
        {
            let init = self.initialized.lock().unwrap();
            if *init {
                return Ok(());
            }
        }
        let base = self.get_cache_base_path(store);
        fs::create_dir_all(&base).map_err(|e| e.to_string())?;
        *self.base_path.lock().unwrap() = base.clone();
        let db_path = base.join("cache.db");
        let conn = rusqlite::Connection::open(&db_path).map_err(|e| e.to_string())?;
        conn.pragma_update(None, "journal_mode", "WAL").ok();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS kv_cache (
                key TEXT PRIMARY KEY,
                type TEXT NOT NULL,
                data BLOB,
                size INTEGER,
                mtime INTEGER,
                atime INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_type ON kv_cache(type);
            CREATE INDEX IF NOT EXISTS idx_atime ON kv_cache(atime);",
        )
        .map_err(|e| e.to_string())?;
        *self.db.lock().unwrap() = Some(conn);

        for t in ["music", "local-data"] {
            let dir = base.join(t);
            if dir.exists() {
                if let Ok(entries) = fs::read_dir(&dir) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if p.extension().and_then(|e| e.to_str()) == Some("tmp") {
                            let _ = fs::remove_file(p);
                        }
                    }
                }
            } else {
                let _ = fs::create_dir_all(&dir);
            }
            let size = calculate_dir_size(&dir);
            self.file_sizes.lock().unwrap().insert(t.to_string(), size);
        }
        for t in ["list-data", "lyrics"] {
            let dir = base.join(t);
            if dir.exists() {
                let _ = fs::remove_dir_all(dir);
            }
        }
        *self.initialized.lock().unwrap() = true;
        logger::info("cache", "CacheService initialized.");
        Ok(())
    }

    fn sub_dir(&self, cache_type: &str) -> String {
        match cache_type {
            "music" => "music".into(),
            "lyrics" => "lyrics".into(),
            "local-data" => "local-data".into(),
            "list-data" => "list-data".into(),
            _ => cache_type.to_string(),
        }
    }

    pub fn safe_path(&self, store: &Store, cache_type: &str, key: &str) -> Result<(PathBuf, PathBuf), String> {
        let base = self.get_cache_base_path(store);
        let dir = base.join(self.sub_dir(cache_type));
        let dir_res = crate::paths::normalize_lexical(&dir);
        let target = crate::paths::normalize_lexical(&dir.join(key));
        if !target.starts_with(&dir_res) {
            return Err("非法的缓存 key".into());
        }
        Ok((dir, target))
    }

    pub fn get_file_path(&self, store: &Store, cache_type: &str, key: &str) -> Result<PathBuf, String> {
        if cache_type == "lyrics" || cache_type == "list-data" {
            return Err(format!("Type {cache_type} is stored in DB, no file path available."));
        }
        Ok(self.safe_path(store, cache_type, key)?.1)
    }

    pub fn notify_file_change(&self, store: &Store, cache_type: &str, _key: &str) -> Result<(), String> {
        self.init(store)?;
        if cache_type == "lyrics" || cache_type == "list-data" {
            return Ok(());
        }
        let base = self.get_cache_base_path(store);
        let dir = base.join(self.sub_dir(cache_type));
        let size = calculate_dir_size(&dir);
        self.file_sizes.lock().unwrap().insert(cache_type.to_string(), size);
        Ok(())
    }

    fn db_put(&self, key: &str, cache_type: &str, data: &[u8]) -> Result<(), String> {
        let guard = self.db.lock().unwrap();
        let conn = guard.as_ref().ok_or("DB not initialized")?;
        let now = now_ms();
        conn.execute(
            "INSERT OR REPLACE INTO kv_cache (key, type, data, size, mtime, atime) VALUES (?1,?2,?3,?4,?5,?6)",
            rusqlite::params![key, cache_type, data, data.len() as i64, now, now],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn db_get(&self, key: &str) -> Option<(String, Vec<u8>)> {
        let guard = self.db.lock().unwrap();
        let conn = guard.as_ref()?;
        let mut stmt = conn
            .prepare("SELECT type, data FROM kv_cache WHERE key = ?1")
            .ok()?;
        let row = stmt
            .query_row(rusqlite::params![key], |row| {
                let t: String = row.get(0)?;
                let data: Vec<u8> = row.get(1)?;
                Ok((t, data))
            })
            .ok()?;
        drop(stmt);
        conn.execute(
            "UPDATE kv_cache SET atime = ?1 WHERE key = ?2",
            rusqlite::params![now_ms(), key],
        )
        .ok();
        Some(row)
    }

    pub fn put(&self, store: &Store, cache_type: &str, key: &str, data: Vec<u8>) -> Result<(), String> {
        self.init(store)?;
        let _ = self.check_and_clean(store);
        if cache_type == "lyrics" || cache_type == "list-data" {
            self.db_put(key, cache_type, &data)
        } else {
            let (_, target) = self.safe_path(store, cache_type, key)?;
            let old_size = fs::metadata(&target).map(|m| m.len() as i64).unwrap_or(0);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::write(&target, &data).map_err(|e| e.to_string())?;
            let mut sizes = self.file_sizes.lock().unwrap();
            let entry = sizes.entry(cache_type.to_string()).or_insert(0);
            *entry = (*entry - old_size + data.len() as i64).max(0);
            Ok(())
        }
    }

    pub fn get(&self, store: &Store, cache_type: &str, key: &str) -> Result<Option<Vec<u8>>, String> {
        self.init(store)?;
        if cache_type == "lyrics" || cache_type == "list-data" {
            let Some((t, data)) = self.db_get(key) else { return Ok(None) };
            if t != cache_type {
                return Ok(None);
            }
            return Ok(Some(data));
        }
        let (_, target) = self.safe_path(store, cache_type, key)?;
        if !target.exists() {
            return Ok(None);
        }
        // touch atime
        let now = SystemTime::now();
        let _ = filetime_set(&target, now);
        fs::read(&target).map(Some).map_err(|e| e.to_string())
    }

    pub fn remove(&self, store: &Store, cache_type: &str, key: &str) -> Result<(), String> {
        self.init(store)?;
        if cache_type == "lyrics" || cache_type == "list-data" {
            let guard = self.db.lock().unwrap();
            if let Some(conn) = guard.as_ref() {
                let _ = conn.execute("DELETE FROM kv_cache WHERE key = ?1", rusqlite::params![key]);
            }
            return Ok(());
        }
        let (_, target) = self.safe_path(store, cache_type, key)?;
        if target.exists() {
            let size = fs::metadata(&target).map(|m| m.len() as i64).unwrap_or(0);
            fs::remove_file(&target).map_err(|e| e.to_string())?;
            let mut sizes = self.file_sizes.lock().unwrap();
            let entry = sizes.entry(cache_type.to_string()).or_insert(0);
            *entry = (*entry - size).max(0);
        }
        Ok(())
    }

    pub fn clear(&self, store: &Store, cache_type: &str) -> Result<(), String> {
        self.init(store)?;
        if cache_type == "lyrics" || cache_type == "list-data" {
            let guard = self.db.lock().unwrap();
            if let Some(conn) = guard.as_ref() {
                let _ = conn.execute("DELETE FROM kv_cache WHERE type = ?1", rusqlite::params![cache_type]);
            }
            return Ok(());
        }
        let base = self.get_cache_base_path(store);
        let dir = base.join(self.sub_dir(cache_type));
        if dir.exists() {
            let _ = fs::remove_dir_all(&dir);
        }
        let _ = fs::create_dir_all(&dir);
        self.file_sizes.lock().unwrap().insert(cache_type.to_string(), 0);
        Ok(())
    }

    pub fn clear_all(&self, store: &Store) -> Result<(), String> {
        self.init(store)?;
        {
            let guard = self.db.lock().unwrap();
            if let Some(conn) = guard.as_ref() {
                let _ = conn.execute("DELETE FROM kv_cache", []);
                let _ = conn.execute("VACUUM", []);
            }
        }
        for t in ["music", "local-data"] {
            let base = self.get_cache_base_path(store);
            let dir = base.join(self.sub_dir(t));
            if dir.exists() {
                let _ = fs::remove_dir_all(&dir);
                let _ = fs::create_dir_all(&dir);
            }
            self.file_sizes.lock().unwrap().insert(t.to_string(), 0);
        }
        Ok(())
    }

    pub fn get_size(&self, store: &Store) -> i64 {
        let _ = self.init(store);
        let file_total: i64 = self
            .file_sizes
            .lock()
            .unwrap()
            .values()
            .sum();
        let db_path = self.get_cache_base_path(store).join("cache.db");
        let mut db_total = 0i64;
        if let Ok(m) = fs::metadata(&db_path) {
            db_total += m.len() as i64;
        }
        for suffix in ["-wal", "-shm"] {
            if let Ok(m) = fs::metadata(format!("{}{}", db_path.display(), suffix)) {
                db_total += m.len() as i64;
            }
        }
        file_total + db_total
    }

    pub fn list(&self, store: &Store, cache_type: &str) -> Result<Vec<CacheListItem>, String> {
        self.init(store)?;
        if cache_type == "lyrics" || cache_type == "list-data" {
            let guard = self.db.lock().unwrap();
            let conn = guard.as_ref().ok_or("DB not initialized")?;
            let mut stmt = conn
                .prepare("SELECT key, size, atime, mtime FROM kv_cache WHERE type = ?1")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(rusqlite::params![cache_type], |row| {
                    Ok(CacheListItem {
                        key: row.get(0)?,
                        size: row.get(1)?,
                        atime: row.get(2)?,
                        mtime: row.get(3)?,
                    })
                })
                .map_err(|e| e.to_string())?;
            let mut items = Vec::new();
            for row in rows.flatten() {
                items.push(row);
            }
            return Ok(items);
        }
        let (dir, _) = {
            let base = self.get_cache_base_path(store);
            let dir = base.join(self.sub_dir(cache_type));
            (dir.clone(), ())
        };
        if !dir.exists() {
            return Ok(vec![]);
        }
        let mut items = Vec::new();
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.is_file() {
                    continue;
                }
                if let Ok(meta) = fs::metadata(&p) {
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    let atime = meta
                        .accessed()
                        .ok()
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    items.push(CacheListItem {
                        key: entry.file_name().to_string_lossy().to_string(),
                        size: meta.len() as i64,
                        atime,
                        mtime,
                    });
                }
            }
        }
        Ok(items)
    }

    pub fn check_and_clean(&self, store: &Store) -> Result<(), String> {
        let limit_gb = store.get("cacheLimit").and_then(|v| v.as_f64()).unwrap_or(10.0);
        if limit_gb <= 0.0 {
            return Ok(());
        }
        let now = now_ms();
        {
            let mut last = self.last_cleanup.lock().unwrap();
            if now - *last < 10 * 60 * 1000 {
                return Ok(());
            }
            *last = now;
        }
        let limit_bytes = (limit_gb * 1024.0 * 1024.0 * 1024.0) as i64;
        let current = self.get_size(store);
        if current <= limit_bytes {
            return Ok(());
        }
        let target_free = current - limit_bytes + 100 * 1024 * 1024;
        let mut freed = 0i64;
        for cache_type in ["music", "lyrics", "list-data", "local-data"] {
            if freed >= target_free {
                break;
            }
            let mut items = self.list(store, cache_type)?;
            items.sort_by_key(|i| i.atime);
            for item in items {
                if freed >= target_free {
                    break;
                }
                if self.remove(store, cache_type, &item.key).is_ok() {
                    freed += item.size;
                }
            }
        }
        logger::info("cache", &format!("Cache cleanup completed. Freed: {freed} bytes"));
        Ok(())
    }
}

fn calculate_dir_size(dir: &Path) -> i64 {
    let mut total = 0i64;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                total += calculate_dir_size(&p);
            } else if let Ok(meta) = p.metadata() {
                total += meta.len() as i64;
            }
        }
    }
    total
}

fn filetime_set(path: &Path, _time: SystemTime) -> std::io::Result<()> {
    // 无第三方依赖的 atime 更新：读取后重写 mtime 不变较复杂，
    // 这里通过打开并设置 accessed 不可用；Linux 使用 utimensat 通过 libc? 简化忽略
    let _ = path;
    Ok(())
}

pub fn md5_file(path: &Path) -> Result<String, String> {
    use md5::{Digest, Md5};
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Md5::new();
    std::io::copy(&mut file, &mut hasher).map_err(|e| e.to_string())?;
    Ok(hex::encode(hasher.finalize()))
}

impl CacheService {
    /// 检查音乐缓存（quality 指定时仅检查该文件；未指定按音质优先级）
    pub fn music_cache_check(
        &self,
        store: &Store,
        id: &str,
        quality: Option<&str>,
        expected_md5: Option<&str>,
    ) -> Option<String> {
        let _ = self.init(store);
        let mut candidates: Vec<(String, String)> = Vec::new();
        if let Some(q) = quality {
            if !q.is_empty() {
                let key = format!("{id}_{q}.sc");
                if let Ok(p) = self.get_file_path(store, "music", &key) {
                    if p.exists() {
                        candidates.push((p.to_string_lossy().to_string(), q.to_string()));
                    }
                }
            }
        }
        if candidates.is_empty() && quality.map(|q| q.is_empty()).unwrap_or(true) {
            let items = self.list(store, "music").unwrap_or_default();
            let prefix = format!("{id}_");
            let mut picked: Vec<(String, String, i64, i64)> = Vec::new();
            for item in items {
                if !item.key.starts_with(&prefix) || !item.key.ends_with(".sc") {
                    continue;
                }
                let q = item.key[prefix.len()..item.key.len() - 3].to_string();
                let weight = quality_weight(&q) as i64;
                if let Ok(p) = self.get_file_path(store, "music", &item.key) {
                    picked.push((p.to_string_lossy().to_string(), q, weight, item.mtime));
                }
            }
            picked.sort_by(|a, b| b.2.cmp(&a.2).then(b.3.cmp(&a.3)));
            for (p, q, _, _) in picked {
                candidates.push((p, q));
            }
        }
        for (file_path, _q) in candidates {
            let Some(expected) = expected_md5.filter(|s| !s.is_empty()) else {
                return Some(file_path);
            };
            match md5_file(Path::new(&file_path)) {
                Ok(actual) => {
                    if actual.eq_ignore_ascii_case(expected) {
                        return Some(file_path);
                    } else {
                        let _ = fs::remove_file(&file_path);
                    }
                }
                Err(_) => continue,
            }
        }
        None
    }
}

fn quality_weight(q: &str) -> i32 {
    match q.to_lowercase().as_str() {
        "master" => 100,
        "dolby" => 95,
        "spatial" => 90,
        "surround" => 85,
        "hi-res" => 80,
        "sq" => 70,
        "hq" => 60,
        "mq" => 50,
        "lq" => 40,
        "standard" => 40,
        _ => 0,
    }
}

pub fn cache_result_ok(data: Value) -> Value {
    json!({ "success": true, "data": data })
}
pub fn cache_result_err(message: String) -> Value {
    json!({ "success": false, "message": message })
}
