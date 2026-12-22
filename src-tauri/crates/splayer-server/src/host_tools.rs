use serde::Serialize;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// 宿主机外部可执行程序检测结果
#[derive(Debug, Clone, Serialize)]
pub struct HostToolInfo {
    /// 是否在宿主机 PATH 中检测到该程序
    pub installed: bool,
    /// 程序绝对路径
    pub path: Option<String>,
    /// 程序版本（取 `--version` / `-version` 输出的首行）
    pub version: Option<String>,
}

fn is_safe_tool_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// 构建不会弹出控制台窗口的命令（Windows 下 release 构建为 GUI 子系统）
fn tool_command(program: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// 执行命令并设置超时，返回 (是否成功退出, 标准输出)
fn run_with_timeout(mut cmd: Command, timeout: Duration) -> Option<(bool, String)> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stdout, &mut buf);
        let _ = tx.send(buf);
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let data = rx.recv_timeout(Duration::from_millis(300)).unwrap_or_default();
                return Some((status.success(), String::from_utf8_lossy(&data).to_string()));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
}

/// 通过终端命令查找程序在宿主机 PATH 中的路径。
/// Unix: `sh -c "command -v -- <name>"`；Windows: `where.exe <name>`。
pub fn locate_tool(name: &str) -> Option<String> {
    if !is_safe_tool_name(name) {
        return None;
    }

    #[cfg(target_os = "windows")]
    let cmd = tool_command("where.exe", &[name]);
    #[cfg(not(target_os = "windows"))]
    let cmd = tool_command("sh", &["-c", &format!("command -v -- {name}")]);

    let (success, stdout) = run_with_timeout(cmd, Duration::from_secs(3))?;
    if !success {
        return None;
    }
    stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.to_string())
}

fn version_args(name: &str) -> &'static [&'static str] {
    match name {
        "ffmpeg" => &["-version"],
        _ => &["--version"],
    }
}

fn query_version(program: &str, name: &str) -> Option<String> {
    let cmd = tool_command(program, version_args(name));
    let (success, stdout) = run_with_timeout(cmd, Duration::from_secs(3))?;
    if !success {
        return None;
    }
    stdout
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(160).collect())
}

/// 检测宿主机上是否存在指定程序，并尝试获取路径与版本
pub fn detect_tool(name: &str) -> HostToolInfo {
    let Some(path) = locate_tool(name) else {
        return HostToolInfo {
            installed: false,
            path: None,
            version: None,
        };
    };
    let version = query_version(&path, name);
    HostToolInfo {
        installed: true,
        path: Some(path),
        version,
    }
}

/// 返回可直接用于 Command 的程序路径，未检测到时回退为程序名（依赖运行时 PATH）
pub fn resolve_tool_program(name: &str) -> String {
    locate_tool(name).unwrap_or_else(|| name.to_string())
}
