use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

const DEFAULT_TASKBAR_LYRIC: &str = r#"{
  "position": "auto",
  "autoMaxWidth": true,
  "maxWidth": 400,
  "colorMode": "taskbar",
  "doubleLine": true,
  "showTranslation": true,
  "showCover": true,
  "wordByWord": true,
  "fontSize": 14,
  "fontFamily": ""
}"#;

pub fn default_lyric_config() -> Value {
    serde_json::from_str(include_str!("../resources/default_lyric_config.json"))
        .unwrap_or_else(|_| json!({}))
}

pub fn build_defaults(user_data_dir: &Path, work_area: Option<(f64, f64)>) -> Value {
    let (w, h) = work_area.unwrap_or((1920.0, 1080.0));
    let taskbar: Value = serde_json::from_str(DEFAULT_TASKBAR_LYRIC).unwrap_or_else(|_| json!({}));
    json!({
        "window": {
            "width": 1280,
            "height": 800,
            "useBorderless": true
        },
        "lyric": {
            "x": w / 2.0 - 400.0,
            "y": h - 90.0,
            "width": 800,
            "height": 136,
            "config": default_lyric_config()
        },
        "taskbarLyric": taskbar,
        "windowStates": {
            "taskbarLyric": { "visible": false }
        },
        "macos": {
            "statusBarLyric": { "enabled": false }
        },
        "proxy": "",
        "amllDbServer": "https://amlldb.bikonoo.com/ncm-lyrics/%s.ttml",
        "cachePath": user_data_dir.join("DataCache").to_string_lossy(),
        "cacheLimit": 10,
        "websocket": { "enabled": false, "port": 25885 },
        "downloadThreadCount": 8,
        "enableDownloadHttp2": true
    })
}

#[derive(Clone, Debug)]
pub struct Store {
    pub path: PathBuf,
    pub data: Value,
    pub defaults: Value,
}

impl Store {
    pub fn load(path: PathBuf, defaults: Value) -> Self {
        let data = fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}));
        Self {
            path,
            data,
            defaults,
        }
    }

    pub fn save(&self) {
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(&self.data) {
            let tmp = self.path.with_extension("json.tmp");
            if fs::write(&tmp, text).is_ok() {
                let _ = fs::rename(&tmp, &self.path);
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<Value> {
        match get_path(&self.data, key) {
            Some(v) => Some(v.clone()),
            None => get_path(&self.defaults, key).cloned(),
        }
    }

    pub fn set(&mut self, key: &str, value: Value) {
        set_path(&mut self.data, key, value);
        self.save();
    }

    pub fn has(&self, key: &str) -> bool {
        get_path(&self.data, key).is_some() || get_path(&self.defaults, key).is_some()
    }

    pub fn delete(&mut self, key: &str) {
        delete_path(&mut self.data, key);
        self.save();
    }

    pub fn reset(&mut self, keys: Option<&[String]>) {
        match keys {
            Some(list) if !list.is_empty() => {
                for key in list {
                    delete_path(&mut self.data, key);
                }
            }
            _ => {
                self.data = json!({});
            }
        }
        self.save();
    }

    pub fn snapshot(&self) -> Value {
        let mut merged = self.defaults.clone();
        deep_merge(&mut merged, &self.data);
        merged
    }

    pub fn set_snapshot(&mut self, value: Value) {
        self.data = value;
        self.save();
    }
}

fn deep_merge(base: &mut Value, other: &Value) {
    match (base, other) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in b {
                match a.get_mut(k) {
                    Some(existing) => deep_merge(existing, v),
                    None => {
                        a.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (a, b) => *a = b.clone(),
    }
}

pub fn get_path<'a>(root: &'a Value, key: &str) -> Option<&'a Value> {
    let mut cur = root;
    for part in key.split('.') {
        if part.is_empty() {
            continue;
        }
        match cur {
            Value::Object(map) => cur = map.get(part)?,
            Value::Array(arr) => {
                let idx: usize = part.parse().ok()?;
                cur = arr.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(cur)
}

fn set_path(root: &mut Value, key: &str, value: Value) {
    let parts: Vec<&str> = key.split('.').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        *root = value;
        return;
    }
    if !root.is_object() {
        *root = json!({});
    }
    let mut cur = root;
    for (i, part) in parts.iter().enumerate() {
        if i == parts.len() - 1 {
            if let Value::Object(map) = cur {
                map.insert((*part).to_string(), value);
            }
            return;
        }
        if let Value::Object(map) = cur {
            if !map.contains_key(*part) || !map.get(*part).map(|v| v.is_object()).unwrap_or(false) {
                map.insert((*part).to_string(), json!({}));
            }
            cur = map.get_mut(*part).unwrap();
        }
    }
}

fn delete_path(root: &mut Value, key: &str) {
    let parts: Vec<&str> = key.split('.').filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return;
    }
    let mut cur = root;
    for (i, part) in parts.iter().enumerate() {
        if let Value::Object(map) = cur {
            if i == parts.len() - 1 {
                map.remove(*part);
                return;
            }
            match map.get_mut(*part) {
                Some(next) => cur = next,
                None => return,
            }
        } else {
            return;
        }
    }
}
