//! 给界面调用的 Tauri 命令。
//!
//! 每个命令只做三件事：解析参数、调用后端模块、把结果转成 JSON。业务逻辑写在各自的模块里。

use serde::Serialize;

/// 程序自己的信息。骨架阶段用它确认界面能调到 Rust、SQLite 也链接进来了。
#[derive(Serialize)]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub sqlite: String,
}

#[tauri::command]
pub fn app_info() -> AppInfo {
    let info = AppInfo {
        name: env!("CARGO_PKG_NAME").to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        sqlite: rusqlite::version().to_string(),
    };
    tracing::info!(sqlite = %info.sqlite, "界面已连上后端");
    info
}
