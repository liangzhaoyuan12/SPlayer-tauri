use base64::Engine;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::logger;
use tauri::AppHandle;

struct PendingFileLoaded {
    nonce: u64,
    tx: Option<tokio::sync::oneshot::Sender<Result<(), String>>>,
}

struct MpvInner {
    process: Option<Arc<Mutex<Child>>>,
    connected: bool,
    writer: Option<Arc<Mutex<Box<dyn Write + Send>>>>,
    queue: Vec<String>,
    observe_map: HashMap<i64, String>,
    current_device: String,
    pending_volume: Option<f64>,
    pending_rate: Option<f64>,
    pending_file: Option<PendingFileLoaded>,
    play_nonce: u64,
    process_nonce: Option<u64>,
    socket_path: PathBuf,
    active_generation: u64,
}

pub struct MpvService {
    inner: Arc<Mutex<MpvInner>>,
    app: std::sync::OnceLock<AppHandle>,
}

impl MpvService {
    pub fn new(socket_dir: &PathBuf) -> Arc<Self> {
        let socket_path = if cfg!(target_os = "windows") {
            PathBuf::from(r"\\.\pipe\mpv-socket")
        } else {
            socket_dir.join("mpv-socket")
        };
        Arc::new(Self {
            inner: Arc::new(Mutex::new(MpvInner {
                process: None,
                connected: false,
                writer: None,
                queue: Vec::new(),
                observe_map: HashMap::new(),
                current_device: "auto".into(),
                pending_volume: None,
                pending_rate: None,
                pending_file: None,
                play_nonce: 0,
                process_nonce: None,
                socket_path,
                active_generation: 0,
            })),
            app: std::sync::OnceLock::new(),
        })
    }

    pub fn set_app(&self, app: AppHandle) {
        let _ = self.app.set(app);
    }

    fn emit(&self, channel: &str, args: Vec<Value>) {
        if let Some(app) = self.app.get() {
            crate::ipc::emit_to(app, "main", channel, args);
        }
    }

    fn send_command_raw(&self, request: String, state: &MpvInner, writer: &Arc<Mutex<Box<dyn Write + Send>>>) {
        let _ = state;
        if let Ok(mut w) = writer.lock() {
            let _ = w.write_all(request.as_bytes());
            let _ = w.flush();
        }
    }

    pub fn send_command(&self, command: &str, args: Vec<Value>) {
        let mut cmd = vec![Value::String(command.to_string())];
        cmd.extend(args);
        let request = format!("{}\n", json!({ "command": cmd }));
        let inner = self.inner.lock().unwrap();
        if inner.connected {
            if let Some(w) = &inner.writer {
                Self::send_command_raw(self, request, &inner, w);
            }
        } else if inner.process.is_some() {
            drop(inner);
            self.inner.lock().unwrap().queue.push(request);
        } else {
            logger::warn("process", &format!("MPV 未启动，舍弃命令: {command}"));
        }
    }

    fn normalize_local_path(file_path: &str) -> String {
        if cfg!(target_os = "windows") {
            if file_path.starts_with("//") || file_path.as_bytes().get(1) == Some(&b':') {
                return file_path.replace('/', "\\");
            }
        }
        file_path.to_string()
    }

    fn normalize_mpv_load_target(url: &str) -> String {
        if url.is_empty() {
            return String::new();
        }
        if !url.starts_with("file://") {
            return Self::normalize_local_path(url);
        }
        let raw = &url["file://".len()..];
        let decoded = percent_decode(raw);
        let unc = if let Some(rest) = decoded.strip_prefix('/') {
            // file:///path 或 file://host/path
            if raw.starts_with('/') {
                format!("/{rest}")
            } else {
                format!("//{rest}")
            }
        } else {
            decoded.clone()
        };
        if raw.starts_with('/') {
            Self::normalize_local_path(&unc)
        } else {
            // file://host/path 形式
            let raw2 = &url["file://".len()..];
            let path = percent_decode(raw2);
            Self::normalize_local_path(&format!("//{path}"))
        }
    }

    pub async fn start(self: &Arc<Self>, url: Option<String>, title: Option<String>, autoplay: bool) -> Result<(), String> {
        self.stop().await;
        let socket_path = self.inner.lock().unwrap().socket_path.clone();
        if !cfg!(target_os = "windows") && socket_path.exists() {
            let _ = fs::remove_file(&socket_path);
        }
        let current_device = self.inner.lock().unwrap().current_device.clone();
        let mut args: Vec<String> = vec![
            "--idle=yes".into(),
            format!("--input-ipc-server={}", socket_path.to_string_lossy()),
            "--no-video".into(),
            "--no-terminal".into(),
            "--cache=yes".into(),
            "--demuxer-max-bytes=120MiB".into(),
            "--demuxer-readahead-secs=120".into(),
            format!("--audio-device={current_device}"),
            "--audio-channels=auto".into(),
            "--demuxer-lavf-o=fflags=+discardcorrupt".into(),
        ];
        if !autoplay {
            args.push("--pause=yes".into());
        }
        if let Some(t) = title.as_ref().filter(|t| !t.is_empty()) {
            args.push(format!("--force-media-title={t}"));
        }
        let mpv_program = crate::host_tools::resolve_tool_program("mpv");
        let mut cmd = Command::new(&mpv_program);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| {
            self.fail_pending("MPV 进程启动失败");
            format!("MPV 进程启动失败: {e}")
        })?;
        if let Some(stdout) = child.stdout.take() {
            std::thread::spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines().map_while(Result::ok) {
                    logger::info("process", &format!("MPV stdout: {line}"));
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            std::thread::spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines().map_while(Result::ok) {
                    logger::error("process", &format!("MPV stderr: {line}"));
                }
            });
        }
        let child_arc = Arc::new(Mutex::new(child));
        let generation = {
            let mut inner = self.inner.lock().unwrap();
            inner.active_generation += 1;
            let generation_id = inner.active_generation;
            inner.process = Some(child_arc.clone());
            inner.process_nonce = Some(inner.play_nonce);
            inner.connected = false;
            inner.writer = None;
            generation_id
        };

        // 等待进程退出线程
        {
            let svc = self.clone();
            let child_ref = child_arc.clone();
            let generation_id = generation;
            let nonce = self.inner.lock().unwrap().process_nonce.unwrap_or(0);
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_millis(50));
                let exited = {
                    let mut c = child_ref.lock().unwrap();
                    matches!(c.try_wait(), Ok(Some(_)))
                };
                if exited {
                    let mut inner = svc.inner.lock().unwrap();
                    if inner.active_generation == generation_id {
                        inner.process = None;
                        inner.connected = false;
                        inner.writer = None;
                        inner.queue.clear();
                        if let Some(p) = inner.pending_file.take() {
                            if p.nonce == nonce {
                                if let Some(tx) = p.tx {
                                    let _ = tx.send(Err("MPV 进程已退出".into()));
                                }
                            }
                        }
                    }
                    logger::warn("process", "MPV 进程已退出");
                    break;
                }
            });
        }

        // 连接重试
        let mut connected = None;
        for _ in 0..20 {
            match Self::connect_socket(&socket_path) {
                Ok((reader, writer)) => {
                    connected = Some((reader, writer));
                    break;
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
        let Some((mut reader, writer)) = connected else {
            let _ = self.stop().await;
            let msg = "连接 MPV IPC Socket 超时".to_string();
            self.fail_pending(&msg);
            return Err(msg);
        };
        let writer_arc: Arc<Mutex<Box<dyn Write + Send>>> = Arc::new(Mutex::new(writer));
        let queue = {
            let mut inner = self.inner.lock().unwrap();
            inner.connected = true;
            inner.writer = Some(writer_arc.clone());
            inner.observe_map.clear();
            std::mem::take(&mut inner.queue)
        };
        for req in queue {
            if let Ok(mut w) = writer_arc.lock() {
                let _ = w.write_all(req.as_bytes());
                let _ = w.flush();
            }
        }
        // observe properties
        let observes = [(1, "time-pos"), (2, "pause"), (3, "volume"), (4, "metadata"), (5, "duration")];
        {
            let mut inner = self.inner.lock().unwrap();
            for (id, name) in observes {
                inner.observe_map.insert(id, name.to_string());
            }
        }
        for (id, name) in observes {
            self.send_command("observe_property", vec![json!(id), json!(name)]);
        }
        // apply pending volume
        let pending_vol = self.inner.lock().unwrap().pending_volume.take();
        if let Some(v) = pending_vol {
            self.send_command("set_property", vec![json!("volume"), json!(v)]);
        }
        // apply pending rate（热切换引擎或首次播放时可能早于 MPV 进程启动）
        let pending_rate = self.inner.lock().unwrap().pending_rate.take();
        if let Some(rate) = pending_rate {
            self.send_command("set_property", vec![json!("speed"), json!(rate)]);
        }
        // reader thread
        {
            let svc = self.clone();
            let generation_id = generation;
            std::thread::spawn(move || {
                let mut buf = String::new();
                let mut tmp = [0u8; 8192];
                loop {
                    match reader.read(&mut tmp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            buf.push_str(&String::from_utf8_lossy(&tmp[..n]));
                            while let Some(pos) = buf.find('\n') {
                                let line: String = buf.drain(..=pos).collect();
                                let trimmed = line.trim();
                                if trimmed.is_empty() {
                                    continue;
                                }
                                if let Ok(response) = serde_json::from_str::<Value>(trimmed) {
                                    let still_active = svc.inner.lock().unwrap().active_generation == generation_id;
                                    if !still_active {
                                        return;
                                    }
                                    svc.handle_event(response);
                                }
                            }
                        }
                    }
                }
            });
        }
        if let Some(url) = url.as_ref() {
            let target = Self::normalize_mpv_load_target(url);
            self.send_command("loadfile", vec![json!(target), json!("replace")]);
        }
        Ok(())
    }

    fn connect_socket(path: &PathBuf) -> Result<(Box<dyn Read + Send>, Box<dyn Write + Send>), String> {
        #[cfg(unix)]
        {
            use std::os::unix::net::UnixStream;
            let stream = UnixStream::connect(path).map_err(|e| e.to_string())?;
            let read_stream = stream.try_clone().map_err(|e| e.to_string())?;
            Ok((Box::new(read_stream), Box::new(stream)))
        }
        #[cfg(windows)]
        {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .map_err(|e| e.to_string())?;
            let read_file = file.try_clone().map_err(|e| e.to_string())?;
            Ok((Box::new(read_file), Box::new(file)))
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = path;
            Err("unsupported platform".into())
        }
    }

    fn handle_event(&self, event: Value) {
        let event_name = event.get("event").and_then(|v| v.as_str()).map(|s| s.to_string());
        if event_name.as_deref() == Some("property-change")
            || (event.get("id").is_some()
                && event.get("data").is_some()
                && event_name.is_none())
        {
            let name = event
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| {
                    let id = event.get("id").and_then(|v| v.as_i64())?;
                    self.inner.lock().unwrap().observe_map.get(&id).cloned()
                });
            if let Some(name) = name {
                let value = event.get("data").cloned().unwrap_or(Value::Null);
                if name != "time-pos" {
                    logger::debug("process", &format!("MPV property change: {name}"));
                }
                self.emit("mpv-property-change", vec![json!({"name": name, "value": value})]);
            }
        } else if event_name.as_deref() == Some("file-loaded") {
            let nonce = self.inner.lock().unwrap().play_nonce;
            let pending = self.inner.lock().unwrap().pending_file.take();
            if let Some(p) = pending {
                if p.nonce == nonce {
                    if let Some(tx) = p.tx {
                        let _ = tx.send(Ok(()));
                    }
                }
            }
            self.emit("mpv-file-loaded", vec![]);
            self.send_command("get_property", vec![json!("pause")]);
        } else if event_name.as_deref() == Some("playback-restart") {
            logger::info("process", "MPV 开始播放");
            self.emit("mpv-playback-restart", vec![]);
        } else if event_name.as_deref() == Some("end-file") {
            let reason = event.get("reason").cloned().unwrap_or(Value::Null);
            self.emit("mpv-ended", vec![reason]);
        }
    }

    fn fail_pending(&self, msg: &str) {
        if let Some(p) = self.inner.lock().unwrap().pending_file.take() {
            if let Some(tx) = p.tx {
                let _ = tx.send(Err(msg.to_string()));
            }
        }
    }

    pub async fn stop(&self) {
        let process = {
            let inner = self.inner.lock().unwrap();
            inner.process.clone()
        };
        if let Some(proc_arc) = process {
            self.send_command("quit", vec![]);
            for _ in 0..40 {
                tokio::time::sleep(Duration::from_millis(50)).await;
                if self.inner.lock().unwrap().process.is_none() {
                    break;
                }
            }
            if let Ok(mut child) = proc_arc.lock() {
                if child.try_wait().ok().flatten().is_none() {
                    let _ = child.kill();
                }
            }
            let mut inner = self.inner.lock().unwrap();
            inner.process = None;
            inner.connected = false;
            inner.writer = None;
            inner.process_nonce = None;
        }
    }

    pub async fn play(self: &Arc<Self>, url: String, title: Option<String>, autoplay: bool) -> Result<(), String> {
        let nonce = {
            let mut inner = self.inner.lock().unwrap();
            inner.play_nonce += 1;
            let nonce = inner.play_nonce;
            if let Some(p) = inner.pending_file.take() {
                if let Some(tx) = p.tx {
                    let _ = tx.send(Err("新的播放请求覆盖了旧请求".into()));
                }
            }
            nonce
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.inner.lock().unwrap().pending_file = Some(PendingFileLoaded {
            nonce,
            tx: Some(tx),
        });
        match self.start(Some(url), title, autoplay).await {
            Ok(()) => {}
            Err(e) => {
                self.fail_pending(&e);
                return Err(e);
            }
        }
        match tokio::time::timeout(Duration::from_secs(15), rx).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Err(_)) => Err("MPV 进程已退出".into()),
            Err(_) => {
                let pending = self.inner.lock().unwrap().pending_file.take();
                if let Some(p) = pending {
                    if p.nonce == nonce {
                        if let Some(tx) = p.tx {
                            let _ = tx.send(Err("等待 MPV file-loaded 超时".into()));
                        }
                    }
                }
                Err("等待 MPV file-loaded 超时".into())
            }
        }
    }

    pub fn pause(&self) {
        self.send_command("set_property", vec![json!("pause"), json!(true)]);
    }
    pub fn resume(&self) {
        self.send_command("set_property", vec![json!("pause"), json!(false)]);
    }
    pub fn seek(&self, seconds: f64) {
        self.send_command("seek", vec![json!(seconds), json!("absolute")]);
    }
    pub fn set_volume(&self, volume: f64) {
        self.inner.lock().unwrap().pending_volume = Some(volume);
        let inner = self.inner.lock().unwrap();
        if !inner.connected && inner.process.is_none() {
            logger::info("process", &format!("记录待应用的 MPV 初始音量: {volume}"));
            return;
        }
        drop(inner);
        self.send_command("set_property", vec![json!("volume"), json!(volume)]);
    }
    pub fn set_rate(&self, rate: f64) {
        self.inner.lock().unwrap().pending_rate = Some(rate);
        let inner = self.inner.lock().unwrap();
        if !inner.connected && inner.process.is_none() {
            logger::info("process", &format!("记录待应用的 MPV 初始倍速: {rate}"));
            return;
        }
        drop(inner);
        self.send_command("set_property", vec![json!("speed"), json!(rate)]);
    }
    pub fn terminate(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.writer = None;
        inner.connected = false;
        inner.queue.clear();
        inner.observe_map.clear();
        inner.process_nonce = None;
        if let Some(p) = inner.pending_file.take() {
            if let Some(tx) = p.tx {
                let _ = tx.send(Err("MPV 已终止".into()));
            }
        }
        if let Some(proc_arc) = inner.process.take() {
            if let Ok(mut child) = proc_arc.lock() {
                let _ = child.kill();
            }
        }
    }

    pub fn check_installed(&self) -> bool {
        crate::host_tools::locate_tool("mpv").is_some()
    }

    pub fn get_audio_devices(&self) -> Vec<Value> {
        if !self.check_installed() {
            return vec![];
        }
        let mpv_program = crate::host_tools::resolve_tool_program("mpv");
        let output = Command::new(&mpv_program).arg("--audio-device=help").output();
        let Ok(out) = output else { return vec![] };
        let text = String::from_utf8_lossy(&out.stdout);
        let mut devices = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix('\'') {
                if let Some(end) = rest.find('\'') {
                    let id = &rest[..end];
                    let after = rest[end + 1..].trim();
                    if let Some(desc) = after.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
                        devices.push(json!({"id": id, "description": desc}));
                    }
                }
            }
        }
        devices
    }

    pub fn set_audio_device(&self, device_id: String) {
        self.inner.lock().unwrap().current_device = device_id.clone();
        let connected = self.inner.lock().unwrap().connected;
        if connected {
            self.send_command("set_property", vec![json!("audio-device"), json!(device_id)]);
        } else {
            logger::info("process", &format!("音频设备已设置为: {device_id}（将在下次启动时生效）"));
        }
    }

    pub fn get_current_audio_device(&self) -> String {
        self.inner.lock().unwrap().current_device.clone()
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(val) = u8::from_str_radix(&input[i + 1..i + 3], 16) {
                out.push(val);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

#[allow(dead_code)]
fn _base64_helper() -> String {
    base64::engine::general_purpose::STANDARD.encode("")
}
