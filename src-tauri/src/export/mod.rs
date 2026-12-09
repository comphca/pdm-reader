//! 导出（M1）。
//!
//! Excel 用 `rust_xlsxwriter`：一张汇总表，每行一个字段。
//! HTML：单个网页文件，可以直接发给同事看。两种都带上手工备注。
//!
//! 导出的范围（设计方案 5.9）：当前表、当前列表里的表、整个项目。
//! 先把要导出的表读成 [`ExportTable`]，两种格式都从它生成，所以内容一定是一样的。
//! 清单里“库中不存在”的表和字段照样导出：它们还在字典里，要到清理以后才导不出。

mod html;
mod xlsx;

use std::collections::HashMap;
use std::path::Path;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::pdm::match_key;
use crate::storage::project::Project;
use crate::storage::query::Library;
use crate::storage::{StorageError, sqlite};

pub type Result<T> = std::result::Result<T, ExportError>;

#[derive(Debug, Error)]
pub enum ExportError {
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error("写不了“{path}”：{source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("生成 Excel 失败：{source}")]
    Xlsx {
        #[source]
        source: rust_xlsxwriter::XlsxError,
    },
    #[error("要导出的表里有 {0} 张找不到了，可能刚被清理。刷新一下再导出")]
    Missing(usize),
}

impl From<rust_xlsxwriter::XlsxError> for ExportError {
    fn from(source: rust_xlsxwriter::XlsxError) -> Self {
        ExportError::Xlsx { source }
    }
}

/// 页面的标题：都在一个项目里就是“项目名 数据字典”，跨了项目就说有几个项目
pub fn title(tables: &[ExportTable]) -> String {
    html::title(tables)
}

/// 生成单个网页文件的内容
pub fn html(tables: &[ExportTable], exported_at: &str) -> String {
    html::render(tables, exported_at)
}

/// 写出 Excel 文件
pub fn xlsx(tables: &[ExportTable], path: &Path) -> Result<()> {
    xlsx::write(tables, path)
}

/// 导出的范围。
/// `rename_all` 只管变体的名字；变体里面的字段要另外用 `rename_all_fields`，
/// 不然界面发来的 `projectId` 对不上 `project_id`，命令会报“缺少 project_id”
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ExportScope {
    /// 当前表
    Table { project_id: String, key: String },
    /// 清单里的表，按传进来的先后
    List { tables: Vec<TableRef> },
    /// 整个项目
    Project { project_id: String },
}

/// 清单里的一张表
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TableRef {
    pub project_id: String,
    pub key: String,
}

/// 要导出的一张表，已经按显示的规则合并好了
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportTable {
    pub project_name: String,
    pub key: String,
    pub name: String,
    pub name_zh: Option<String>,
    /// `table` 或 `view`
    pub kind: String,
    pub comment: Option<String>,
    pub note: Option<String>,
    pub columns: Vec<ExportColumn>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportColumn {
    pub name: String,
    pub name_zh: Option<String>,
    pub data_type: Option<String>,
    pub length: Option<i64>,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub is_pk: bool,
    pub comment: Option<String>,
    pub note: Option<String>,
}

/// 按范围把要导出的表读出来
pub fn load(library: &Library, scope: &ExportScope) -> Result<Vec<ExportTable>> {
    match scope {
        ExportScope::Project { project_id } => {
            let project = library.get(project_id)?;
            let conn = library.open(project)?;
            read(&conn, project, None)
        }
        ExportScope::Table { project_id, key } => {
            let project = library.get(project_id)?;
            let conn = library.open(project)?;
            let tables = read(&conn, project, Some(&[match_key(key)]))?;
            match tables.as_slice() {
                // 键是大写的，一张表的键只有一个，所以最多读到一张
                [table] => Ok(vec![table.clone()]),
                _ => Err(ExportError::Missing(1)),
            }
        }
        ExportScope::List { tables } => {
            // 去掉重复的，保持传进来的先后。键统一成大写，大小写不同的写法才算同一个键
            let mut wanted: Vec<TableRef> = Vec::new();
            for table in tables {
                let table = TableRef {
                    project_id: table.project_id.clone(),
                    key: match_key(&table.key),
                };
                if !wanted.contains(&table) {
                    wanted.push(table);
                }
            }
            // 每个项目的数据文件只打开一次
            let mut found: HashMap<TableRef, ExportTable> = HashMap::new();
            for project in &library.projects {
                let keys: Vec<String> = wanted
                    .iter()
                    .filter(|table| table.project_id == project.id)
                    .map(|table| match_key(&table.key))
                    .collect();
                if keys.is_empty() {
                    continue;
                }
                let conn = library.open(project)?;
                for table in read(&conn, project, Some(&keys))? {
                    found.insert(
                        TableRef {
                            project_id: project.id.clone(),
                            key: table.key.clone(),
                        },
                        table,
                    );
                }
            }
            let out: Vec<ExportTable> = wanted
                .iter()
                .filter_map(|table| found.get(table).cloned())
                .collect();
            if out.len() != wanted.len() {
                return Err(ExportError::Missing(wanted.len() - out.len()));
            }
            Ok(out)
        }
    }
}

/// 读一个项目里的表。`keys` 是 `None` 时读全部，否则只读这些表。表按 pdm 里的先后，字段按位置
fn read(conn: &Connection, project: &Project, keys: Option<&[String]>) -> Result<Vec<ExportTable>> {
    let path = Path::new(&project.path);
    let mut statement = conn
        .prepare_cached(
            "SELECT t.key, t.name, t.name_zh, t.kind, t.comment, t.note,
                    c.key, c.name, c.name_zh, c.data_type, c.length,
                    c.nullable, c.default_value, c.is_pk, c.comment, c.note
               FROM v_table t
               LEFT JOIN v_column c ON c.table_key = t.key
              ORDER BY t.position, c.position",
        )
        .map_err(|e| sqlite(path, e))?;
    let mut rows = statement.query([]).map_err(|e| sqlite(path, e))?;
    let mut out: Vec<ExportTable> = Vec::new();
    while let Some(row) = rows.next().map_err(|e| sqlite(path, e))? {
        let get = |index: usize| -> rusqlite::Result<String> { row.get(index) };
        let key = get(0).map_err(|e| sqlite(path, e))?;
        if keys.is_some_and(|keys| !keys.contains(&key)) {
            continue;
        }
        // 一张表的行是连着的，换了一张表才新建
        if out.last().is_none_or(|table| table.key != key) {
            out.push(ExportTable {
                project_name: project.name.clone(),
                key,
                name: get(1).map_err(|e| sqlite(path, e))?,
                name_zh: row.get(2).map_err(|e| sqlite(path, e))?,
                kind: get(3).map_err(|e| sqlite(path, e))?,
                comment: row.get(4).map_err(|e| sqlite(path, e))?,
                note: row.get(5).map_err(|e| sqlite(path, e))?,
                columns: Vec::new(),
            });
        }
        // 这张表一个字段都没有时，LEFT JOIN 出来的字段各列都是空的
        let Some(column): Option<String> = row.get(6).map_err(|e| sqlite(path, e))? else {
            continue;
        };
        out.last_mut()
            .expect("上面刚放进去一张表")
            .columns
            .push(ExportColumn {
                name: column,
                name_zh: row.get(8).map_err(|e| sqlite(path, e))?,
                data_type: row.get(9).map_err(|e| sqlite(path, e))?,
                length: row.get(10).map_err(|e| sqlite(path, e))?,
                nullable: row.get(11).map_err(|e| sqlite(path, e))?,
                default_value: row.get(12).map_err(|e| sqlite(path, e))?,
                is_pk: row.get(13).map_err(|e| sqlite(path, e))?,
                comment: row.get(14).map_err(|e| sqlite(path, e))?,
                note: row.get(15).map_err(|e| sqlite(path, e))?,
            });
    }
    Ok(out)
}

/// 按纯文本显示注释和手工备注，和界面上一样：去掉 HTML 标签——旧工具的编辑器偶尔在注释里留下标签；
/// 还原几个常见的实体；同一行里连续的空白压成一个空格；去掉每行首尾的空白
pub fn plain_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    // 从 < 到下一个 > 是标签。后面没有 > 的 < 不是标签，原样留着
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        match rest[open..].find('>') {
            Some(close) => {
                out.push(' ');
                rest = &rest[open + close + 1..];
            }
            None => {
                out.push_str(&rest[open..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    let out = replace_ignore_case(&out, "&nbsp;", " ");
    let out = out
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    // 行尾的回车去掉；同一行里的空白压成一个空格，行首尾的空白自然就没了
    out.split('\n')
        .map(|line| {
            line.trim_end_matches('\r')
                .split([' ', '\t'])
                .filter(|piece| !piece.is_empty())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// 不分大小写地替换。换了大小写以后字节数会变的文字（个别特殊字符）不分大小写不了，就按原样替换
fn replace_ignore_case(text: &str, from: &str, to: &str) -> String {
    let lower = text.to_lowercase();
    if lower.len() != text.len() {
        return text.replace(from, to);
    }
    let needle = from.to_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(found) = lower[at..].find(&needle) {
        let start = at + found;
        out.push_str(&text[at..start]);
        out.push_str(to);
        at = start + needle.len();
    }
    out.push_str(&text[at..]);
    out
}

/// 导出文件的名字：一张表就是表名，多张表是“第一张表的名字_等N个表”。
/// 表名里不能当文件名用的字符换成下划线，最后面的点和空格去掉
pub fn file_name(tables: &[ExportTable], extension: &str) -> String {
    let base = match tables {
        [] => "数据字典".to_string(),
        [one] => one.name.clone(),
        [first, ..] => format!("{}_等{}个表", first.name, tables.len()),
    };
    let safe: String = base
        .chars()
        .map(|c| if r#"\/:*?"<>|"#.contains(c) { '_' } else { c })
        .collect::<String>()
        .trim_end_matches(['.', ' '])
        .to_string();
    format!("{safe}.{extension}")
}

/// 导出的时间，显示在页首
pub fn now() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdm::{PdmColumn, PdmKind, PdmModel, PdmTable};
    use crate::storage::{project, schema};
    use crate::test_support::TempDir;

    fn column(name: &str, name_zh: Option<&str>, comment: Option<&str>) -> PdmColumn {
        PdmColumn {
            name: name.into(),
            key: name.to_uppercase(),
            name_zh: name_zh.map(str::to_string),
            comment: comment.map(str::to_string),
            data_type: Some("NUMBER(10)".into()),
            length: Some(10),
            precision: Some(10),
            scale: None,
            mandatory: Some(true),
            default_value: None,
            is_pk: true,
            position: 1,
        }
    }

    fn table(name: &str, kind: PdmKind, columns: Vec<PdmColumn>) -> PdmTable {
        PdmTable {
            name: name.into(),
            key: name.to_uppercase(),
            kind,
            name_zh: Some("订单".into()),
            comment: Some("<b>订单表</b>".into()),
            module: None,
            position: 1,
            columns,
        }
    }

    fn library() -> (TempDir, Library) {
        let dir = TempDir::new("export");
        let model = |mut tables: Vec<PdmTable>| {
            // 位置按先后编上号，读出来才是这个先后
            for (index, table) in tables.iter_mut().enumerate() {
                table.position = index as u32 + 1;
            }
            PdmModel {
                name: String::new(),
                code: String::new(),
                target: String::new(),
                designer_version: String::new(),
                tables,
                stats: Default::default(),
            }
        };
        let jia = dir.path().join("甲.pdm");
        std::fs::write(&jia, "<o:Model/>").unwrap();
        project::create(
            dir.path(),
            &jia,
            &model(vec![
                table(
                    "TORDER",
                    PdmKind::Table,
                    vec![
                        column("C_ID", Some("编号"), None),
                        column("EN_AMT", None, Some("金额")),
                    ],
                ),
                table("VLOG", PdmKind::View, Vec::new()),
            ]),
        )
        .unwrap();
        let yi = dir.path().join("乙.pdm");
        std::fs::write(&yi, "<o:Model/>").unwrap();
        project::create(
            dir.path(),
            &yi,
            &model(vec![table(
                "TCUST",
                PdmKind::Table,
                vec![column("C_NO", None, None)],
            )]),
        )
        .unwrap();
        let library = Library::scan(dir.path());
        (dir, library)
    }

    fn project_id(library: &Library, name: &str) -> String {
        library
            .projects
            .iter()
            .find(|project| project.name == name)
            .unwrap()
            .id
            .clone()
    }

    #[test]
    fn 按范围读出要导出的表() {
        let (_dir, library) = library();
        let jia = project_id(&library, "甲");
        let yi = project_id(&library, "乙");

        // 整个项目：视图也在，没有字段的视图也在
        let tables = load(
            &library,
            &ExportScope::Project {
                project_id: jia.clone(),
            },
        )
        .unwrap();
        assert_eq!(
            tables.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["TORDER", "VLOG"]
        );
        assert_eq!(tables[0].project_name, "甲");
        assert_eq!(tables[0].name_zh.as_deref(), Some("订单"));
        assert!(tables[1].columns.is_empty());
        let first = &tables[0].columns[0];
        assert_eq!(first.name, "C_ID");
        assert_eq!(first.data_type.as_deref(), Some("NUMBER(10)"));
        assert_eq!(first.length, Some(10));
        assert!(!first.nullable);
        assert!(first.is_pk);

        // 当前表：键不分大小写
        let tables = load(
            &library,
            &ExportScope::Table {
                project_id: jia.clone(),
                key: "torder".into(),
            },
        )
        .unwrap();
        assert_eq!(tables.len(), 1);
        assert!(matches!(
            load(
                &library,
                &ExportScope::Table {
                    project_id: jia.clone(),
                    key: "NOPE".into()
                }
            ),
            Err(ExportError::Missing(1))
        ));

        // 清单里的表：按传进来的先后，跨项目也行，重复的去掉
        let r = |project_id: &str, key: &str| TableRef {
            project_id: project_id.into(),
            key: key.into(),
        };
        let tables = load(
            &library,
            &ExportScope::List {
                tables: vec![
                    r(&yi, "TCUST"),
                    r(&jia, "vlog"),
                    r(&yi, "tcust"),
                    r(&jia, "TORDER"),
                ],
            },
        )
        .unwrap();
        let names: Vec<(&str, &str)> = tables
            .iter()
            .map(|t| (t.project_name.as_str(), t.name.as_str()))
            .collect();
        assert_eq!(names, [("乙", "TCUST"), ("甲", "VLOG"), ("甲", "TORDER")]);
        assert!(matches!(
            load(
                &library,
                &ExportScope::List {
                    tables: vec![r(&jia, "TORDER"), r(&jia, "NOPE")]
                }
            ),
            Err(ExportError::Missing(1))
        ));
    }

    #[test]
    fn 注释按纯文本显示() {
        // 去掉标签，标签换成空格
        assert_eq!(plain_text("<P align=left>说明<BR></P>"), "说明");
        // 没有闭合的 < 不是标签
        assert_eq!(plain_text("金额<0 时报错"), "金额<0 时报错");
        // 还原实体
        assert_eq!(
            plain_text("a &lt; b &gt; c &amp; d&nbsp;E&nbsp;F"),
            "a < b > c & d E F"
        );
        // 同一行里多余的空白压成一个空格，行首尾的空白去掉。空行留着
        assert_eq!(
            plain_text("  第一行   \t  说明  \n\n   第二行  \r\n "),
            "第一行 说明\n\n第二行"
        );
        assert_eq!(plain_text("   \n  "), "");
    }

    #[test]
    fn 导出文件的名字() {
        let one = [ExportTable {
            project_name: String::new(),
            key: String::new(),
            name: "TC_TORDER:DETAIL".into(),
            name_zh: None,
            kind: "table".into(),
            comment: None,
            note: None,
            columns: Vec::new(),
        }];
        assert_eq!(file_name(&one, "html"), "TC_TORDER_DETAIL.html");
        assert_eq!(file_name(&[], "xlsx"), "数据字典.xlsx");
        let many = [one[0].clone(), one[0].clone(), one[0].clone()];
        assert_eq!(file_name(&many, "xlsx"), "TC_TORDER_DETAIL_等3个表.xlsx");
    }

    #[test]
    fn 界面发来的范围能认出来() {
        // 界面发的是驼峰的 JSON，写法见 src/types.ts 的 ExportScope
        let scope: ExportScope =
            serde_json::from_str(r#"{"kind":"table","projectId":"p1","key":"TORDER"}"#).unwrap();
        assert_eq!(
            scope,
            ExportScope::Table {
                project_id: "p1".into(),
                key: "TORDER".into()
            }
        );
        let scope: ExportScope = serde_json::from_str(
            r#"{"kind":"list","tables":[{"projectId":"p1","key":"A"},{"projectId":"p2","key":"B"}]}"#,
        )
        .unwrap();
        assert_eq!(
            scope,
            ExportScope::List {
                tables: vec![
                    TableRef {
                        project_id: "p1".into(),
                        key: "A".into()
                    },
                    TableRef {
                        project_id: "p2".into(),
                        key: "B".into()
                    },
                ],
            }
        );
        let scope: ExportScope =
            serde_json::from_str(r#"{"kind":"project","projectId":"p2"}"#).unwrap();
        assert_eq!(
            scope,
            ExportScope::Project {
                project_id: "p2".into()
            }
        );
        // 不认识的 kind 要报错，不能悄悄当成别的范围
        assert!(
            serde_json::from_str::<ExportScope>(r#"{"kind":"nope","projectId":"p2"}"#).is_err()
        );
    }

    #[test]
    fn 表上的备注也读出来() {
        let (dir, library) = library();
        let jia = project_id(&library, "甲");
        let project = library.get(&jia).unwrap();
        let path = Path::new(&project.path);
        let conn = schema::open(path, true).unwrap();
        project::set_note(&conn, path, "TORDER", "", "表级备注").unwrap();
        project::set_note(&conn, path, "TORDER", "EN_AMT", "字段备注").unwrap();
        drop(conn);
        let library = Library::scan(dir.path());
        let tables = load(&library, &ExportScope::Project { project_id: jia }).unwrap();
        assert_eq!(tables[0].note.as_deref(), Some("表级备注"));
        assert_eq!(tables[0].columns[1].note.as_deref(), Some("字段备注"));
        assert_eq!(tables[0].columns[0].note, None);
    }
}
