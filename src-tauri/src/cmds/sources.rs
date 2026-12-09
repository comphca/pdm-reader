//! 数据源的删除和比对项的命令。新建和修改在 `connect_source` 里：连上了才保存。
//! 数据源的连接信息记在 settings.json，密码记在系统钥匙串。

use tauri::State;

use super::AppState;
use crate::storage::settings::{self, Settings, Source};

/// 删掉一个数据源，连它在钥匙串里的密码一起。返回剩下的数据源
#[tauri::command]
pub async fn delete_source(
    state: State<'_, AppState>,
    source_id: String,
) -> Result<Vec<Source>, String> {
    let path = state.settings_path.clone();
    let secrets = state.secrets.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let removed = settings::update(&path, |settings| settings.remove_source(&source_id))
            .map_err(|e| e.to_string())?;
        if let Some(removed) = removed {
            tracing::info!(source = %removed.name, "删掉了数据源");
            // 密码删不掉不要紧，它已经不和任何数据源连着了
            if let Err(e) = secrets.delete(&source_id) {
                tracing::warn!("数据源的密码没从钥匙串里删掉：{e}");
            }
        }
        let sources = settings::load(&path).map_err(|e| e.to_string())?.sources;
        Ok(sources)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// 记下勾了哪些比对项（设计方案 5.3 的“预留的扩展方式”）
#[tauri::command]
pub async fn set_compare(state: State<'_, AppState>, ids: Vec<String>) -> Result<Settings, String> {
    let path = state.settings_path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        settings::update(&path, |settings| settings.compare = ids.clone())
            .map_err(|e| e.to_string())?;
        settings::load(&path).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
