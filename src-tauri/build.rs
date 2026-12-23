use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// 把 `resources/<subdir>` 下的图标等小文件生成 `include_bytes!` 表，
/// 使其在编译期嵌入二进制，运行时不再依赖外置资源目录。
fn generate_resource_table(manifest_dir: &Path, subdir: &str, fn_name: &str, out_file: &Path) {
    let dir = manifest_dir.join("resources").join(subdir);
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    files.push((name.to_string(), path));
                }
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    println!("cargo:rerun-if-changed={}", dir.display());
    for (_, path) in &files {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    let mut code = String::new();
    code.push_str(&format!(
        "#[allow(dead_code)]\nfn {fn_name}(name: &str) -> Option<&'static [u8]> {{\n    match name {{\n"
    ));
    for (name, path) in &files {
        let abs = path.to_string_lossy();
        code.push_str(&format!(
            "        {:?} => Some(include_bytes!({:?})),\n",
            name,
            abs.as_ref()
        ));
    }
    code.push_str("        _ => None,\n    }\n}\n");
    fs::write(out_file, code).expect("write embedded resource table");
}

fn main() {
    // 旧版 cargo-tauri（如 2.11.4）会在 build 时注入已弃用的 STATIC_VCRUNTIME 环境变量，
    // 触发 tauri-build 的弃用告警，这里移除注入变量以兼容新旧 CLI。
    // 注意：tauri.conf.json 的 build.windows.staticVCRuntime 不在配置 schema 中，
    // 会导致 `cargo tauri build` 校验失败，因此不写入配置文件。
    // SAFETY: 构建脚本在启动阶段单线程运行，此处没有任何并发线程访问环境变量。
    unsafe {
        env::remove_var("STATIC_VCRUNTIME");
    }

    // 注册自定义命令到应用 ACL 清单，供 capability 显式授权。
    let attributes = tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "ipc_invoke",
            "ipc_send",
            "api_request",
            "win_set_title",
            "start_dragging",
            "open_external",
        ]),
    );
    tauri_build::try_build(attributes).expect("failed to run tauri-build");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    generate_resource_table(
        &manifest_dir,
        "tray",
        "embedded_tray_asset",
        &out_dir.join("tray_assets.rs"),
    );
    generate_resource_table(
        &manifest_dir,
        "thumbar",
        "embedded_thumbar_asset",
        &out_dir.join("thumbar_assets.rs"),
    );
}
