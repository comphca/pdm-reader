//! 手工备注的命令。

use std::path::Path;

use tauri::State;

use super::{AppState, run};
use crate::storage::project::{self, Note};

/// 写一条手工备注（设计方案 5.4）。内容是空的就删掉这条备注。
/// `column_key` 为空时是表级备注。记下是谁在什么时候写的。
#[tauri::command]
pub async fn set_note(
    state: State<'_, AppState>,
    project_id: String,
    table_key: String,
    column_key: Option<String>,
    content: String,
) -> Result<Option<Note>, String> {
    let library = state.library();
    let column_key = column_key.unwrap_or_default();
    run("保存手工备注", move || {
        let project = library.get(&project_id)?;
        let path = Path::new(&project.path);
        let conn = library.open_writable(project)?;
        let note = project::set_note(&conn, path, &table_key, &column_key, &content)?;
        match &note {
            Some(note) => tracing::info!(project = %project.name, table = %table_key, column = %column_key, "写了一条手工备注（{}，{} 字）", note.author, note.content.chars().count()),
            None => tracing::info!(project = %project.name, table = %table_key, column = %column_key, "删了一条手工备注"),
        }
        Ok(note)
    })
    .await
}
