//! “库中不存在”的命令（设计方案 5.5）：列出来、清理。Mac 上也有，从 Windows 拷过去的数据文件同样要能清理。

use tauri::State;

use super::{AppState, run};
use crate::storage::cleanup::{Cleaned, GoneObjects};

/// 列出一个项目里库里已经不存在的表和字段。给了 `tableKey` 就只看这一张表
#[tauri::command]
pub async fn gone_objects(
    state: State<'_, AppState>,
    project_id: String,
    table_key: Option<String>,
) -> Result<GoneObjects, String> {
    let library = state.library();
    run("列出库中不存在的表和字段", move || {
        library.gone_objects(&project_id, table_key.as_deref())
    })
    .await
}

/// 清理“库中不存在”的表和字段。先备份，再删掉它们在 pdm 层的记录和备注。
/// `targets` 是 [`gone_objects`] 列出来的那些；中间要是又同步过，已经回来了的不删
#[tauri::command]
pub async fn cleanup_gone(
    state: State<'_, AppState>,
    project_id: String,
    targets: GoneObjects,
) -> Result<Cleaned, String> {
    let library = state.library();
    run("清理库中不存在", move || {
        library.cleanup_gone(&project_id, &targets)
    })
    .await
}
