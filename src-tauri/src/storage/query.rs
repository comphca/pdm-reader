//! 表清单和表详情。都从 v_table、v_column 里取，规则在 schema 里。
//!
//! 范围可以是全部项目、一个项目或一个项目里的一个模块，所以这里的函数都是“一组项目”上的：
//! 逐个打开数据文件去查，再把结果并起来。

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::cleanup::{self, Cleaned, GoneObjects};
use super::project::{self, Note, Project};
use super::{Result, StorageError, schema, sqlite};

/// 数据目录里的全部项目。界面要什么都从它这里拿
#[derive(Debug, Clone)]
pub struct Library {
    pub data_dir: PathBuf,
    pub projects: Vec<Project>,
}

/// 范围三选一：全部项目、一个项目、一个项目里的一个模块
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Scope {
    /// `None` 是全部项目
    pub project: Option<String>,
    /// 只看这个模块。不指定项目时没有意义，会被忽略
    pub module: Option<String>,
    /// 只看没分模块的表（左边列表上的“未分模块”）。不看具体模块时才有意义
    pub unassigned: bool,
}

impl Scope {
    /// 模块那一半的条件
    pub fn module_filter(&self) -> ModuleFilter<'_> {
        ModuleFilter {
            module: self.module.as_deref(),
            unassigned: self.unassigned,
        }
    }
}

/// 模块那一半的条件：看哪个模块，或者只看没分模块的
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ModuleFilter<'a> {
    pub module: Option<&'a str>,
    pub unassigned: bool,
}

impl Library {
    /// 扫描数据目录，列出所有项目
    pub fn scan(data_dir: impl Into<PathBuf>) -> Library {
        let data_dir = data_dir.into();
        let projects = project::scan(&data_dir);
        Library { data_dir, projects }
    }

    pub fn get(&self, id: &str) -> Result<&Project> {
        self.projects
            .iter()
            .find(|project| project.id == id)
            .ok_or(StorageError::ProjectNotFound)
    }

    /// 范围里的项目。“全部项目”就是所有的
    pub fn in_scope(&self, scope: &Scope) -> Result<Vec<&Project>> {
        match &scope.project {
            Some(id) => Ok(vec![self.get(id)?]),
            None => Ok(self.projects.iter().collect()),
        }
    }

    /// 以只读方式打开一个项目的数据文件
    pub fn open(&self, project: &Project) -> Result<Connection> {
        schema::open(Path::new(&project.path), false)
    }

    /// 以可写方式打开
    pub fn open_writable(&self, project: &Project) -> Result<Connection> {
        schema::open(Path::new(&project.path), true)
    }
}

/// 带上所属项目的一行。范围是“全部项目”时，清单里要显示是哪个项目的
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InProject<T> {
    pub project_id: String,
    pub project_name: String,
    #[serde(flatten)]
    pub item: T,
}

impl Library {
    pub(super) fn wrap<T>(&self, project: &Project, item: T) -> InProject<T> {
        InProject {
            project_id: project.id.clone(),
            project_name: project.name.clone(),
            item,
        }
    }
}

/// 上次同步比出来的角标。`kind` 是 `new`（这次新增的表）或 `change`（有变更的表），
/// `note` 是变更的说明，例如“新增 2 个字段、1 个字段长度变更”
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Mark {
    pub kind: String,
    pub note: String,
}

/// 从查询结果的一行里读出角标。没有角标时两列都是空的
fn read_mark(row: &rusqlite::Row<'_>, kind: usize, note: usize) -> rusqlite::Result<Option<Mark>> {
    let kind: Option<String> = row.get(kind)?;
    let Some(kind) = kind else {
        return Ok(None);
    };
    Ok(Some(Mark {
        kind,
        note: row.get(note)?,
    }))
}

/// 表清单里的一行
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRow {
    pub key: String,
    pub name: String,
    pub name_zh: Option<String>,
    /// 中文名取的是手工备注的第一行
    pub name_zh_manual: bool,
    /// `table` 或 `view`
    pub kind: String,
    /// 不算库里已经不存在的字段
    pub field_count: u64,
    pub module: Option<String>,
    pub gone: bool,
    pub mark: Option<Mark>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SortKey {
    Name,
    NameZh,
    FieldCount,
}

/// 表清单怎么排、要不要列出库里已经不存在的
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ListOptions {
    pub show_gone: bool,
    pub sort: SortKey,
    pub descending: bool,
}

impl Default for ListOptions {
    fn default() -> Self {
        ListOptions {
            show_gone: false,
            sort: SortKey::Name,
            descending: false,
        }
    }
}

/// 查询结果的一行 → 表清单里的一行
pub(crate) fn read_table_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TableRow> {
    Ok(TableRow {
        key: row.get(0)?,
        name: row.get(1)?,
        name_zh: row.get(2)?,
        name_zh_manual: row.get(3)?,
        kind: row.get(4)?,
        field_count: row.get::<_, i64>(5)? as u64,
        module: row.get(6)?,
        gone: row.get(7)?,
        mark: read_mark(row, 8, 9)?,
    })
}

/// 每张表有几个字段（不算库里已经不存在的）。整体扫一遍再按表分组。
/// 不要每张表用一个子查询去数：表多的时候那样要把视图扫上千遍
pub(super) const FIELD_COUNTS: &str =
    "SELECT table_key, COUNT(*) AS field_count FROM v_column WHERE NOT gone GROUP BY table_key";

/// 清单里每一行的 SQL。最后两列是角标
const TABLE_ROW: &str = "SELECT t.key, t.name, t.name_zh, t.name_zh_manual, t.kind,
       COALESCE(f.field_count, 0) AS field_count,
       t.module, t.gone, t.mark_kind, t.mark_note
  FROM v_table t
  LEFT JOIN (SELECT table_key, COUNT(*) AS field_count FROM v_column WHERE NOT gone GROUP BY table_key) f
    ON f.table_key = t.key";

/// 一个项目里的表清单，不带关键字
pub(super) fn list_tables(
    conn: &Connection,
    path: &Path,
    filter: ModuleFilter,
    options: ListOptions,
) -> Result<Vec<TableRow>> {
    // 名字不区分大小写排。空的中文名排在最前面，倒过来的时候排在最后
    let (order, tie) = match options.sort {
        SortKey::Name => ("t.name COLLATE NOCASE", "t.name COLLATE NOCASE"),
        SortKey::NameZh => ("t.name_zh COLLATE NOCASE", "t.name COLLATE NOCASE"),
        SortKey::FieldCount => ("field_count", "t.name COLLATE NOCASE"),
    };
    let sql = format!(
        "{TABLE_ROW}
          WHERE (:show_gone OR NOT t.gone)
            AND (:module IS NULL OR t.module = :module)
            AND (NOT :unassigned OR t.module IS NULL)
          ORDER BY {order} {dir}, {tie} {dir}",
        dir = if options.descending { "DESC" } else { "ASC" }
    );
    let mut statement = conn.prepare_cached(&sql).map_err(|e| sqlite(path, e))?;
    let mut rows = statement
        .query(rusqlite::named_params! {
            ":show_gone": options.show_gone,
            ":module": filter.module,
            ":unassigned": filter.unassigned,
        })
        .map_err(|e| sqlite(path, e))?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(|e| sqlite(path, e))? {
        out.push(read_table_row(row).map_err(|e| sqlite(path, e))?);
    }
    Ok(out)
}

impl Library {
    /// 范围里的表清单
    pub fn table_rows(
        &self,
        scope: &Scope,
        options: ListOptions,
    ) -> Result<Vec<InProject<TableRow>>> {
        let mut out = Vec::new();
        for project in self.in_scope(scope)? {
            let conn = self.open(project)?;
            for row in list_tables(
                &conn,
                Path::new(&project.path),
                scope.module_filter(),
                options,
            )? {
                out.push(self.wrap(project, row));
            }
        }
        // 几个项目的结果并在一起以后要重新排一次
        sort_table_rows(&mut out, options);
        Ok(out)
    }
}

/// 把几个项目的表清单按清单的排法排好。
/// 先正着排，要倒序时把整个清单翻过来：这样名字相同的几行也跟着倒过来，和原型一样
fn sort_table_rows(rows: &mut [InProject<TableRow>], options: ListOptions) {
    let lower = |text: &str| text.to_lowercase();
    rows.sort_by(|a, b| {
        let order = match options.sort {
            SortKey::Name => lower(&a.item.name).cmp(&lower(&b.item.name)),
            SortKey::NameZh => a
                .item
                .name_zh
                .as_deref()
                .unwrap_or("")
                .to_lowercase()
                .cmp(&b.item.name_zh.as_deref().unwrap_or("").to_lowercase()),
            SortKey::FieldCount => a.item.field_count.cmp(&b.item.field_count),
        };
        order.then_with(|| lower(&a.item.name).cmp(&lower(&b.item.name)))
    });
    if options.descending {
        rows.reverse();
    }
}

/// 字段表格里的一行
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnRow {
    pub key: String,
    pub name: String,
    pub name_zh: Option<String>,
    pub name_zh_manual: bool,
    pub data_type: Option<String>,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub is_pk: bool,
    pub comment: Option<String>,
    pub gone: bool,
    pub position: u32,
    pub note: Option<Note>,
}

/// 表详情：表本身、它的字段和备注，还有所属的项目（表头上的标签要用）
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableDetail {
    pub key: String,
    pub name: String,
    pub name_zh: Option<String>,
    pub name_zh_manual: bool,
    pub kind: String,
    pub module: Option<String>,
    pub gone: bool,
    pub comment: Option<String>,
    pub note: Option<Note>,
    pub mark: Option<Mark>,
    pub columns: Vec<ColumnRow>,
    pub project: Project,
}

impl Library {
    /// 一张表的详情。项目里没有这张表时返回 `None`
    pub fn table_detail(&self, project_id: &str, key: &str) -> Result<Option<TableDetail>> {
        let project = self.get(project_id)?;
        let path = Path::new(&project.path);
        let conn = self.open(project)?;
        // 键不分大小写，传进来什么写法都行
        let key = crate::pdm::match_key(key);
        let table = conn
            .query_row(
                "SELECT key, name, name_zh, name_zh_manual, kind, module, gone, comment,
                        note, note_author, note_updated_at, mark_kind, mark_note
                   FROM v_table WHERE key = ?1",
                [key.as_str()],
                |row| {
                    Ok(TableDetail {
                        key: row.get(0)?,
                        name: row.get(1)?,
                        name_zh: row.get(2)?,
                        name_zh_manual: row.get(3)?,
                        kind: row.get(4)?,
                        module: row.get(5)?,
                        gone: row.get(6)?,
                        comment: row.get(7)?,
                        note: project::note_of(row, 8, 9, 10)?,
                        mark: read_mark(row, 11, 12)?,
                        columns: Vec::new(),
                        project: project.clone(),
                    })
                },
            )
            .optional()
            .map_err(|e| sqlite(path, e))?;
        let Some(mut table) = table else {
            return Ok(None);
        };
        let mut statement = conn
            .prepare_cached(
                "SELECT key, name, name_zh, name_zh_manual, data_type, nullable, default_value, is_pk,
                        comment, gone, position, note, note_author, note_updated_at
                   FROM v_column WHERE table_key = ?1 ORDER BY position",
            )
            .map_err(|e| sqlite(path, e))?;
        table.columns = statement
            .query([key.as_str()])
            .map_err(|e| sqlite(path, e))?
            .read_all(|row| {
                Ok(ColumnRow {
                    key: row.get(0)?,
                    name: row.get(1)?,
                    name_zh: row.get(2)?,
                    name_zh_manual: row.get(3)?,
                    data_type: row.get(4)?,
                    nullable: row.get(5)?,
                    default_value: row.get(6)?,
                    is_pk: row.get(7)?,
                    comment: row.get(8)?,
                    gone: row.get(9)?,
                    position: row.get::<_, i64>(10)? as u32,
                    note: project::note_of(row, 11, 12, 13)?,
                })
            })
            .map_err(|e| sqlite(path, e))?;
        Ok(Some(table))
    }

    /// 列出一个项目里库里已经不存在的表和字段（设计方案 5.5）。给了 `table_key` 就只看这一张表
    pub fn gone_objects(&self, project_id: &str, table_key: Option<&str>) -> Result<GoneObjects> {
        let project = self.get(project_id)?;
        let path = Path::new(&project.path);
        let conn = self.open(project)?;
        cleanup::list(&conn, path, table_key)
    }

    /// 清理“库中不存在”的表和字段。先备份；只删 `targets` 里现在确实已经不存在的
    pub fn cleanup_gone(&self, project_id: &str, targets: &GoneObjects) -> Result<Cleaned> {
        let project = self.get(project_id)?;
        let path = Path::new(&project.path);
        let mut conn = self.open_writable(project)?;
        cleanup::cleanup(&mut conn, path, &self.data_dir, targets)
    }
}

/// 逐行读完一个查询的结果
trait ReadAll {
    fn read_all<T>(
        self,
        read: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Vec<T>>;
}

impl ReadAll for rusqlite::Rows<'_> {
    fn read_all<T>(
        mut self,
        read: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<Vec<T>> {
        let mut out = Vec::new();
        while let Some(row) = self.next()? {
            out.push(read(row)?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdm::{PdmColumn, PdmKind, PdmModel, PdmTable};
    use crate::test_support::TempDir;

    /// 两个项目：甲有一张表在模块 sale 里、一张没分模块；乙有一张同名不同大小写的表
    fn library() -> (TempDir, Library) {
        let dir = TempDir::new("library");
        let table =
            |name: &str, key: &str, name_zh: Option<&str>, module: Option<&str>, fields: usize| {
                PdmTable {
                    name: name.into(),
                    key: key.into(),
                    kind: PdmKind::Table,
                    name_zh: name_zh.map(str::to_string),
                    comment: None,
                    module: module.map(str::to_string),
                    position: 1,
                    columns: (0..fields)
                        .map(|index| PdmColumn {
                            name: format!("C_{index}"),
                            key: format!("C_{index}"),
                            name_zh: None,
                            comment: None,
                            data_type: Some("VARCHAR2(10)".into()),
                            length: Some(10),
                            precision: None,
                            scale: None,
                            mandatory: None,
                            default_value: None,
                            is_pk: index == 0,
                            position: index as u32 + 1,
                        })
                        .collect(),
                }
            };
        let model = |tables: Vec<PdmTable>| PdmModel {
            name: String::new(),
            code: String::new(),
            target: String::new(),
            designer_version: String::new(),
            tables,
            stats: Default::default(),
        };
        let jia = dir.path().join("甲.pdm");
        std::fs::write(&jia, "<o:Model/>").unwrap();
        crate::storage::project::create(
            dir.path(),
            &jia,
            &model(vec![
                table("TORDER", "TORDER", Some("订单"), Some("sale"), 3),
                table("tuser", "TUSER", None, None, 1),
            ]),
        )
        .unwrap();
        let yi = dir.path().join("乙.pdm");
        std::fs::write(&yi, "<o:Model/>").unwrap();
        crate::storage::project::create(
            dir.path(),
            &yi,
            &model(vec![table("torder", "TORDER", Some("乙的订单"), None, 2)]),
        )
        .unwrap();
        let library = Library::scan(dir.path());
        assert_eq!(library.projects.len(), 2);
        (dir, library)
    }

    fn names(rows: &[InProject<TableRow>]) -> Vec<(char, &str, u64)> {
        rows.iter()
            .map(|row| {
                (
                    row.project_name.chars().next().unwrap(),
                    row.item.name.as_str(),
                    row.item.field_count,
                )
            })
            .collect()
    }

    #[test]
    fn 全部项目的表清单按名字排() {
        let (_dir, library) = library();
        let rows = library
            .table_rows(&Scope::default(), ListOptions::default())
            .unwrap();
        assert_eq!(
            names(&rows),
            [('乙', "torder", 2), ('甲', "TORDER", 3), ('甲', "tuser", 1)]
        );
        let descending = ListOptions {
            descending: true,
            ..ListOptions::default()
        };
        assert_eq!(
            names(&library.table_rows(&Scope::default(), descending).unwrap()),
            [('甲', "tuser", 1), ('甲', "TORDER", 3), ('乙', "torder", 2)]
        );
        let by_fields = ListOptions {
            sort: SortKey::FieldCount,
            ..ListOptions::default()
        };
        assert_eq!(
            names(&library.table_rows(&Scope::default(), by_fields).unwrap()),
            [('甲', "tuser", 1), ('乙', "torder", 2), ('甲', "TORDER", 3)]
        );
    }

    /// 项目清单里甲排在乙后面：按名字排，“乙”的字码比“甲”小
    fn project(library: &Library, name: &str) -> String {
        library
            .projects
            .iter()
            .find(|project| project.name == name)
            .unwrap()
            .id
            .clone()
    }

    #[test]
    fn 一个项目和一个模块的范围() {
        let (_dir, library) = library();
        let jia = project(&library, "甲");
        let scope = Scope {
            project: Some(jia.clone()),
            ..Scope::default()
        };
        assert_eq!(
            names(&library.table_rows(&scope, ListOptions::default()).unwrap()),
            [('甲', "TORDER", 3), ('甲', "tuser", 1)]
        );
        let scope = Scope {
            project: Some(jia.clone()),
            module: Some("sale".into()),
            ..Scope::default()
        };
        assert_eq!(
            names(&library.table_rows(&scope, ListOptions::default()).unwrap()),
            [('甲', "TORDER", 3)]
        );
        // 左边列表上的“未分模块”
        let scope = Scope {
            project: Some(jia.clone()),
            unassigned: true,
            ..Scope::default()
        };
        assert_eq!(
            names(&library.table_rows(&scope, ListOptions::default()).unwrap()),
            [('甲', "tuser", 1)]
        );
        assert!(library.get("不存在的").is_err());
        assert!(
            library
                .table_rows(
                    &Scope {
                        project: Some("不存在的".into()),
                        ..Scope::default()
                    },
                    ListOptions::default()
                )
                .is_err()
        );
    }

    /// 返回给界面的东西，字段名都得是驼峰的：界面按驼峰读。
    /// 漏了标注的话界面读不到这个字段，又不会报错，只会显示成空的
    fn assert_camel_keys(value: &serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                for (key, child) in map {
                    assert!(!key.contains('_'), "字段 {key} 不是驼峰的，界面会读不到");
                    assert_camel_keys(child);
                }
            }
            serde_json::Value::Array(items) => items.iter().for_each(assert_camel_keys),
            _ => {}
        }
    }

    #[test]
    fn 界面发来的范围和清单选项能认出来() {
        // 界面发的是驼峰的 JSON，写法见 src/types.ts 的 Scope 和 ListOptions
        let scope: Scope =
            serde_json::from_str(r#"{"project":"p1","module":null,"unassigned":true}"#).unwrap();
        assert_eq!(
            scope,
            Scope {
                project: Some("p1".into()),
                module: None,
                unassigned: true
            }
        );
        let scope: Scope = serde_json::from_str("{}").unwrap();
        assert_eq!(scope, Scope::default(), "什么都不给就是全部项目");
        let options: ListOptions =
            serde_json::from_str(r#"{"showGone":true,"sort":"nameZh","descending":true}"#).unwrap();
        assert_eq!(
            options,
            ListOptions {
                show_gone: true,
                sort: SortKey::NameZh,
                descending: true
            }
        );
        // 排法的名字不认识要报错，不能悄悄换成别的
        assert!(
            serde_json::from_str::<ListOptions>(
                r#"{"showGone":false,"sort":"score","descending":false}"#
            )
            .is_err()
        );
    }

    #[test]
    fn 返回给界面的字段名都是驼峰的() {
        let (_dir, library) = library();
        let all = Scope::default();
        let rows = library.table_rows(&all, ListOptions::default()).unwrap();
        assert!(!rows.is_empty());
        assert_camel_keys(&serde_json::to_value(&rows).unwrap());
        let hits = library
            .search_tables("torder", &all, ListOptions::default())
            .unwrap();
        assert!(!hits.is_empty());
        assert_camel_keys(&serde_json::to_value(&hits).unwrap());
        let found = library.search_fields("c_", &all, false, 0, 10).unwrap();
        assert!(!found.rows.is_empty());
        assert_camel_keys(&serde_json::to_value(&found).unwrap());
        let detail = library
            .table_detail(&library.projects[0].id, "torder")
            .unwrap()
            .unwrap();
        assert_camel_keys(&serde_json::to_value(&detail).unwrap());
        assert_camel_keys(&serde_json::to_value(&library.projects).unwrap());
    }

    #[test]
    fn 表详情带上字段和项目() {
        let (_dir, library) = library();
        let jia = project(&library, "甲");
        let detail = library.table_detail(&jia, "TORDER").unwrap().unwrap();
        assert_eq!(detail.name, "TORDER");
        assert_eq!(detail.name_zh.as_deref(), Some("订单"));
        assert_eq!(detail.module.as_deref(), Some("sale"));
        assert_eq!(detail.columns.len(), 3);
        assert!(detail.columns[0].is_pk);
        assert!(!detail.columns[1].is_pk);
        assert_eq!(detail.columns[0].data_type.as_deref(), Some("VARCHAR2(10)"));
        assert_eq!(detail.project.name, "甲");
        // 键不分大小写
        assert_eq!(
            library.table_detail(&jia, "torder").unwrap().unwrap().name,
            "TORDER"
        );
        assert!(library.table_detail(&jia, "NOPE").unwrap().is_none());
    }
}
