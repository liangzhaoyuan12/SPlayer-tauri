fn main() {
    // 注册自定义命令到应用 ACL 清单：
    // release 模式下窗口从 http://localhost:25884 加载，属于远程来源，
    // Tauri 要求远程来源调用的应用命令必须在 capability 中显式授权，
    // 否则会报 "Command ipc_send not allowed by ACL"。
    let attributes = tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "ipc_invoke",
            "ipc_send",
            "win_set_title",
            "start_dragging",
            "open_external",
        ]),
    );
    tauri_build::try_build(attributes).expect("failed to run tauri-build");
}
