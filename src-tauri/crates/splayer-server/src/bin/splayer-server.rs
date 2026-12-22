use std::path::PathBuf;
use std::sync::Arc;

use splayer_server::{bind_and_spawn, ServerContext, StandaloneHost};

fn parse_arg(args: &[String], key: &str) -> Option<String> {
    let mut iter = args.iter();
    while let Some(item) = iter.next() {
        if item == key {
            return iter.next().cloned();
        }
        if let Some(rest) = item.strip_prefix(&format!("{key}=")) {
            return Some(rest.to_string());
        }
    }
    None
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let host = parse_arg(&args, "--host").unwrap_or_else(|| "127.0.0.1".to_string());
    let port: u16 = parse_arg(&args, "--port")
        .and_then(|p| p.parse().ok())
        .unwrap_or(25884);
    let token = parse_arg(&args, "--token").unwrap_or_default();
    let renderer_dir = parse_arg(&args, "--renderer-dir").map(PathBuf::from);
    let dev = renderer_dir.is_none();
    let ctx = ServerContext::new(
        Arc::new(StandaloneHost::default()),
        token,
        dev,
        renderer_dir,
        port,
    );
    match bind_and_spawn(ctx.clone(), &host, port).await {
        Ok(_) => {
            println!("SPlayer Rust server listening on http://{host}:{port}");
            let _ = tokio::signal::ctrl_c().await;
        }
        Err(error) => {
            eprintln!("Failed to start server: {error}");
            std::process::exit(1);
        }
    }
}
