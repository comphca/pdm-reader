//! 同步的测试。不连库：用造出来的数据字典和一个假的读库办法，走一遍从读到写的全过程。
//! 对应设计方案第 9 节 M2 的验收：重复同步结果稳定；取消后数据文件没有变化；表数骤降时会中止。

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;
use crate::dictionary::{Column, Step, TableKind};
use crate::pdm::{PdmColumn, PdmKind, PdmModel, PdmTable};
use crate::storage::project::{self, Project};
use crate::test_support::TempDir;

struct Fixture {
    dir: TempDir,
    project: Project,
}

impl Fixture {
    fn path(&self) -> PathBuf {
        PathBuf::from(&self.project.path)
    }

    /// 数据文件现在的一切。拿它前后比，就知道有没有被改动
    fn bytes(&self) -> Vec<u8> {
        std::fs::read(self.path()).unwrap()
    }

    /// 备份目录里有几份
    fn backups(&self) -> usize {
        std::fs::read_dir(backup::dir(self.dir.path()))
            .map(|entries| entries.count())
            .unwrap_or(0)
    }
}

fn pdm_column(
    name: &str,
    name_zh: Option<&str>,
    data_type: &str,
    length: Option<i64>,
    precision: Option<i64>,
    scale: Option<i64>,
    position: u32,
) -> PdmColumn {
    PdmColumn {
        name: name.into(),
        key: match_key(name),
        name_zh: name_zh.map(str::to_string),
        comment: None,
        data_type: Some(data_type.into()),
        length,
        precision,
        scale,
        mandatory: None,
        default_value: None,
        is_pk: false,
        position,
    }
}

fn pdm_table(name: &str, kind: PdmKind, columns: Vec<PdmColumn>) -> PdmTable {
    PdmTable {
        name: name.into(),
        key: match_key(name),
        kind,
        name_zh: None,
        comment: None,
        module: None,
        position: 1,
        columns,
    }
}

/// 用一份 pdm 新建一个项目
fn fixture(tables: Vec<PdmTable>) -> Fixture {
    let dir = TempDir::new("sync");
    let pdm = dir.path().join("演示.pdm");
    std::fs::write(&pdm, "<o:Model/>").unwrap();
    let model = PdmModel {
        name: "演示".into(),
        code: "Demo".into(),
        target: "ORACLE Version 11g".into(),
        designer_version: "15.1.0.2850".into(),
        tables,
        stats: Default::default(),
    };
    let project = project::create(dir.path(), &pdm, &model).unwrap();
    Fixture { dir, project }
}

fn col(
    name: &str,
    data_type: &str,
    char_length: Option<i64>,
    precision: Option<i64>,
    scale: Option<i64>,
) -> Column {
    Column {
        name: name.into(),
        data_type: data_type.into(),
        char_length,
        byte_length: None,
        numeric_precision: precision,
        numeric_scale: scale,
        nullable: true,
        default_value: None,
        is_pk: false,
        comment: None,
        position: 1,
    }
}

fn table(schema: &str, name: &str, columns: Vec<Column>) -> Table {
    Table {
        schema: schema.into(),
        name: name.into(),
        kind: TableKind::Table,
        comment: None,
        position: 1,
        columns,
    }
}

fn dictionary(tables: Vec<Table>) -> Dictionary {
    Dictionary { tables }
}

/// 假的读库办法：把造好的字典交出去。读的时候像真驱动一样一行一行报进度，回调说停就停。
/// 一共报 `rows + 1` 次进度
struct FakeReader {
    dictionary: Dictionary,
    rows: usize,
}

impl Reader for FakeReader {
    fn read(
        &mut self,
        progress: &mut dyn FnMut(Step, usize) -> bool,
    ) -> std::result::Result<Dictionary, DbError> {
        for rows in 0..=self.rows {
            if !progress(Step::Tables, rows) {
                return Err(DbError::Cancelled);
            }
        }
        Ok(self.dictionary.clone())
    }
}

const ROWS: usize = 3;

/// 一次同步，范围是 TC。`cancelled` 一共会被问 `ROWS + 3` 次：
/// 连接之前一次，每读一行一次，读完以后写入之前一次。返回结果和报给界面的进度
fn sync_with(
    f: &Fixture,
    dictionary: Dictionary,
    limit: Duration,
    cancelled: &dyn Fn() -> bool,
) -> (std::result::Result<Summary, Interrupted>, Vec<Progress>) {
    let path = f.path();
    let mut conn = schema::open(&path, true).unwrap();
    let mut reader = FakeReader {
        dictionary,
        rows: ROWS,
    };
    let source = SourceInfo {
        id: "src-1".to_string(),
        name: "交易中心·测试库".to_string(),
        kind: "oracle".to_string(),
        server: "ORCL".to_string(),
    };
    let schemas = vec!["TC".to_string()];
    let mut events = Vec::new();
    let data_dir = f.dir.path();
    let result = run(
        &mut reader,
        cancelled,
        limit,
        &mut |event| events.push(event),
        |dictionary| {
            apply(
                &mut conn,
                &path,
                data_dir,
                dictionary,
                &source,
                &schemas,
                &[CompareItem::Length],
            )
        },
    );
    (result, events)
}

fn sync(
    f: &Fixture,
    dictionary: Dictionary,
) -> (std::result::Result<Summary, Interrupted>, Vec<Progress>) {
    sync_with(f, dictionary, READ_TIMEOUT, &|| false)
}

/// 问到第 `after` 次以后才算取消
fn cancel_after(after: usize) -> impl Fn() -> bool {
    let asked = Cell::new(0usize);
    move || {
        asked.set(asked.get() + 1);
        asked.get() > after
    }
}

/// 结构层现在的一切，一行一项。不含角标，角标在 [`marks`] 里
fn structure(path: &Path) -> Vec<String> {
    let conn = schema::open(path, false).unwrap();
    let mut statement = conn
        .prepare(
            "SELECT t.key, t.name, t.kind, t.position, c.key, c.name, c.data_type, c.char_length,
                    c.numeric_precision, c.numeric_scale, c.nullable, c.default_value, c.is_pk,
                    c.comment, c.position
               FROM db_tables t
               LEFT JOIN db_columns c ON c.table_key = t.key
              ORDER BY t.position, c.position",
        )
        .unwrap();
    let mut lines = Vec::new();
    let mut rows = statement.query([]).unwrap();
    while let Some(row) = rows.next().unwrap() {
        let mut parts = Vec::new();
        for at in 0..15 {
            let value: Option<rusqlite::types::Value> = row.get(at).unwrap();
            parts.push(cell(value));
        }
        lines.push(parts.join("|"));
    }
    lines
}

/// 角标：(表, 种类, 说明)
fn marks(path: &Path) -> Vec<(String, String, String)> {
    let conn = schema::open(path, false).unwrap();
    let mut statement = conn
        .prepare("SELECT table_key, kind, note FROM sync_marks ORDER BY table_key")
        .unwrap();
    let mut rows = statement.query([]).unwrap();
    let mut out = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        out.push((
            row.get(0).unwrap(),
            row.get(1).unwrap(),
            row.get(2).unwrap(),
        ));
    }
    out
}

/// 一格写成文字，空值写 NULL
fn cell(value: Option<rusqlite::types::Value>) -> String {
    use rusqlite::types::Value;
    match value {
        None | Some(Value::Null) => "NULL".into(),
        Some(Value::Integer(number)) => number.to_string(),
        Some(Value::Real(number)) => number.to_string(),
        Some(Value::Text(text)) => text,
        Some(Value::Blob(blob)) => String::from_utf8_lossy(&blob).into_owned(),
    }
}

/// pdm：TUSER 三个字段、TORDER 一个字段、TDROP、一个没有字段的视图
fn demo_fixture() -> Fixture {
    fixture(vec![
        pdm_table(
            "TUSER",
            PdmKind::Table,
            vec![
                pdm_column(
                    "C_ID",
                    Some("编号"),
                    "NUMBER(10)",
                    Some(10),
                    Some(10),
                    None,
                    1,
                ),
                pdm_column("C_NAME", None, "VARCHAR2(18)", Some(18), None, None, 2),
                pdm_column("C_OLD", None, "DATE", None, None, None, 3),
            ],
        ),
        pdm_table(
            "TORDER",
            PdmKind::Table,
            vec![pdm_column(
                "C_NO",
                None,
                "VARCHAR2(20)",
                Some(20),
                None,
                None,
                1,
            )],
        ),
        pdm_table(
            "TDROP",
            PdmKind::Table,
            vec![pdm_column("C_X", None, "DATE", None, None, None, 1)],
        ),
        pdm_table("VUSER", PdmKind::View, Vec::new()),
    ])
}

/// 库里：TUSER 的 C_NAME 变长了、多了 C_NEW、少了 C_OLD；TORDER 没变；TDROP、VUSER 没了；多了一张 TADDED
fn demo_dictionary() -> Dictionary {
    dictionary(vec![
        table(
            "TC",
            "TUSER",
            vec![
                col("C_ID", "NUMBER", None, Some(10), Some(0)),
                col("C_NAME", "VARCHAR2", Some(32), None, None),
                col("C_NEW", "VARCHAR2", Some(10), None, None),
            ],
        ),
        table(
            "TC",
            "TORDER",
            vec![col("C_NO", "VARCHAR2", Some(20), None, None)],
        ),
        table(
            "TC",
            "TADDED",
            vec![col("C_A", "VARCHAR2", Some(5), None, None)],
        ),
    ])
}

#[test]
fn 第一次同步和pdm层比_写完以后结构以库为准() {
    let f = demo_fixture();
    let before = f.bytes();
    let (result, events) = sync(&f, demo_dictionary());
    let summary = result.unwrap();

    assert_eq!(
        summary,
        Summary {
            table_count: 3,
            column_count: 5,
            table_comment_count: 0,
            column_comment_count: 0,
            pk_column_count: 0,
            new_table_count: 1,
            changed_table_count: 1,
            same_table_count: 1,
            gone_table_count: 2,
            gone_column_count: 1,
            named_column_count: 1,
            skipped: Vec::new(),
            backup_file: summary.backup_file.clone(),
        }
    );
    // 进度：先连接，一行一行地读，最后写入
    assert_eq!(events.first(), Some(&Progress::Connecting));
    assert_eq!(events.last(), Some(&Progress::Writing));
    assert!(events.contains(&Progress::Reading {
        step: Step::Tables,
        rows: 0
    }));
    assert!(events.contains(&Progress::Reading {
        step: Step::Tables,
        rows: ROWS
    }));

    // 写入前备份了，备份的就是写入以前的文件
    assert_eq!(std::fs::read(&summary.backup_file).unwrap(), before);

    // 角标：TADDED 是新增的，TUSER 有变更（多了 C_NEW、少了 C_OLD、C_NAME 变长了）
    assert_eq!(
        marks(&f.path()),
        [
            ("TADDED".to_string(), "new".to_string(), String::new()),
            (
                "TUSER".to_string(),
                "change".to_string(),
                "新增 1 个字段、删除 1 个字段、1 个字段长度变更".to_string()
            )
        ]
    );

    // 项目清单上记着上次连的是哪个库、什么时候；库里已经不存在的表不进各项统计
    let project = project::load(&f.path()).unwrap();
    assert!(project.synced_at.is_some());
    assert_eq!(project.db_schema.as_deref(), Some("TC"));
    assert_eq!(project.db_source_name.as_deref(), Some("交易中心·测试库"));
    assert_eq!(project.db_kind.as_deref(), Some("oracle"));
    assert_eq!(project.db_server.as_deref(), Some("ORCL"));
    assert_eq!(project.gone_table_count, 2);
    assert_eq!(project.table_count, 3);
    assert_eq!(project.column_count, 5);

    // 结构以库为准：类型是库里读到的；pdm 里有的中文名还在；pdm 有、库里没有的字段标成库中不存在
    let conn = schema::open(&f.path(), false).unwrap();
    let column = |key: &str| -> (Option<String>, Option<String>, bool) {
        conn.query_row(
            "SELECT data_type, name_zh, gone FROM v_column WHERE table_key = 'TUSER' AND key = ?1",
            [key],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
    };
    assert_eq!(column("C_NAME"), (Some("VARCHAR2(32)".into()), None, false));
    assert_eq!(
        column("C_ID"),
        (Some("NUMBER(10,0)".into()), Some("编号".into()), false)
    );
    assert_eq!(column("C_OLD"), (Some("DATE".into()), None, true));
}

#[test]
fn 重复同步结果稳定() {
    let f = demo_fixture();
    let (first, _) = sync(&f, demo_dictionary());
    let after_first = structure(&f.path());

    // 同样的数据再同步一次：什么都没有变，角标也清掉了
    let (second, _) = sync(&f, demo_dictionary());
    let second = second.unwrap();
    assert_eq!(second.table_count, first.unwrap().table_count);
    assert_eq!(
        (
            second.new_table_count,
            second.changed_table_count,
            second.same_table_count
        ),
        (0, 0, 3)
    );
    assert_eq!((second.gone_table_count, second.gone_column_count), (2, 1));
    assert_eq!(marks(&f.path()), []);
    assert_eq!(structure(&f.path()), after_first);
    // 每次写入前都备份了一次
    assert_eq!(f.backups(), 2);

    // 第三次库里的 C_NAME 又变长了：这次是和上次保存的结构层比，不是和 pdm 层比
    let mut dictionary = demo_dictionary();
    dictionary.tables[0].columns[1].char_length = Some(64);
    let (third, _) = sync(&f, dictionary);
    let third = third.unwrap();
    assert_eq!(third.changed_table_count, 1);
    assert_eq!(
        marks(&f.path()),
        [(
            "TUSER".to_string(),
            "change".to_string(),
            "1 个字段长度变更".to_string()
        )]
    );
}

#[test]
fn 表数骤降时中止_什么都不写() {
    let many = |count: usize| -> Dictionary {
        dictionary(
            (1..=count)
                .map(|index| {
                    table(
                        "TC",
                        &format!("T{index:02}"),
                        vec![col("C_A", "VARCHAR2", Some(10), None, None)],
                    )
                })
                .collect(),
        )
    };
    let f = fixture(
        (1..=10)
            .map(|index| {
                pdm_table(
                    &format!("T{index:02}"),
                    PdmKind::Table,
                    vec![pdm_column(
                        "C_A",
                        None,
                        "VARCHAR2(10)",
                        Some(10),
                        None,
                        None,
                        1,
                    )],
                )
            })
            .collect(),
    );
    // 第一次同步不看比例：pdm 里有 10 张，库里只有 1 张也照写
    let (first, _) = sync(&f, many(1));
    assert_eq!(first.unwrap().table_count, 1);
    let (second, _) = sync(&f, many(10));
    assert_eq!(second.unwrap().table_count, 10);
    let before = f.bytes();

    // 上次 10 张，这次 7 张，不到 80%：中止
    let (shrunk, _) = sync(&f, many(7));
    assert!(matches!(
        shrunk,
        Err(Interrupted::Sync(SyncError::Shrunk {
            previous: 10,
            current: 7,
            ..
        }))
    ));
    // 数据文件一个字节都没变，也没有多出备份
    assert_eq!(f.bytes(), before);
    assert_eq!(f.backups(), 2);

    // 正好 80% 不算骤降
    let (eighty, _) = sync(&f, many(8));
    assert_eq!(eighty.unwrap().table_count, 8);
    assert_eq!(f.backups(), 3);
}

#[test]
fn 取消或者超时_什么都不写() {
    let f = demo_fixture();
    sync(&f, demo_dictionary()).0.unwrap();
    let before = f.bytes();
    let marks_before = marks(&f.path());

    // 一开始就取消了
    let (result, events) = sync_with(&f, demo_dictionary(), READ_TIMEOUT, &cancel_after(0));
    assert!(matches!(result, Err(Interrupted::Cancelled)));
    assert!(events.is_empty());
    // 读到一半取消
    let (result, _) = sync_with(&f, demo_dictionary(), READ_TIMEOUT, &cancel_after(2));
    assert!(matches!(result, Err(Interrupted::Cancelled)));
    // 读完以后、写入以前的那一下取消也不写
    let (result, _) = sync_with(&f, demo_dictionary(), READ_TIMEOUT, &cancel_after(ROWS + 2));
    assert!(matches!(result, Err(Interrupted::Cancelled)));
    // 超时：读的时间超过了上限
    let (result, _) = sync_with(&f, demo_dictionary(), Duration::ZERO, &|| false);
    assert!(matches!(result, Err(Interrupted::Timeout { .. })));

    assert_eq!(f.bytes(), before);
    assert_eq!(marks(&f.path()), marks_before);
    assert_eq!(f.backups(), 1);
}

#[test]
fn 读取出错时什么都不写() {
    struct Broken;
    impl Reader for Broken {
        fn read(
            &mut self,
            _: &mut dyn FnMut(Step, usize) -> bool,
        ) -> std::result::Result<Dictionary, DbError> {
            Err(DbError::Query("没有权限".into()))
        }
    }
    let f = demo_fixture();
    let before = f.bytes();
    let mut wrote = false;
    let result = run(
        &mut Broken,
        &|| false,
        READ_TIMEOUT,
        &mut |_| {},
        |_: &Dictionary| {
            wrote = true;
            unreachable!("读出错的时候不应该走到写入")
        },
    );
    assert_eq!(
        result.unwrap_err().to_string(),
        "读取数据字典出错：没有权限"
    );
    assert!(!wrote);
    assert_eq!(f.bytes(), before);
}

#[test]
fn 一个用户下的表都重名时只留一张() {
    let f = fixture(vec![
        pdm_table("Tlog", PdmKind::Table, Vec::new()),
        pdm_table("TDUP", PdmKind::Table, Vec::new()),
    ]);
    // TC_HIS 的先读到；TC 下的 Tlog 和 pdm 里的名字一模一样，留它
    let (result, _) = sync(
        &f,
        dictionary(vec![
            table(
                "TC_HIS",
                "TLOG",
                vec![col("C_HIS", "VARCHAR2", Some(1), None, None)],
            ),
            table(
                "TC",
                "Tlog",
                vec![col("C_MAIN", "VARCHAR2", Some(2), None, None)],
            ),
            table("TC_A", "TDUP", vec![]),
            table("TC_B", "TDUP", vec![]),
        ]),
    );
    let summary = result.unwrap();
    assert_eq!(
        summary.skipped,
        [
            Skipped {
                schema: "TC_HIS".to_string(),
                name: "TLOG".to_string(),
                kept_schema: "TC".to_string(),
            },
            Skipped {
                schema: "TC_B".to_string(),
                name: "TDUP".to_string(),
                kept_schema: "TC_A".to_string(),
            },
        ]
    );
    assert_eq!(summary.table_count, 2);
    let conn = schema::open(&f.path(), false).unwrap();
    let (name, columns): (String, i64) = conn
        .query_row(
            "SELECT t.name, COUNT(c.key) FROM db_tables t
               LEFT JOIN db_columns c ON c.table_key = t.key
              WHERE t.key = 'TLOG'
              GROUP BY t.key",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(name, "Tlog");
    assert_eq!(columns, 1);
}

#[test]
fn 一张表都没有按出错处理() {
    let f = demo_fixture();
    let before = f.bytes();
    let (result, _) = sync(&f, dictionary(Vec::new()));
    assert!(matches!(
        result,
        Err(Interrupted::Sync(SyncError::Empty { .. }))
    ));
    assert_eq!(f.bytes(), before);
    assert_eq!(f.backups(), 0);
}

#[test]
fn 同一张表里只差大小写的字段只留一个() {
    let f = fixture(Vec::new());
    let (result, _) = sync(
        &f,
        dictionary(vec![table(
            "TC",
            "TUSER",
            vec![
                col("Name", "VARCHAR2", Some(10), None, None),
                col("NAME", "VARCHAR2", Some(20), None, None),
                col("C_ID", "NUMBER", None, Some(10), Some(0)),
            ],
        )]),
    );
    assert_eq!(result.unwrap().column_count, 2);
    let conn = schema::open(&f.path(), false).unwrap();
    let names = read_strings(&conn, "SELECT name FROM db_columns ORDER BY rowid");
    assert_eq!(names, ["Name", "C_ID"]);
}

#[test]
fn 空项目第一次同步_表结构全从库里来() {
    let dir = TempDir::new("sync-empty-project");
    // 不读 pdm 直接建的项目，没有 pdm 层
    let project = project::create_empty(dir.path(), "UPS").unwrap();
    let path = PathBuf::from(&project.path);
    let dictionary = dictionary(vec![
        table(
            "C##DEMO",
            "UPS_TUSER",
            vec![
                col("C_ID", "NUMBER", None, Some(10), Some(0)),
                col("C_NAME", "VARCHAR2", Some(32), None, None),
            ],
        ),
        table(
            "C##DEMO",
            "UPS_TORDER",
            vec![col("C_NO", "VARCHAR2", Some(20), None, None)],
        ),
    ]);
    let mut conn = schema::open(&path, true).unwrap();
    let source = SourceInfo {
        id: "src-1".to_string(),
        name: "UPS 库".to_string(),
        kind: "oracle".to_string(),
        server: "ORCL".to_string(),
    };
    let scopes = vec!["C##DEMO".to_string()];
    let compare = [CompareItem::Length];
    let summary = apply(
        &mut conn,
        &path,
        dir.path(),
        &dictionary,
        &source,
        &scopes,
        &compare,
    )
    .unwrap();
    // 第一次同步没有“上次”，不触发安全阀；库里的表全是新增的
    assert_eq!(summary.table_count, 2);
    // 项目里本来就是空的，没什么可丢的，不备份
    assert_eq!(summary.backup_file, "");
    assert_eq!(summary.column_count, 3);
    assert_eq!(summary.new_table_count, 2);
    assert_eq!(
        (summary.changed_table_count, summary.same_table_count),
        (0, 0)
    );
    assert_eq!(
        (summary.gone_table_count, summary.gone_column_count),
        (0, 0)
    );

    let after = project::load(&path).unwrap();
    assert_eq!((after.table_count, after.column_count), (2, 3));
    assert!(after.synced_at.is_some());
    assert_eq!(after.db_schema.as_deref(), Some("C##DEMO"));
    assert_eq!(after.db_server.as_deref(), Some("ORCL"));
    assert_eq!(after.source_file, None);
    // 没有 pdm 层：名字和结构都是库里的原样
    let rows = read_strings(
        &conn,
        "SELECT name || '|' || key FROM v_table ORDER BY position",
    );
    assert_eq!(rows, ["UPS_TUSER|UPS_TUSER", "UPS_TORDER|UPS_TORDER"]);

    // 再同步一次：没有变化，备份多了一份
    let again = apply(
        &mut conn,
        &path,
        dir.path(),
        &dictionary,
        &source,
        &scopes,
        &compare,
    )
    .unwrap();
    assert_eq!((again.new_table_count, again.same_table_count), (0, 2));
    // 这一次已经有东西可丢了，备份了一份
    assert!(!again.backup_file.is_empty());
    let backups = std::fs::read_dir(backup::dir(dir.path())).unwrap().count();
    assert_eq!(backups, 1);
}

/// 一列文字读出来
fn read_strings(conn: &Connection, sql: &str) -> Vec<String> {
    let mut statement = conn.prepare(sql).unwrap();
    let mut rows = statement.query([]).unwrap();
    let mut out = Vec::new();
    while let Some(row) = rows.next().unwrap() {
        out.push(row.get(0).unwrap());
    }
    out
}
