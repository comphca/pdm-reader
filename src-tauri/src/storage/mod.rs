//! 数据文件的存储。
//!
//! 每个项目一个 SQLite 文件（`<项目名>.sqlite`，标准后缀 Navicat 这类工具直接认；
//! 2026-11-28 用户定的，设计方案 4.2 里写的 .pdmreader 是旧版，旧文件照样打开），表结构见设计方案 4.2。
//! 要点：不启用 WAL 模式，保证任何时刻拷走的单个文件都是完整的；
//! 三层（pdm 层、结构层、备注层）分开存，每次写入只碰自己那一层，都在事务里完成；
//! 写入可能丢数据之前先备份到 `backup\`。密码不放在这里，存系统钥匙串（`keyring`）。
//!
//! 目录（设计方案 4.1）：
//!
//! ```text
//! 文档\PDM Reader\                 Mac 上是“文稿\PDM Reader”
//!   直销 3.8.sqlite                一个项目一个文件
//!   backup\                        写入前的备份
//!   settings.json                  窗口大小、上次打开的项目、数据源列表（不含密码）
//!   logs\app.log
//! ```
//!
//! - [`settings`]：settings.json
//! - [`schema`]：数据文件的打开、建表和升级，三层合并后的两个视图也在这里
//! - [`project`]：项目清单、从 pdm 新建项目、手工备注
//! - [`query`]：表清单和表详情
//! - [`search`]：搜表、搜字段
//! - [`backup`]：写入前备份数据文件到 `backup\`
//! - [`cleanup`]：清理“库中不存在”的表和字段
//! - [`import`]：导入同事的数据文件，新增或者合并

pub mod backup;
pub mod cleanup;
pub mod import;
pub mod project;
pub mod query;
pub mod schema;
pub mod search;
pub mod settings;

/// 数据目录里的全部项目。界面要什么都从它这里拿
pub use query::Library;

use std::path::{Path, PathBuf};

use thiserror::Error;

pub const SETTINGS_FILE: &str = "settings.json";
/// 数据文件的扩展名。用标准的 .sqlite，别的工具一看就知道是什么（2026-11-28 用户定的）
pub const PROJECT_EXT: &str = "sqlite";
/// 旧版数据文件的扩展名，照样打开
pub const LEGACY_PROJECT_EXT: &str = "pdmreader";
/// 便携模式的标记：exe 旁边有这个文件，数据（数据文件、settings.json、日志、备份）
/// 就存在 exe 所在的目录，整个文件夹拷走就是全部（2026-11-28 用户要求，给绿色版用）
pub const PORTABLE_MARKER: &str = "便携模式.txt";

/// 数据文件的扩展名，新旧都算
pub fn is_project_ext(ext: &str) -> bool {
    ext.eq_ignore_ascii_case(PROJECT_EXT) || ext.eq_ignore_ascii_case(LEGACY_PROJECT_EXT)
}
/// 数据目录在“文档”下的名字。Windows 和 Mac 用同一个名字
pub const DATA_DIR_NAME: &str = "PDM Reader";

pub type Result<T> = std::result::Result<T, StorageError>;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("读不了“{path}”：{source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("数据文件“{path}”出了问题：{source}")]
    Sqlite {
        path: String,
        #[source]
        source: rusqlite::Error,
    },
    #[error("{0}")]
    Settings(String),
    #[error("“{0}”不是 PDM Reader 的数据文件")]
    NotAProject(String),
    #[error("“{path}”是更新版本的 PDM Reader 存的，这个版本读不了。请把 PDM Reader 升级到最新")]
    NewerVersion { path: String },
    #[error("“{path}”是老版本的 PDM Reader 存的，要先升级一次才读得了")]
    NeedsUpgrade { path: String },
    #[error("找不到这个项目。数据文件可能被移走或者改名了，重新用“打开项目”打开一次就好")]
    ProjectNotFound,
    #[error("{0}")]
    Import(String),
    #[error("{0}")]
    ProjectName(String),
}

pub fn io(path: &Path, source: std::io::Error) -> StorageError {
    StorageError::Io {
        path: path.display().to_string(),
        source,
    }
}

pub fn sqlite(path: &Path, source: rusqlite::Error) -> StorageError {
    StorageError::Sqlite {
        path: path.display().to_string(),
        source,
    }
}

/// 数据目录。默认在“文档\PDM Reader”；settings.json 里的 dataDir 改过就用改过的。
///
/// settings.json 自己一直放在默认的位置，不然数据目录一改就找不到它了。
pub fn data_dir(documents: &Path) -> Result<PathBuf> {
    let default = documents.join(DATA_DIR_NAME);
    let settings = settings::load(&default.join(SETTINGS_FILE))?;
    Ok(settings.data_dir.map_or_else(|| default, PathBuf::from))
}
