//! 导出的命令。

use std::path::Path;

use serde::Serialize;
use tauri::State;

use super::AppState;
use crate::export::{ExportScope, ExportTable};
use crate::storage::Library;

/// 一次导出的结果
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Exported {
    /// 建议保存成的文件名，例如 `TORDER.html`、`TORDER_等3个表.xlsx`
    pub file_name: String,
    /// 写到了哪里。只是预览、或者只要文件名时是 `None`
    pub path: Option<String>,
    /// HTML 的内容。只有预览 HTML 时才有
    pub html: Option<String>,
}

/// 导出（设计方案 5.9）。范围可以是当前表、清单里的表、整个项目。
///
/// `format` 是 `html` 或 `xlsx`。`path` 给了就写到这个文件；
/// 没给的时候，HTML 返回内容让界面预览，Excel 只返回该用的文件名（界面先拿它去问用户存到哪里）
#[tauri::command]
pub async fn export(
    state: State<'_, AppState>,
    scope: ExportScope,
    format: String,
    path: Option<String>,
) -> Result<Exported, String> {
    let library = state.library();
    let result = tauri::async_runtime::spawn_blocking(move || -> Result<Exported, String> {
        let tables = load(&library, &scope)?;
        let file_name = crate::export::file_name(&tables, &format);
        let exported = match (format.as_str(), path) {
            ("html", None) => Exported {
                file_name,
                path: None,
                html: Some(crate::export::html(&tables, &crate::export::now())),
            },
            ("html", Some(path)) => {
                std::fs::write(&path, crate::export::html(&tables, &crate::export::now()))
                    .map_err(|e| format!("写不了“{path}”：{e}"))?;
                Exported {
                    file_name,
                    path: Some(path),
                    html: None,
                }
            }
            ("xlsx", None) => Exported {
                file_name,
                path: None,
                html: None,
            },
            ("xlsx", Some(path)) => {
                crate::export::xlsx(&tables, Path::new(&path)).map_err(|e| e.to_string())?;
                Exported {
                    file_name,
                    path: Some(path),
                    html: None,
                }
            }
            _ => return Err(format!("不认识的导出格式：{format}")),
        };
        tracing::info!(
            format,
            tables = tables.len(),
            columns = tables.iter().map(|table| table.columns.len()).sum::<usize>(),
            path = ?exported.path,
            "导出完成"
        );
        Ok(exported)
    })
    .await
    .map_err(|e| e.to_string())?;
    if let Err(e) = &result {
        tracing::error!("导出失败：{e}");
    }
    result
}

/// 读出要导出的表，出错时变成给人看的一句话
fn load(library: &Library, scope: &ExportScope) -> Result<Vec<ExportTable>, String> {
    crate::export::load(library, scope).map_err(|e| e.to_string())
}
