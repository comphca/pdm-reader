//! 搜索（设计方案 5.8）。直接查 SQLite，不做内存索引。
//!
//! 匹配的内容：表名、字段名、中文名、注释、手工备注。不区分大小写，按子串匹配。
//! 多个关键字用空格分开，都要命中。
//!
//! 排序按分数，和原型的规则一样。每个关键字取命中的最好的一档：
//! 名称前缀 100 分，名称中间 60 分，中文名前缀 40 分，中文名中间 25 分，注释和手工备注 5 分；
//! 再把各关键字的分数加起来。有一个关键字没命中就是没找到。

use std::cell::Cell;
use std::path::Path;

use rusqlite::Connection;
use rusqlite::types::Value;
use serde::Serialize;

use super::query::{
    FIELD_COUNTS, InProject, Library, ListOptions, ModuleFilter, Scope, TableRow, list_tables,
    read_table_row,
};
use super::{Result, sqlite};

/// “搜字段”最多列出多少条
pub const FIELD_CAP: u32 = 300;

/// 把输入拆成关键字：空格分开
pub fn split_terms(query: &str) -> Vec<String> {
    query.split_whitespace().map(str::to_string).collect()
}

/// 一个关键字的打分，编号从 `first` 开始，每个关键字占 5 个参数。
/// 没命中是 NULL：几个关键字加起来只要有一个是 NULL，整个就是 NULL，也就是没找到。
/// `name`、`zh` 是名称和中文名两列，`text` 是注释和手工备注拼起来的式子。
fn score_sql(term: usize, first: usize, name: &str, zh: &str, text: &str) -> String {
    let at = |offset: usize| format!("?{}", first + term * 5 + offset);
    format!(
        "(CASE
            WHEN instr(lower({name}), lower({a})) = 1 THEN 100
            WHEN instr(lower({name}), lower({b})) > 0 THEN 60
            WHEN instr(lower({zh}), lower({c})) = 1 THEN 40
            WHEN instr(lower({zh}), lower({d})) > 0 THEN 25
            WHEN instr(lower({text}), lower({e})) > 0 THEN 5
            ELSE NULL END)",
        a = at(0),
        b = at(1),
        c = at(2),
        d = at(3),
        e = at(4)
    )
}

/// 每个关键字绑 5 次
fn score_params(terms: &[String]) -> Vec<Value> {
    terms
        .iter()
        .flat_map(|term| std::iter::repeat_n(Value::from(term.clone()), 5))
        .collect()
}

/// 表的名称、中文名、注释加表级备注，每个关键字的打分加起来
fn table_score(terms: &[String]) -> String {
    (0..terms.len())
        .map(|term| {
            score_sql(
                term,
                1,
                "t.name",
                "t.name_zh",
                "COALESCE(t.comment, '') || COALESCE(t.note, '')",
            )
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

/// 搜表的一条结果
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TableHit {
    pub score: i64,
    #[serde(flatten)]
    pub row: TableRow,
}

/// 一个项目里搜表。每个关键字在表的名称、中文名、注释和表级备注里都要命中；
/// 都没命中、但某个字段的备注把所有关键字都命中了，也算找到这张表，记 5 分。
fn search_tables(
    conn: &Connection,
    path: &Path,
    terms: &[String],
    show_gone: bool,
    filter: ModuleFilter,
) -> Result<Vec<TableHit>> {
    let count = terms.len();
    let note_hits: Vec<String> = (0..count)
        .map(|term| {
            format!(
                "instr(lower(COALESCE(c.note, '')), lower(?{})) > 0",
                1 + count * 5 + term
            )
        })
        .collect();
    let sql = format!(
        "SELECT s.key, s.name, s.name_zh, s.name_zh_manual, s.kind,
                COALESCE(f.field_count, 0) AS field_count,
                s.module, s.gone, s.mark_kind, s.mark_note,
                CASE WHEN s.score IS NULL THEN 5 ELSE s.score END AS score
           FROM (SELECT t.*, {score} AS score FROM v_table t) s
           LEFT JOIN ({FIELD_COUNTS}) f ON f.table_key = s.key
          WHERE (s.score IS NOT NULL OR s.key IN (
                     SELECT c.table_key FROM v_column c WHERE {notes}))
            AND (?{show_gone} OR NOT s.gone)
            AND (?{module} IS NULL OR s.module = ?{module})
            AND (?{unassigned} = 0 OR s.module IS NULL)
          ORDER BY score DESC, s.name COLLATE NOCASE",
        score = table_score(terms),
        notes = note_hits.join(" AND "),
        show_gone = 1 + count * 6,
        module = 1 + count * 6 + 1,
        unassigned = 1 + count * 6 + 2
    );
    let mut params = score_params(terms);
    params.extend(terms.iter().map(|term| Value::from(term.clone())));
    params.push(Value::from(show_gone));
    // 模块在 SQL 里出现了两次，但是同一个参数。没有模块时也要给它一个空值，参数个数才对得上
    params.push(
        filter
            .module
            .map_or(Value::Null, |module| Value::from(module.to_string())),
    );
    params.push(Value::from(filter.unassigned));
    query(conn, path, &sql, params, |row| {
        let score: i64 = row.get(10)?;
        Ok(TableHit {
            score,
            row: read_table_row(row)?,
        })
    })
}

/// 搜字段的一条结果
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldHit {
    pub table_key: String,
    pub table_name: String,
    pub table_name_zh: Option<String>,
    pub table_name_zh_manual: bool,
    pub key: String,
    pub name: String,
    pub name_zh: Option<String>,
    pub name_zh_manual: bool,
    pub data_type: Option<String>,
    pub is_pk: bool,
    pub gone: bool,
    pub score: i64,
    /// 只有字段名和中文名解释不了命中原因时才传一小段注释或手工备注。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub match_excerpt: Option<String>,
}

// SQLite 的 lower 只折叠 ASCII 大小写，因此搜索位置也是原文的字节位置。
// 截取时按字符边界走，保留命中前的几字，让窄栏里也能看到关键字。
fn excerpt(text: &str, term: &str) -> Option<String> {
    let pos = text.to_ascii_lowercase().find(term)?;
    let start = text[..pos]
        .char_indices()
        .rev()
        .nth(7)
        .map_or(0, |(i, _)| i);
    let tail = pos + term.len();
    let end = text[tail..]
        .char_indices()
        .nth(48)
        .map_or(text.len(), |(i, _)| tail + i);
    let mut out = text[start..end].to_owned();
    if start > 0 {
        out.insert(0, '…');
    }
    if end < text.len() {
        out.push('…');
    }
    Some(out)
}

/// 搜字段：命中的总数和排在最前面的几条
fn search_fields(
    conn: &Connection,
    path: &Path,
    terms: &[String],
    show_gone: bool,
    filter: ModuleFilter,
    limit: u32,
) -> Result<(u64, Vec<FieldHit>)> {
    let count = terms.len();
    let score: String = (0..count)
        .map(|term| {
            score_sql(
                term,
                1,
                "c.name",
                "c.name_zh",
                "COALESCE(c.comment, '') || COALESCE(c.note, '')",
            )
        })
        .collect::<Vec<_>>()
        .join(" + ");
    let from = format!(
        "FROM (SELECT c.table_key, t.name AS table_name, t.name_zh AS table_name_zh, t.name_zh_manual AS table_name_zh_manual,
                     c.key, c.name, c.name_zh, c.name_zh_manual, c.data_type, c.is_pk, c.gone, c.note, c.comment,
                     t.gone AS table_gone, t.module AS module, {score} AS score
                FROM v_column c JOIN v_table t ON t.key = c.table_key) s
          WHERE s.score IS NOT NULL
            AND (?{column_gone} OR NOT s.gone)
            AND (?{table_gone} OR NOT s.table_gone)
            AND (?{module} IS NULL OR s.module = ?{module})
            AND (?{unassigned} = 0 OR s.module IS NULL)",
        column_gone = 1 + count * 5,
        table_gone = 1 + count * 5 + 1,
        module = 1 + count * 5 + 2,
        unassigned = 1 + count * 5 + 3
    );
    let mut params = score_params(terms);
    params.extend([Value::from(show_gone), Value::from(show_gone)]);
    params.push(
        filter
            .module
            .map_or(Value::Null, |module| Value::from(module.to_string())),
    );
    params.push(Value::from(filter.unassigned));

    // 总数和前几名一次查出来。COUNT(*) OVER () 数的是 LIMIT 之前的全部命中，
    // 不用为了数总数再把所有字段扫一遍
    let sql = format!(
        "SELECT s.table_key, s.table_name, s.table_name_zh, s.table_name_zh_manual,
                s.key, s.name, s.name_zh, s.name_zh_manual, s.data_type, s.is_pk, s.gone, s.score,
                COUNT(*) OVER () AS total, s.note, s.comment
           {from} ORDER BY s.score DESC, lower(s.table_name), s.name LIMIT ?{limit}",
        limit = 1 + count * 5 + 4
    );
    params.push(Value::from(limit));
    // 每一行的 total 都一样，记下看到过的最后一个就行；一条都没有就是 0
    let terms: Vec<_> = terms.iter().map(|s| s.to_ascii_lowercase()).collect();
    let total = Cell::new(0i64);
    let hits = query(conn, path, &sql, params, |row| {
        total.set(row.get(12)?);
        let name: String = row.get(5)?;
        let name_zh: Option<String> = row.get(6)?;
        let visible =
            format!("{}\n{}", name, name_zh.as_deref().unwrap_or("")).to_ascii_lowercase();
        let mut match_excerpt = None;
        if let Some(term) = terms.iter().find(|t| !visible.contains(t.as_str())) {
            for col in [13, 14] {
                if let Some(text) = row.get::<_, Option<String>>(col)?
                    && let Some(snippet) = excerpt(&text, term)
                {
                    match_excerpt = Some(snippet);
                    break;
                }
            }
        }
        Ok(FieldHit {
            table_key: row.get(0)?,
            table_name: row.get(1)?,
            table_name_zh: row.get(2)?,
            table_name_zh_manual: row.get(3)?,
            key: row.get(4)?,
            name,
            name_zh,
            match_excerpt,
            name_zh_manual: row.get(7)?,
            data_type: row.get(8)?,
            is_pk: row.get(9)?,
            gone: row.get(10)?,
            score: row.get(11)?,
        })
    })?;
    Ok((total.get() as u64, hits))
}

/// 执行一条查询，把每一行读成 T
fn query<T>(
    conn: &Connection,
    path: &Path,
    sql: &str,
    params: Vec<Value>,
    read: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut statement = conn.prepare_cached(sql).map_err(|e| sqlite(path, e))?;
    let mut rows = statement
        .query(rusqlite::params_from_iter(params))
        .map_err(|e| sqlite(path, e))?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(|e| sqlite(path, e))? {
        out.push(read(row).map_err(|e| sqlite(path, e))?);
    }
    Ok(out)
}

/// 搜字段的结果。`rows` 只是前面的一段，`total` 才是命中的总数
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldSearch {
    pub total: u64,
    pub rows: Vec<InProject<FieldHit>>,
}

/// 几个项目的结果并在一起：分数高的在前，同分的按表名、字段名排。
/// 完全同分的保持原来的先后，也就是项目在清单里的先后
fn merge<T>(
    rows: &mut [InProject<T>],
    score: impl Fn(&T) -> i64,
    table: impl Fn(&T) -> &str,
    name: impl Fn(&T) -> &str,
) {
    rows.sort_by(|a, b| {
        score(&b.item).cmp(&score(&a.item)).then_with(|| {
            table(&a.item)
                .to_lowercase()
                .cmp(&table(&b.item).to_lowercase())
                .then_with(|| name(&a.item).cmp(name(&b.item)))
        })
    });
}

impl Library {
    /// 搜表。没有关键字时就是表清单，每条的分数都是 0
    pub fn search_tables(
        &self,
        query: &str,
        scope: &Scope,
        options: ListOptions,
    ) -> Result<Vec<InProject<TableHit>>> {
        let terms = split_terms(query);
        let mut out = Vec::new();
        for project in self.in_scope(scope)? {
            let conn = self.open(project)?;
            let path = Path::new(&project.path);
            let hits = if terms.is_empty() {
                list_tables(&conn, path, scope.module_filter(), options)?
                    .into_iter()
                    .map(|row| TableHit { score: 0, row })
                    .collect()
            } else {
                search_tables(
                    &conn,
                    path,
                    &terms,
                    options.show_gone,
                    scope.module_filter(),
                )?
            };
            out.extend(hits.into_iter().map(|hit| self.wrap(project, hit)));
        }
        merge(
            &mut out,
            |hit| hit.score,
            |hit| &hit.row.name,
            |hit| &hit.row.name,
        );
        Ok(out)
    }

    /// 搜字段。只要第 `offset` 条开始的 `limit` 条
    pub fn search_fields(
        &self,
        query: &str,
        scope: &Scope,
        show_gone: bool,
        offset: u32,
        limit: u32,
    ) -> Result<FieldSearch> {
        let terms = split_terms(query);
        if terms.is_empty() {
            return Ok(FieldSearch {
                total: 0,
                rows: Vec::new(),
            });
        }
        let mut total = 0;
        let mut rows = Vec::new();
        for project in self.in_scope(scope)? {
            let conn = self.open(project)?;
            // 每个项目先取足够多的前几名，并起来重排以后取其中一段，结果和把所有的排一遍一样
            let (found, hits) = search_fields(
                &conn,
                Path::new(&project.path),
                &terms,
                show_gone,
                scope.module_filter(),
                offset + limit,
            )?;
            total += found;
            rows.extend(hits.into_iter().map(|hit| self.wrap(project, hit)));
        }
        merge(
            &mut rows,
            |hit| hit.score,
            |hit| &hit.table_name,
            |hit| &hit.name,
        );
        if offset > 0 {
            rows.drain(..(offset as usize).min(rows.len()));
        }
        rows.truncate(limit as usize);
        Ok(FieldSearch { total, rows })
    }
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
            data_type: Some("VARCHAR2(10)".into()),
            length: Some(10),
            precision: None,
            scale: None,
            mandatory: None,
            default_value: None,
            is_pk: false,
            position: 1,
        }
    }

    fn table(
        name: &str,
        kind: PdmKind,
        name_zh: Option<&str>,
        comment: Option<&str>,
        module: Option<&str>,
        columns: Vec<PdmColumn>,
    ) -> PdmTable {
        PdmTable {
            name: name.into(),
            key: name.to_uppercase(),
            kind,
            name_zh: name_zh.map(str::to_string),
            comment: comment.map(str::to_string),
            module: module.map(str::to_string),
            position: 1,
            columns,
        }
    }

    /// 两个项目：
    /// 甲：TORDER（订单，模块 sale）三个字段，其中 C_STATUS 没有中文名，有备注；TCUST（客户）；视图 VPAY（支付流水）
    /// 乙：TORDER（订单（乙））；TLOG 没有中文名和注释，只有一条备注
    fn library() -> (TempDir, Library) {
        let dir = TempDir::new("search");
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
        let first = project::create(
            dir.path(),
            &jia,
            &model(vec![
                table(
                    "TORDER",
                    PdmKind::Table,
                    Some("订单"),
                    Some("交易订单主表"),
                    Some("sale"),
                    vec![
                        column("C_ORDER_NO", Some("订单编号"), None),
                        column("EN_AMOUNT", Some("金额"), Some("订单金额")),
                        column("C_STATUS", None, None),
                    ],
                ),
                table(
                    "TCUST",
                    PdmKind::Table,
                    Some("客户"),
                    None,
                    None,
                    vec![column("C_CUST_NO", Some("C_CUST_NO"), None)],
                ),
                table(
                    "VPAY",
                    PdmKind::View,
                    Some("支付流水"),
                    None,
                    None,
                    vec![column("C_PAY_NO", None, None)],
                ),
            ]),
        )
        .unwrap();
        let yi = dir.path().join("乙.pdm");
        std::fs::write(&yi, "<o:Model/>").unwrap();
        let second = project::create(
            dir.path(),
            &yi,
            &model(vec![
                table(
                    "TORDER",
                    PdmKind::Table,
                    Some("订单（乙）"),
                    None,
                    None,
                    vec![column("C_ORDER_NO", Some("订单编号"), None)],
                ),
                table("TLOG", PdmKind::Table, None, None, None, Vec::new()),
            ]),
        )
        .unwrap();
        let notes = [
            (
                &first,
                "TORDER",
                "C_STATUS",
                "0-未支付 1-已支付\n需人工复核",
            ),
            (&first, "TCUST", "C_CUST_NO", "客户编号，优先级高"),
            (&second, "TLOG", "", "日志表\n第二行"),
        ];
        for (project, table, column_key, content) in notes {
            let path = Path::new(&project.path);
            let conn = schema::open(path, true).unwrap();
            project::set_note(&conn, path, table, column_key, content).unwrap();
        }
        let library = Library::scan(dir.path());
        (dir, library)
    }

    /// （项目，表名，分数）。项目清单里“乙”排在“甲”前面，完全同分的就按这个先后
    fn tables(hits: &[InProject<TableHit>]) -> Vec<(char, &str, i64)> {
        hits.iter()
            .map(|hit| {
                (
                    hit.project_name.chars().next().unwrap(),
                    hit.item.row.name.as_str(),
                    hit.item.score,
                )
            })
            .collect()
    }

    /// （项目，表名，字段名，分数）
    fn fields(hits: &[InProject<FieldHit>]) -> Vec<(char, &str, &str, i64)> {
        hits.iter()
            .map(|hit| {
                (
                    hit.project_name.chars().next().unwrap(),
                    hit.item.table_name.as_str(),
                    hit.item.name.as_str(),
                    hit.item.score,
                )
            })
            .collect()
    }

    #[test]
    fn 名称前缀命中排在最前其次名称中文名注释() {
        let (_dir, library) = library();
        let all = Scope::default();
        // 名称前缀
        assert_eq!(
            tables(
                &library
                    .search_tables("vp", &all, ListOptions::default())
                    .unwrap()
            ),
            [('甲', "VPAY", 100)]
        );
        // 名称中间
        assert_eq!(
            tables(
                &library
                    .search_tables("order", &all, ListOptions::default())
                    .unwrap()
            ),
            [('乙', "TORDER", 60), ('甲', "TORDER", 60)]
        );
        // 只命中中文名
        assert_eq!(
            tables(
                &library
                    .search_tables("流水", &all, ListOptions::default())
                    .unwrap()
            ),
            [('甲', "VPAY", 25)]
        );
        // 只命中注释
        assert_eq!(
            tables(
                &library
                    .search_tables("交易订单主表", &all, ListOptions::default())
                    .unwrap()
            ),
            [('甲', "TORDER", 5)]
        );
        // 表本身没命中，某个字段的备注命中了
        assert_eq!(
            tables(
                &library
                    .search_tables("已支付", &all, ListOptions::default())
                    .unwrap()
            ),
            [('甲', "TORDER", 5)]
        );
        // 没有中文名的表，中文名取备注的第一行
        assert_eq!(
            tables(
                &library
                    .search_tables("日志", &all, ListOptions::default())
                    .unwrap()
            ),
            [('乙', "TLOG", 40)]
        );
        assert!(
            library
                .search_tables("查不到的东西", &all, ListOptions::default())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn 不区分大小写多个关键字都要命中() {
        let (_dir, library) = library();
        let all = Scope::default();
        assert_eq!(
            tables(
                &library
                    .search_tables("torder", &all, ListOptions::default())
                    .unwrap()
            ),
            tables(
                &library
                    .search_tables("  TOrder ", &all, ListOptions::default())
                    .unwrap()
            )
        );
        // 两个关键字都要命中：“订单”两个项目都有，“乙”只有乙的项目有
        assert_eq!(
            tables(
                &library
                    .search_tables("订单 乙", &all, ListOptions::default())
                    .unwrap()
            ),
            [('乙', "TORDER", 65)]
        );
        // 两个关键字分别命中中文名和注释，分数加起来
        assert_eq!(
            tables(
                &library
                    .search_tables("订单 主表", &all, ListOptions::default())
                    .unwrap()
            ),
            [('甲', "TORDER", 45)]
        );
    }

    #[test]
    fn 范围可以是一个项目一个模块或未分模块() {
        let (_dir, library) = library();
        let jia = |library: &Library| {
            library
                .projects
                .iter()
                .find(|p| p.name == "甲")
                .unwrap()
                .id
                .clone()
        };
        let scope = Scope {
            project: Some(jia(&library)),
            ..Scope::default()
        };
        assert_eq!(
            tables(
                &library
                    .search_tables("订单", &scope, ListOptions::default())
                    .unwrap()
            ),
            [('甲', "TORDER", 40)]
        );
        // 只看模块 sale：里面只有 TORDER，没有叫“客户”的
        let scope = Scope {
            project: Some(jia(&library)),
            module: Some("sale".into()),
            ..Scope::default()
        };
        assert_eq!(
            tables(
                &library
                    .search_tables("客户", &scope, ListOptions::default())
                    .unwrap()
            ),
            []
        );
        // 没有关键字时就是清单
        assert_eq!(
            tables(
                &library
                    .search_tables("", &scope, ListOptions::default())
                    .unwrap()
            ),
            [('甲', "TORDER", 0)]
        );
        // 左边列表上的“未分模块”：只有不在任何模块里的表
        let loose = Scope {
            project: Some(jia(&library)),
            unassigned: true,
            ..Scope::default()
        };
        assert_eq!(
            tables(
                &library
                    .search_tables("", &loose, ListOptions::default())
                    .unwrap()
            ),
            [('甲', "TCUST", 0), ('甲', "VPAY", 0)]
        );
        // 这个字段的中文名取的是备注的第一行“客户编号，优先级高”，“编号”在中间，是 25 分
        let found = library
            .search_fields("编号", &loose, false, 0, FIELD_CAP)
            .unwrap();
        assert_eq!(fields(&found.rows), [('甲', "TCUST", "C_CUST_NO", 25)]);
        let scope = Scope {
            project: Some(jia(&library)),
            ..Scope::default()
        };
        assert_eq!(
            tables(
                &library
                    .search_tables("客户", &scope, ListOptions::default())
                    .unwrap()
            ),
            [('甲', "TCUST", 40)]
        );
    }

    #[test]
    fn 没有关键字时搜表就是表清单() {
        let (_dir, library) = library();
        let hits = library
            .search_tables("   ", &Scope::default(), ListOptions::default())
            .unwrap();
        assert_eq!(
            tables(&hits),
            [
                ('甲', "TCUST", 0),
                ('乙', "TLOG", 0),
                ('乙', "TORDER", 0),
                ('甲', "TORDER", 0),
                ('甲', "VPAY", 0)
            ]
        );
        assert!(
            library
                .search_fields("", &Scope::default(), false, 0, 10)
                .unwrap()
                .rows
                .is_empty()
        );
    }

    #[test]
    fn 搜字段按分数排并给出总数() {
        let (_dir, library) = library();
        let all = Scope::default();
        let found = library
            .search_fields("订单", &all, false, 0, FIELD_CAP)
            .unwrap();
        // 中文名前缀 40 分的排在前面；完全同分的按项目在清单里的先后
        assert_eq!(
            fields(&found.rows),
            [
                ('乙', "TORDER", "C_ORDER_NO", 40),
                ('甲', "TORDER", "C_ORDER_NO", 40),
                ('甲', "TORDER", "EN_AMOUNT", 5)
            ]
        );
        assert_eq!(found.total, 3);
        // 字段名前缀命中 100 分。一个关键字只取命中的最好的一档，不和中文名的分数相加
        let found = library
            .search_fields("c_order_no", &all, false, 0, FIELD_CAP)
            .unwrap();
        assert_eq!(
            fields(&found.rows),
            [
                ('乙', "TORDER", "C_ORDER_NO", 100),
                ('甲', "TORDER", "C_ORDER_NO", 100)
            ]
        );
        // 中文名和代码一样的字段不算有中文名，中文名取备注的第一行
        let found = library
            .search_fields("客户", &all, false, 0, FIELD_CAP)
            .unwrap();
        assert_eq!(fields(&found.rows), [('甲', "TCUST", "C_CUST_NO", 40)]);
        // 没有中文名的字段也一样，取备注的第一行。“未支付”在第一行的中间，是 25 分
        let found = library
            .search_fields("未支付", &all, false, 0, FIELD_CAP)
            .unwrap();
        assert_eq!(fields(&found.rows), [('甲', "TORDER", "C_STATUS", 25)]);
    }

    #[test]
    fn 搜字段返回未在名称中出现的匹配片段() {
        let (_dir, library) = library();
        let search = |q| {
            library
                .search_fields(q, &Scope::default(), false, 0, FIELD_CAP)
                .unwrap()
                .rows
        };
        assert_eq!(
            search("订单")[2].item.match_excerpt.as_deref(),
            Some("订单金额")
        );
        assert!(search("c_order_no")[0].item.match_excerpt.is_none());
        let hits = search("STATUS 复核");
        assert_eq!(hits.len(), 1);
        assert!(
            hits[0]
                .item
                .match_excerpt
                .as_ref()
                .unwrap()
                .contains("人工复核")
        );
        let long = format!("编号很长的一段前缀编号ID{}", "值".repeat(100));
        let part = excerpt(&long, "id").unwrap();
        assert!(part.starts_with('…') && part.contains("ID") && part.ends_with('…'));
    }

    #[test]
    fn 搜字段只取其中一段() {
        let (_dir, library) = library();
        let all = Scope::default();
        let found = library.search_fields("订单", &all, false, 1, 1).unwrap();
        assert_eq!(fields(&found.rows), [('甲', "TORDER", "C_ORDER_NO", 40)]);
        assert_eq!(found.total, 3);
        let found = library.search_fields("订单", &all, false, 10, 5).unwrap();
        assert!(found.rows.is_empty());
    }
}
