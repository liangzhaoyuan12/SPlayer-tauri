//! 把 `resources/web` 中的前端构建产物在编译期嵌入二进制。
//!
//! release 模式下，窗口由内置 Rust HTTP 服务提供页面，不再需要外置的
//! `resources/web` 目录；这里在构建时扫描该目录并生成静态文件表，
//! 文件内容通过 `include_bytes!` 直接编入二进制。
//!
//! 目录不存在时生成空表，保证首次拉取代码后 `cargo check` 仍能通过
//! （正式构建会在编译前由 `pnpm build:web && pnpm prepare:web` 生成该目录）。

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    println!("cargo:rerun-if-changed={}", dir.display());
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(root, &path, out);
        } else if path.is_file() {
            let rel = match path.strip_prefix(root) {
                Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
                Err(_) => continue,
            };
            // 浏览器访问的是原始文件，预压缩的 .gz 不需要内嵌
            if rel.ends_with(".gz") {
                continue;
            }
            println!("cargo:rerun-if-changed={}", path.display());
            out.push((rel, path));
        }
    }
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let web_dir = manifest_dir
        .join("..")
        .join("..")
        .join("resources")
        .join("web");
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    let mut files = Vec::new();
    if web_dir.is_dir() {
        collect_files(&web_dir, &web_dir, &mut files);
    } else {
        println!(
            "cargo:warning=resources/web not found ({}), frontend assets will not be embedded; run `pnpm build:web && pnpm prepare:web` before building",
            web_dir.display()
        );
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut code = String::with_capacity(files.len() * 128 + 64);
    code.push_str("pub static EMBEDDED_FILES: &[EmbeddedFile] = &[\n");
    for (rel, abs) in &files {
        let abs = abs.to_string_lossy();
        code.push_str(&format!(
            "    EmbeddedFile {{ path: {:?}, data: include_bytes!({:?}) }},\n",
            rel,
            abs.as_ref()
        ));
    }
    code.push_str("];\n");

    let generated = out_dir.join("embedded_web.rs");
    fs::write(&generated, code).expect("write embedded_web.rs");
}
