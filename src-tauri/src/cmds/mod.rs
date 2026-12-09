//! 给界面调用的 Tauri 命令。
//!
//! 每个命令只做三件事：解析参数、调用后端模块、把结果转成 JSON。业务逻辑写在各自的模块里。
//! 读文件、查数据库都放到后台线程去做，不挡着界面。
//! 出错时返回的是给人看的一句话，界面直接显示出来。
//!
//! 连库的命令（`sync`）只在 Windows 上有，Mac 第一版不连库。

// generate_handler! 要用命令所在的完整路径，所以子模块得让 lib.rs 看得见
pub(crate) mod cleanup;
pub(crate) mod export;
pub(crate) mod notes;
pub(crate) mod projects;
pub(crate) mod sources;
pub(crate) mod tables;
// “没有连库”的配置（Mac，或者在 Windows 上用 no_db 开关模拟）不编译它
#[cfg(all(windows, not(no_db)))]
pub(crate) mod sync;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde::Serialize;
use tauri::State;

use crate::secrets::SecretStore;
use crate::storage::{self, Library};

/// 程序运行期间记着的几样东西
pub struct AppState {
    /// 数据目录，所有数据文件都在这里
    pub data_dir: PathBuf,
    /// settings.json 的位置。它一直放在默认的数据目录里
    pub settings_path: PathBuf,
    /// 系统钥匙串，数据源的密码存在那里
    pub secrets: Arc<dyn SecretStore>,
    /// 正在进行的那个同步的“取消”开关。同一时间只允许一个同步
    // 没有连库的配置里没人用它
    #[cfg_attr(not(all(windows, not(no_db))), allow(dead_code))]
    running: Mutex<Option<Arc<AtomicBool>>>,
    /// 项目清单的缓存，带每个数据文件的修改时间。搜索、选中这些命令打字的时候
    /// 一秒要来好几次，每次都把所有数据文件打开数一遍就卡了；文件没动过就用缓存。
    /// 数据文件被改过（同步、写备注、往目录里拷文件）mtime 会变，自动重扫，不用谁记得清
    cache: Mutex<Option<ScanCache>>,
}

/// 缓存的项目清单，和扫描时各数据文件的修改时间
struct ScanCache {
    library: Library,
    files: HashMap<PathBuf, SystemTime>,
}

impl AppState {
    pub fn new(data_dir: PathBuf, settings_path: PathBuf, secrets: Arc<dyn SecretStore>) -> Self {
        AppState {
            data_dir,
            settings_path,
            secrets,
            running: Mutex::new(None),
            cache: Mutex::new(None),
        }
    }

    /// 数据目录里的项目清单，能用缓存就用缓存
    fn library(&self) -> Library {
        let mut cache = self.cache.lock().unwrap();
        if let Some(cached) = &*cache
            && files_unchanged(&self.data_dir, &cached.files)
        {
            return cached.library.clone();
        }
        let library = Library::scan(&self.data_dir);
        *cache = Some(ScanCache {
            files: file_mtimes(&self.data_dir),
            library: library.clone(),
        });
        library
    }

    /// 登记一个同步，拿到它的“取消”开关。已经有同步在进行就报错
    #[cfg_attr(not(all(windows, not(no_db))), allow(dead_code))]
    fn begin_sync(&self) -> Result<Arc<AtomicBool>, String> {
        let mut running = self.running.lock().unwrap();
        if running.is_some() {
            return Err("已经有一个同步在进行了，等它做完或者先取消".into());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *running = Some(cancel.clone());
        Ok(cancel)
    }

    #[cfg_attr(not(all(windows, not(no_db))), allow(dead_code))]
    fn end_sync(&self) {
        *self.running.lock().unwrap() = None;
    }

    /// 有没有同步正在进行。删除项目前要问一句：文件正被同步占用，删了也会失败
    fn syncing(&self) -> bool {
        self.running.lock().unwrap().is_some()
    }

    /// 请正在进行的同步停下来。没有同步在进行时返回 false
    #[cfg_attr(not(all(windows, not(no_db))), allow(dead_code))]
    fn cancel_sync(&self) -> bool {
        match self.running.lock().unwrap().as_ref() {
            Some(cancel) => {
                cancel.store(true, Ordering::Relaxed);
                true
            }
            None => false,
        }
    }
}

/// 程序自己的信息
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: String,
    pub version: String,
    pub sqlite: String,
    /// 这个版本能不能连库同步。Windows 上能，Mac 第一版不能（设计方案 5.3）
    pub can_sync: bool,
}

#[tauri::command]
pub fn app_info() -> AppInfo {
    let info = AppInfo {
        name: env!("CARGO_PKG_NAME").to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        sqlite: rusqlite::version().to_string(),
        can_sync: cfg!(all(windows, not(no_db))),
    };
    tracing::info!(sqlite = %info.sqlite, "界面已连上后端");
    info
}

/// 程序把数据放在哪里。状态栏上要显示
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Locations {
    /// 数据目录
    pub data_dir: String,
}

#[tauri::command]
pub fn locations(state: State<'_, AppState>) -> Locations {
    Locations {
        data_dir: state.data_dir.display().to_string(),
    }
}

/// 在后台线程里做一件事。出了错记一条日志，返回给人看的一句话
async fn run<T, F>(what: &'static str, job: F) -> Result<T, String>
where
    F: FnOnce() -> storage::Result<T> + Send + 'static,
    T: Send + 'static,
{
    let result = tauri::async_runtime::spawn_blocking(job)
        .await
        .map_err(|e| e.to_string())?;
    result.map_err(|e| {
        tracing::error!("{what}失败：{e}");
        e.to_string()
    })
}

/// 数据目录里各数据文件的修改时间
fn file_mtimes(data_dir: &Path) -> HashMap<PathBuf, SystemTime> {
    let Ok(entries) = std::fs::read_dir(data_dir) else {
        return HashMap::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| storage::is_project_ext(&ext.to_string_lossy()))
        })
        .filter_map(|path| {
            let modified = std::fs::metadata(&path).ok()?.modified().ok()?;
            Some((path, modified))
        })
        .collect()
}

/// 数据文件有没有被动过（增、删、改，按修改时间看）。没动过就能用缓存
fn files_unchanged(data_dir: &Path, files: &HashMap<PathBuf, SystemTime>) -> bool {
    let current = file_mtimes(data_dir);
    current.len() == files.len()
        && current
            .iter()
            .all(|(path, modified)| files.get(path) == Some(modified))
}
