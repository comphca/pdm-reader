//! 表清单、搜索、表详情的命令。都是只读的。

use tauri::State;

use super::{AppState, run};
use crate::storage::query::{InProject, ListOptions, Scope, TableDetail, TableRow};
use crate::storage::search::{FIELD_CAP, FieldSearch, TableHit};

/// 一个范围里的表清单。库里已经不存在的表默认不列，`options.show_gone` 为真时才列
#[tauri::command]
pub async fn table_rows(
    state: State<'_, AppState>,
    scope: Scope,
    options: ListOptions,
) -> Result<Vec<InProject<TableRow>>, String> {
    let library = state.library();
    run("读取表清单", move || {
        library.table_rows(&scope, options)
    })
    .await
}

/// 搜表。没有关键字时就是表清单，每条的分数都是 0
#[tauri::command]
pub async fn search_tables(
    state: State<'_, AppState>,
    query: String,
    scope: Scope,
    options: ListOptions,
) -> Result<Vec<InProject<TableHit>>, String> {
    let library = state.library();
    run("搜表", move || {
        library.search_tables(&query, &scope, options)
    })
    .await
}

/// 搜字段。只要第 `offset` 条开始的 `limit` 条，总数在 `total` 里
#[tauri::command]
pub async fn search_fields(
    state: State<'_, AppState>,
    query: String,
    scope: Scope,
    show_gone: bool,
    offset: u32,
    limit: Option<u32>,
) -> Result<FieldSearch, String> {
    let library = state.library();
    let limit = limit.unwrap_or(FIELD_CAP);
    run("搜字段", move || {
        library.search_fields(&query, &scope, show_gone, offset, limit)
    })
    .await
}

/// 一张表的详情：字段、备注，还有所属项目的属性
#[tauri::command]
pub async fn table_detail(
    state: State<'_, AppState>,
    project_id: String,
    key: String,
) -> Result<Option<TableDetail>, String> {
    let library = state.library();
    run("读取表详情", move || {
        library.table_detail(&project_id, &key)
    })
    .await
}
