use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use crate::logger;
use crate::paths::AppPaths;
use crate::state::AppState;
use std::sync::Arc;

pub fn start_sidecar(
    paths: &AppPaths,
    bridge_url: &str,
    token: &str,
) -> Result<Child, String> {
    let port = crate::paths::sidecar_port();
    let (program, script, extra_args): (String, Option<String>, Vec<String>) = if paths.dev {
        let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let script = repo_root.join("server").join("dist").join("index.cjs");
        if !script.exists() {
            return Err(format!("sidecar bundle not found: {}", script.display()));
        }
        (
            std::env::var("SPLAYER_NODE").unwrap_or_else(|_| "node".into()),
            Some(script.to_string_lossy().to_string()),
            vec!["--dev".into()],
        )
    } else {
        let node_name = if cfg!(target_os = "windows") { "node.exe" } else { "node" };
        let node_path = paths.resources_dir.join("node").join(node_name);
        let script_path = paths.resources_dir.join("server").join("dist").join("index.cjs");
        let program = if node_path.exists() {
            node_path.to_string_lossy().to_string()
        } else {
            std::env::var("SPLAYER_NODE").unwrap_or_else(|_| "node".into())
        };
        (
            program,
            Some(script_path.to_string_lossy().to_string()),
            vec!["--renderer-dir".into(), paths.resources_dir.join("web").to_string_lossy().to_string()],
        )
    };

    let mut args: Vec<String> = Vec::new();
    if let Some(script) = script {
        args.push(script);
    }
    args.push("--port".into());
    args.push(port.to_string());
    args.push("--bridge-url".into());
    args.push(bridge_url.to_string());
    args.extend(extra_args);

    logger::info("server", &format!("Starting sidecar: {program} {args:?}"));
    let mut cmd = Command::new(&program);
    cmd.args(&args)
        .env("SPLAYER_BRIDGE_TOKEN", token)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn sidecar: {e}"))?;
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                logger::info("server", &format!("[server] {line}"));
            }
        });
    }
    if let Some(stderr) = child.stderr.take() {
        std::thread::spawn(move || {
            let reader = BufReader::new(stderr);
            for line in reader.lines().map_while(Result::ok) {
                logger::error("server", &format!("[server] {line}"));
            }
        });
    }
    Ok(child)
}

pub fn wait_sidecar_ready(port: u16, timeout_ms: u64) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed().as_millis() < timeout_ms as u128 {
        if std::net::TcpStream::connect_timeout(
            &format!("127.0.0.1:{port}").parse().unwrap(),
            Duration::from_millis(200),
        )
        .is_ok()
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(120));
    }
    false
}

pub fn stop_sidecar(state: &AppState) {
    if let Some(mut child) = state.sidecar_child.lock().unwrap().take() {
        logger::info("server", "Stopping sidecar...");
        #[cfg(unix)]
        {
            unsafe {
                libc_kill(child.id() as i32);
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(unix)]
unsafe fn libc_kill(pid: i32) {
    // 发送 SIGTERM 以便 Node 优雅退出
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    unsafe {
        let _ = kill(pid, 15);
    }
}

#[allow(dead_code)]
pub fn spawn_sidecar_and_wait(state: &Arc<AppState>) -> Result<(), String> {
    let bridge_url = state.bridge_url.lock().unwrap().clone();
    let token = state.bridge_token.clone();
    let mut child = start_sidecar(&state.paths, &bridge_url, &token)?;
    let port = state.sidecar_port;
    if !wait_sidecar_ready(port, 15000) {
        let _ = child.kill();
        return Err("sidecar health check timeout".into());
    }
    *state.sidecar_child.lock().unwrap() = Some(child);
    logger::info("server", &format!("Sidecar ready on port {port}"));
    Ok(())
}
