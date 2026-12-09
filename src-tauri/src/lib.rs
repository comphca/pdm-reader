//! PDM Reader 的 Rust 后端。
//!
//! 模块划分按设计方案第 3 节：
//! - `cmds`：给界面调用的 Tauri 命令
//! - `pdm`：pdm 解析
//! - `storage`：SQLite 数据文件的打开、建表升级、事务、备份
//! - `db`：连库读取数据字典，Oracle 和 MySQL（M0 验证读法和耗时，M2 接进同步流程）
//! - `dictionary`：从库里读到的数据字典的统一结构。`db` 读成它，`sync` 比对和写入它
//! - `sync`：连库同步的比对和写入（M2）
//! - `secrets`：数据库密码存系统钥匙串
//! - `fakedb`：开发用的假库，只在调试版里编译
//! - `export`：导出 HTML 和 Excel
//! - `logging`：日志，写进数据目录下的 `logs\app.log`，按天滚动
//!
//! M0 做了 `db` 的读取部分：连库、列出同步范围、读数据字典。
//! M1 做了 `pdm` 解析、`storage` 和 `export`：数据文件、项目清单、表清单和详情、搜索、手工备注、
//! 导出 HTML 和 Excel。
//! M2 做了 `sync`、备份、清理“库中不存在”，以及连库的命令和界面。
//!
//! 连库这部分（`db` 和连库的命令）只在 Windows 上编译。留了一个 `no_db` 编译开关：
//! 在 Windows 上也能按“没有连库”的配置编译一遍，检查 Mac 那边的配置编不编得过。

mod cmds;
// 连库只在 Windows 上做，Mac 第一版不连库（设计方案 1、5.3）
#[cfg(all(windows, not(no_db)))]
pub mod db;
// `db`、`dictionary`、`pdm`、`storage`、`export`、`sync` 公开出来，是为了让 `tests/` 里的验证
// （连库、pdm 对账、同步）能调到它们
pub mod dictionary;
pub mod export;
mod logging;
pub mod pdm;
mod secrets;
pub mod storage;
pub mod sync;
#[cfg(test)]
mod test_support;
// 开发用的假库，跟着连库的命令走：发布版和没有连库的配置里都没有它
#[cfg(all(debug_assertions, windows, not(no_db)))]
mod fakedb;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tauri::{AppHandle, Manager};
use tracing_subscriber::EnvFilter;

use cmds::AppState;
use secrets::SystemKeyring;

/// 界面能调的全部命令。`$sync` 是连库的命令，只有带连库的配置才传进来
macro_rules! commands {
    ($($sync:ident),* $(,)?) => {
        tauri::generate_handler![
            cmds::app_info,
            cmds::locations,
            cmds::projects::list_projects,
            cmds::projects::open_pdm,
            cmds::projects::get_settings,
            cmds::projects::set_last_project,
            cmds::projects::plan_import,
            cmds::projects::run_import,
            cmds::projects::delete_project,
            cmds::projects::boot_data,
            cmds::tables::table_rows,
            cmds::tables::search_tables,
            cmds::tables::search_fields,
            cmds::tables::table_detail,
            cmds::notes::set_note,
            cmds::sources::delete_source,
            cmds::sources::set_compare,
            cmds::cleanup::gone_objects,
            cmds::cleanup::cleanup_gone,
            cmds::export::export,
            $(cmds::sync::$sync,)*
        ]
    };
}

fn commands() -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    #[cfg(all(windows, not(no_db)))]
    return commands![connect_source, count_tables, start_sync, cancel_sync];
    #[cfg(not(all(windows, not(no_db))))]
    commands![]
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| start(app.handle()))
        .invoke_handler(commands())
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// 程序一启动要做的事：定下数据目录在哪、开始记日志、记住窗口大小。
/// 这些都要用到应用句柄（“文档”目录得从系统问出来），所以放在启动流程里做
fn start(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let default_dir = default_dir(app);
    let settings_path = default_dir.join(storage::SETTINGS_FILE);
    // settings.json 读不出来（内容坏了）就先按默认的来，不耽误启动
    let settings = storage::settings::load(&settings_path).unwrap_or_else(|e| {
        eprintln!("settings.json 读不出来，先按默认的来：{e}");
        storage::settings::Settings::default()
    });
    let data_dir = settings
        .data_dir
        .clone()
        .map_or_else(|| default_dir, PathBuf::from);
    std::fs::create_dir_all(&data_dir)?;
    // 日志写进数据目录下的 logs\app.log。那个目录用不了就只写到标准错误
    if let Err(e) = logging::init(&data_dir.join("logs")) {
        eprintln!("日志文件用不了，只写到标准错误：{e}");
        let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
        let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
    }
    tracing::info!(data_dir = %data_dir.display(), "启动");

    // 命令要用的东西先交出去，再开窗口。界面调命令的时候它们已经在里面了
    app.manage(AppState::new(
        data_dir,
        settings_path.clone(),
        Arc::new(SystemKeyring),
    ));
    if let Some(window) = app.get_webview_window("main") {
        restore_window_size(&window, &settings.window);
        remember_window_size(window, settings_path);
        // 窗口在配置里是藏着的，界面第一屏就绪后由前端亮出来（main.ts 的 boot），
        // 免得用户先盯着一片白窗看两三秒。万一前端没走到那一步（出错、被杀毒软件拦住），
        // 这里 5 秒后兜底亮出来：宁可白屏也不能没窗口
        let fallback = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(5));
            if let Some(window) = fallback.get_webview_window("main") {
                let _ = window.show();
            }
        });
    }
    Ok(())
}

/// 默认的数据目录：“文档\PDM Reader”（设计方案 4.1）。找不到“文档”目录就放在用户目录下的 Documents 里。
///
/// 环境变量 `PDMR_DATA_DIR` 设了就用它，连 settings.json 也放在那里。
/// 给开发和测试用的：这样跑程序不会在真的“文档”目录里留下东西
fn default_dir(app: &AppHandle) -> PathBuf {
    if let Some(dir) = std::env::var_os("PDMR_DATA_DIR").filter(|dir| !dir.is_empty()) {
        return PathBuf::from(dir);
    }
    // 便携模式：exe 旁边放着“便携模式.txt”，数据就存在 exe 所在的目录，
    // 整个文件夹拷走就是全部（2026-11-28 用户要求，给绿色版用）
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .filter(|dir| dir.join(storage::PORTABLE_MARKER).exists())
    {
        return dir;
    }
    app.path()
        .document_dir()
        .or_else(|_| app.path().home_dir().map(|home| home.join("Documents")))
        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
        .join(storage::DATA_DIR_NAME)
}

/// 上次关掉时窗口多大，这次还开那么大（设计方案 4.3）。太小的、读坏了的不算
fn restore_window_size(window: &tauri::WebviewWindow, size: &storage::settings::WindowSize) {
    if size.width < 640.0 || size.height < 400.0 {
        return;
    }
    if let Err(e) = window.set_size(tauri::LogicalSize::new(size.width, size.height)) {
        tracing::warn!("恢复上次的窗口大小失败：{e}");
    }
}

/// 关窗口的时候把窗口大小记进 settings.json
fn remember_window_size(window: tauri::WebviewWindow, settings_path: PathBuf) {
    let handle = window.clone();
    window.on_window_event(move |event| {
        if !matches!(event, tauri::WindowEvent::CloseRequested { .. }) {
            return;
        }
        let (Ok(size), Ok(scale)) = (handle.inner_size(), handle.scale_factor()) else {
            return;
        };
        // 记的是逻辑像素，换一台分辨率不同的屏幕打开也是同样的大小
        let logical = size.to_logical::<f64>(scale);
        let saved = storage::settings::update(&settings_path, |settings| {
            settings.window = storage::settings::WindowSize {
                width: logical.width.round(),
                height: logical.height.round(),
            };
        });
        if let Err(e) = saved {
            tracing::warn!("窗口大小存不下来：{e}");
        }
    });
}
