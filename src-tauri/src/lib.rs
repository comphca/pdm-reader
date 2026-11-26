//! PDM Reader 的 Rust 后端。
//!
//! 模块划分按设计方案第 3 节：
//! - `cmds`：给界面调用的 Tauri 命令
//! - `pdm`：pdm 解析（M1）
//! - `storage`：SQLite 数据文件的打开、建表升级、事务、备份（M1）
//! - `db`：连库读取数据字典，Oracle 和 MySQL（M0 验证，M2 实现）
//! - `sync`：比对项和写入（M2）
//! - `export`：导出 HTML 和 Excel（M1）
//!
//! 现在只搭好了骨架，除 `cmds::app_info` 外各模块还是空的。

mod cmds;
mod db;
mod export;
mod pdm;
mod storage;
mod sync;

use tracing_subscriber::EnvFilter;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // 日志级别可以用环境变量 RUST_LOG 覆盖，默认 info
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![cmds::app_info])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
