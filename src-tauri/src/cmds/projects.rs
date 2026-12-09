//! 项目和设置相关的命令：项目清单、打开 pdm 新建项目、上次打开的项目。

use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::State;

use super::{AppState, run};
use crate::pdm::{self, PdmError};
use crate::storage::import::{ImportPlan, Imported, NoteKey};
use crate::storage::project::{self, Project};
use crate::storage::settings::{self, Settings};
use crate::storage::{self, Library};

/// 数据目录里所有的项目（设计方案 5.2）。只读每个数据文件里的属性和数量，不连库，也不读 pdm
#[tauri::command]
pub async fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>, String> {
    let data_dir = state.data_dir.clone();
    run("读取项目清单", move || {
        Ok(Library::scan(&data_dir).projects)
    })
    .await
}

/// 打开一个 pdm 新建项目（设计方案 5.1）。项目名默认取 pdm 的文件名，重名时加序号。
/// pdm 只在这时读这一次
#[tauri::command]
pub async fn open_pdm(state: State<'_, AppState>, path: String) -> Result<Project, String> {
    let data_dir = state.data_dir.clone();
    let created = tauri::async_runtime::spawn_blocking(move || -> Result<Project, String> {
        let path = PathBuf::from(path);
        let model = pdm::parse_file(&path).map_err(|e| e.to_string())?;
        if model.tables.is_empty() {
            return Err(PdmError::NoTables.to_string());
        }
        crate::storage::project::create(&data_dir, &path, &model).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?;
    match &created {
        Ok(project) => tracing::info!(project = %project.name, "新建了项目"),
        Err(e) => tracing::error!("新建项目失败：{e}"),
    }
    created
}

/// 读 settings.json。界面靠它知道上次打开的是哪个项目
#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> Result<Settings, String> {
    let path = state.settings_path.clone();
    run("读 settings.json", move || {
        crate::storage::settings::load(&path)
    })
    .await
}

/// 记下上次打开的项目。关掉程序再打开时回到它
#[tauri::command]
pub async fn set_last_project(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> Result<(), String> {
    let path = state.settings_path.clone();
    run("写 settings.json", move || {
        crate::storage::settings::update(&path, |settings| {
            settings.last_project = project_id.clone()
        })
    })
    .await
}

/// 启动时界面要的一切，一次给齐（设计方案 5.2）：设置、数据目录、能不能连库、项目清单。
/// 启动的头几个 IPC 每个都要一两百毫秒，合成一个少等几回
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BootData {
    pub settings: Settings,
    pub data_dir: String,
    /// 数据目录是不是 exe 所在的目录（便携模式，exe 旁边有“便携模式.txt”）
    pub portable: bool,
    /// 这个版本能不能连库同步。Windows 上能，Mac 第一版不能（设计方案 5.3）
    pub can_sync: bool,
    pub projects: Vec<Project>,
}

#[tauri::command]
pub async fn boot_data(state: State<'_, AppState>) -> Result<BootData, String> {
    let library = state.library();
    Ok(BootData {
        settings: settings::load(&state.settings_path).unwrap_or_else(|e| {
            tracing::warn!("settings.json 读不出来，先按默认的来：{e}");
            Settings::default()
        }),
        data_dir: state.data_dir.display().to_string(),
        portable: std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
            .is_some_and(|dir| dir.join(storage::PORTABLE_MARKER).exists()),
        can_sync: cfg!(all(windows, not(no_db))),
        projects: library.projects,
    })
}

/// 删除一个项目（2026-11-28 用户要求）：数据文件和它在 backup 里的备份一起放进回收站。
/// 有同步正在进行时拒绝：数据文件正被同步占用，删了也会失败
#[tauri::command]
pub async fn delete_project(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<usize, String> {
    if state.syncing() {
        return Err("有一个同步正在进行，等它做完或者先取消，再删项目".into());
    }
    let library = state.library();
    run("删除项目", move || {
        let project = library.get(&project_id)?;
        project::remove(&library.data_dir, project)
    })
    .await
}

/// 看看导入一个数据文件会怎么处理（设计方案 5.6）：本机没有这个项目就是新增，有的话合并。
/// 只看不改。界面上把将怎么处理告诉用户，用户点了“导入”才真做
#[tauri::command]
pub async fn plan_import(state: State<'_, AppState>, path: String) -> Result<ImportPlan, String> {
    let library = state.library();
    run("读取要导入的数据文件", move || {
        library.plan_import(Path::new(&path))
    })
    .await
}

/// 导入一个数据文件（设计方案 5.6）。合并前先备份本机的数据文件。
/// `take_theirs` 是两边都写了、内容不一样的备注里，决定用同事那边的那些
#[tauri::command]
pub async fn run_import(
    state: State<'_, AppState>,
    path: String,
    take_theirs: Vec<NoteKey>,
) -> Result<Imported, String> {
    let library = state.library();
    run("导入数据文件", move || {
        library.import(Path::new(&path), &take_theirs)
    })
    .await
}
