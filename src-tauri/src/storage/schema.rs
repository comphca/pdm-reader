//! 数据文件的打开、建表和升级（设计方案 4.2）。
//!
//! 表分三层：pdm 层（pdm_tables、pdm_columns）、结构层（db_tables、db_columns）、备注层（notes），
//! 另有一张 meta 存项目的属性、一张 sync_marks 存上次同步比出来的“新增”“变更”。三层靠“表名加字段名”的键对齐。
//!
//! 三层合并后的样子在两个视图里：v_table 是表，v_column 是字段。清单、搜索、详情、导出
//! 都从视图里取，“中文名取哪里、结构取哪一层、什么算库中不存在”这些规则只写在这一处。
//!
//! 两个视图用到了两个自己写的函数 `first_line` 和 `type_text`，每次打开数据文件都要先登记上。

use std::cmp::Ordering;
use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension, functions::FunctionFlags};

use super::{Result, StorageError, sqlite};

/// 第一版的建表语句
const SCHEMA_V1: &str = r#"
CREATE TABLE meta (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

-- pdm 层：新建项目时从 pdm 读进来的，只写这一次
CREATE TABLE pdm_tables (
  name     TEXT NOT NULL,              -- 原样保存的表名或视图名
  key      TEXT PRIMARY KEY,           -- 匹配用的键：去掉首尾空白后转成大写
  kind     TEXT NOT NULL,              -- table 或 view
  name_zh  TEXT,                       -- pdm 里的 Name
  comment  TEXT,                       -- pdm 里的 Comment
  module   TEXT,                       -- pdm 里所在的物理图
  position INTEGER NOT NULL
);
CREATE TABLE pdm_columns (
  table_key     TEXT NOT NULL REFERENCES pdm_tables(key) ON DELETE CASCADE,
  key           TEXT NOT NULL,
  name          TEXT NOT NULL,
  name_zh       TEXT,
  comment       TEXT,
  data_type     TEXT,
  length        INTEGER,
  precision     INTEGER,
  scale         INTEGER,
  mandatory     INTEGER,               -- pdm 里有 Mandatory 才有：1 必填，0 可空
  default_value TEXT,
  is_pk         INTEGER,
  position      INTEGER NOT NULL,
  PRIMARY KEY (table_key, key)
);

-- 结构层：连库读来的，每次同步整层替换
CREATE TABLE db_tables (
  name     TEXT NOT NULL,
  key      TEXT PRIMARY KEY,
  kind     TEXT NOT NULL,
  name_zh  TEXT,
  comment  TEXT,
  module   TEXT,
  position INTEGER NOT NULL
);
CREATE TABLE db_columns (
  table_key        TEXT NOT NULL REFERENCES db_tables(key) ON DELETE CASCADE,
  key              TEXT NOT NULL,
  name             TEXT NOT NULL,
  data_type        TEXT,
  char_length      INTEGER,
  byte_length      INTEGER,
  numeric_precision INTEGER,
  numeric_scale   INTEGER,
  nullable         INTEGER,
  default_value    TEXT,
  is_pk            INTEGER,
  comment          TEXT,
  position         INTEGER NOT NULL,
  PRIMARY KEY (table_key, key)
);

-- 备注层：只有人能写
CREATE TABLE notes (
  table_key  TEXT NOT NULL,
  column_key TEXT NOT NULL DEFAULT '',         -- 空字符串表示表级备注
  content    TEXT NOT NULL,
  author     TEXT NOT NULL,
  updated_at TEXT NOT NULL,                    -- 带时区的 ISO 时间
  origin     TEXT NOT NULL DEFAULT 'manual',   -- manual 或 migrated
  PRIMARY KEY (table_key, column_key)
);

-- 上次同步比出来的结果：哪些表是这次新增的、哪些有变更。只用来打角标和算汇总，每次同步整表重写
CREATE TABLE sync_marks (
  table_key TEXT PRIMARY KEY,
  kind      TEXT NOT NULL,                     -- new 或 change
  note      TEXT NOT NULL                      -- 变更的说明，例如“新增 2 个字段、1 个字段长度变更”
);

-- 表的三层合并。“库中不存在”要等项目连过库才成立，没连过库时结构层本来就是空的
-- 视图写成三段：pdm 层里有的、结构层里多出来的、只剩备注的（pdm 和结构层里都没有了，备注还挂着）。
-- 前两段都直接用主键去关联，按表查的时候才能走索引。
-- 合并的规则写在最外面一层：中文名取 pdm 层的 Name（和 Code 不同才算）或 pdm 的注释，再退到库里的注释、
-- 手工备注的第一行；注释在连过库以后库里有就用库里的；连过库以后结构层里没有的才算“库中不存在”
CREATE VIEW v_table AS
SELECT
  b.key,
  b.name,
  b.kind,
  b.module,
  b.position,
  b.synced AND NOT b.in_db                                     AS gone,
  COALESCE(b.pdm_zh, b.db_comment, first_line(b.note))         AS name_zh,
  b.pdm_zh IS NULL AND b.db_comment IS NULL
    AND first_line(b.note) IS NOT NULL                         AS name_zh_manual,
  CASE WHEN b.synced THEN COALESCE(b.db_comment, b.pdm_comment)
       ELSE b.pdm_comment END                                  AS comment,
  b.note,
  b.note_author,
  b.note_updated_at,
  b.mark_kind,
  b.mark_note
FROM (
  SELECT
    p.key,
    COALESCE(d.name, p.name)                                    AS name,
    COALESCE(d.kind, p.kind)                                    AS kind,
    p.module,
    COALESCE(d.position, p.position)                            AS position,
    d.key IS NOT NULL                                           AS in_db,
    EXISTS (SELECT 1 FROM meta WHERE key = 'db_synced_at' AND value <> '') AS synced,
    -- Name 和 Code 不同才是中文名，否则用 pdm 的注释（设计方案第 6 节）
    CASE WHEN p.name_zh IS NOT NULL AND p.name_zh <> p.name THEN p.name_zh
         ELSE NULLIF(TRIM(p.comment), '') END                   AS pdm_zh,
    p.comment                                                   AS pdm_comment,
    NULLIF(TRIM(d.comment), '')                                 AS db_comment,
    tn.content                                                  AS note,
    tn.author                                                   AS note_author,
    tn.updated_at                                               AS note_updated_at,
    m.kind                                                      AS mark_kind,
    m.note                                                      AS mark_note
  FROM pdm_tables p
  LEFT JOIN db_tables d ON d.key = p.key
  LEFT JOIN notes tn ON tn.table_key = p.key AND tn.column_key = ''
  LEFT JOIN sync_marks m ON m.table_key = p.key
  UNION ALL
  SELECT
    d.key, d.name, d.kind, d.module, d.position,
    1,
    EXISTS (SELECT 1 FROM meta WHERE key = 'db_synced_at' AND value <> ''),
    NULL,
    NULL,
    NULLIF(TRIM(d.comment), ''),
    tn.content, tn.author, tn.updated_at,
    m.kind, m.note
  FROM db_tables d
  LEFT JOIN notes tn ON tn.table_key = d.key AND tn.column_key = ''
  LEFT JOIN sync_marks m ON m.table_key = d.key
  WHERE NOT EXISTS (SELECT 1 FROM pdm_tables p WHERE p.key = d.key)
  UNION ALL
  -- 只剩备注的表：表本身在 pdm 层和结构层里都没有了。原来的名字已经没处记，只能显示键
  SELECT
    tn.table_key, tn.table_key, 'table', NULL, 999999,
    0, 1,
    NULL, NULL, NULL,
    tn.content, tn.author, tn.updated_at,
    NULL, NULL
  FROM notes tn
  WHERE tn.column_key = ''
    AND NOT EXISTS (SELECT 1 FROM pdm_tables p WHERE p.key = tn.table_key)
    AND NOT EXISTS (SELECT 1 FROM db_tables d WHERE d.key = tn.table_key)
) AS b;

-- 字段的三层合并。规则和表一样，另外结构在连过库以后取结构层
CREATE VIEW v_column AS
SELECT
  b.table_key,
  b.key,
  b.name,
  b.position,
  b.synced AND NOT b.in_db                                     AS gone,
  COALESCE(b.pdm_zh, b.db_comment, first_line(b.note))         AS name_zh,
  b.pdm_zh IS NULL AND b.db_comment IS NULL
    AND first_line(b.note) IS NOT NULL                         AS name_zh_manual,
  CASE WHEN b.synced THEN COALESCE(b.db_comment, b.pdm_comment)
       ELSE b.pdm_comment END                                  AS comment,
  -- 结构：连过库取结构层，没连过库取 pdm 层。库里已经不存在的字段在结构层里没有记录，
  -- 退回 pdm 层的，带着删除线显示出来的时候还能看到它原来是什么类型
  CASE WHEN b.synced THEN COALESCE(b.db_data_type, b.pdm_data_type) ELSE b.pdm_data_type END   AS data_type,
  CASE WHEN b.synced THEN COALESCE(b.db_char_length, b.db_numeric_precision, b.pdm_length) ELSE b.pdm_length END AS length,
  CASE WHEN b.synced THEN COALESCE(b.db_nullable, b.pdm_nullable) ELSE b.pdm_nullable END     AS nullable,
  CASE WHEN b.synced THEN COALESCE(b.db_default, b.pdm_default) ELSE b.pdm_default END         AS default_value,
  CASE WHEN b.synced THEN COALESCE(b.db_is_pk, b.pdm_is_pk) ELSE b.pdm_is_pk END               AS is_pk,
  b.note,
  b.note_author,
  b.note_updated_at
FROM (
  SELECT
    pc.table_key,
    pc.key,
    COALESCE(dc.name, pc.name)                                  AS name,
    COALESCE(dc.position, pc.position)                          AS position,
    dc.key IS NOT NULL                                          AS in_db,
    EXISTS (SELECT 1 FROM meta WHERE key = 'db_synced_at' AND value <> '') AS synced,
    CASE WHEN pc.name_zh IS NOT NULL AND pc.name_zh <> pc.name THEN pc.name_zh
         ELSE NULLIF(TRIM(pc.comment), '') END                  AS pdm_zh,
    pc.comment                                                  AS pdm_comment,
    pc.data_type                                                AS pdm_data_type,
    pc.length                                                   AS pdm_length,
    -- pdm 里 Mandatory=1 是必填；没写的按可空算
    NOT COALESCE(pc.mandatory, 0)                               AS pdm_nullable,
    pc.default_value                                            AS pdm_default,
    COALESCE(pc.is_pk, 0)                                       AS pdm_is_pk,
    NULLIF(TRIM(dc.comment), '')                                AS db_comment,
    type_text(dc.data_type, dc.char_length, dc.numeric_precision, dc.numeric_scale) AS db_data_type,
    dc.char_length                                              AS db_char_length,
    dc.numeric_precision                                        AS db_numeric_precision,
    COALESCE(dc.nullable, 1)                                    AS db_nullable,
    dc.default_value                                            AS db_default,
    COALESCE(dc.is_pk, 0)                                       AS db_is_pk,
    cn.content                                                  AS note,
    cn.author                                                   AS note_author,
    cn.updated_at                                               AS note_updated_at
  FROM pdm_columns pc
  LEFT JOIN db_columns dc ON dc.table_key = pc.table_key AND dc.key = pc.key
  LEFT JOIN notes cn ON cn.table_key = pc.table_key AND cn.column_key = pc.key
  UNION ALL
  SELECT
    dc.table_key, dc.key, dc.name, dc.position,
    1,
    EXISTS (SELECT 1 FROM meta WHERE key = 'db_synced_at' AND value <> ''),
    NULL, NULL, NULL, NULL,
    1, NULL, 0,
    NULLIF(TRIM(dc.comment), ''),
    type_text(dc.data_type, dc.char_length, dc.numeric_precision, dc.numeric_scale),
    dc.char_length, dc.numeric_precision,
    COALESCE(dc.nullable, 1), dc.default_value, COALESCE(dc.is_pk, 0),
    cn.content, cn.author, cn.updated_at
  FROM db_columns dc
  LEFT JOIN notes cn ON cn.table_key = dc.table_key AND cn.column_key = dc.key
  WHERE NOT EXISTS (SELECT 1 FROM pdm_columns pc WHERE pc.table_key = dc.table_key AND pc.key = dc.key)
  UNION ALL
  -- 只剩备注的字段：pdm 层和结构层里都没有了，备注还挂着。排在表的最后
  SELECT
    cn.table_key, cn.column_key, cn.column_key, 999999,
    0, 1,
    NULL, NULL, NULL, NULL, NULL, NULL, 0,       -- pdm 的那几列
    NULL, NULL, NULL, NULL, NULL, NULL, 0,       -- 库里的那几列
    cn.content, cn.author, cn.updated_at
  FROM notes cn
  WHERE cn.column_key <> ''
    AND NOT EXISTS (SELECT 1 FROM pdm_columns pc WHERE pc.table_key = cn.table_key AND pc.key = cn.column_key)
    AND NOT EXISTS (SELECT 1 FROM db_columns dc WHERE dc.table_key = cn.table_key AND dc.key = cn.column_key)
) AS b;
"#;

/// 每个版本的建表语句。第 n 项把数据文件从第 n-1 版升到第 n 版
const MIGRATIONS: &[&str] = &[SCHEMA_V1];

/// 新建一个数据文件并建好表。
pub fn create(path: &Path) -> Result<Connection> {
    let mut conn = Connection::open(path).map_err(|e| sqlite(path, e))?;
    init(&conn, path)?;
    upgrade(&mut conn, path, 0)?;
    Ok(conn)
}

/// 打开一个已有的数据文件。`writable` 为 false 时以只读方式打开，查东西都用这种。
pub fn open(path: &Path, writable: bool) -> Result<Connection> {
    let mode = if writable {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let mut conn = Connection::open_with_flags(path, mode | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(|e| sqlite(path, e))?;
    if writable {
        init(&conn, path)?;
    }
    let version: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = 'schema_version'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|_| not_a_project(path))?;
    let Some(version) = version else {
        return Err(not_a_project(path));
    };
    let version: i64 = version.trim().parse().map_err(|_| not_a_project(path))?;
    // 现在只有第一版。以后有了第二版，比它旧的就升级，比它新的读不了
    match version.cmp(&(MIGRATIONS.len() as i64)) {
        Ordering::Greater => {
            return Err(StorageError::NewerVersion {
                path: path.display().to_string(),
            });
        }
        Ordering::Less => {
            // 老版本的数据文件只能以可写方式打开，升级要写东西
            if !writable {
                return Err(StorageError::NeedsUpgrade {
                    path: path.display().to_string(),
                });
            }
            upgrade(&mut conn, path, version)?;
        }
        Ordering::Equal => {}
    }
    register_functions(&conn).map_err(|e| sqlite(path, e))?;
    Ok(conn)
}

/// meta 里的一个属性
pub fn meta(conn: &Connection, path: &Path, key: &str) -> Result<Option<String>> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
        row.get(0)
    })
    .optional()
    .map_err(|e| sqlite(path, e))
}

/// 写 meta 里的一个属性。`value` 为 `None` 时删掉它
pub fn set_meta(conn: &Connection, path: &Path, key: &str, value: Option<&str>) -> Result<()> {
    match value {
        Some(value) => conn
            .execute(
                "INSERT INTO meta (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [key, value],
            )
            .map_err(|e| sqlite(path, e))?,
        None => conn
            .execute("DELETE FROM meta WHERE key = ?1", [key])
            .map_err(|e| sqlite(path, e))?,
    };
    Ok(())
}

/// 每次打开可写的数据文件都要做的事
fn init(conn: &Connection, path: &Path) -> Result<()> {
    conn.execute_batch(
        // 不用 WAL：WAL 会把新写的内容放在旁边的文件里，只拷走数据文件就不完整了
        "PRAGMA journal_mode = DELETE;
         PRAGMA foreign_keys = ON;",
    )
    .map_err(|e| sqlite(path, e))?;
    Ok(())
}

fn upgrade(conn: &mut Connection, path: &Path, from: i64) -> Result<()> {
    let tx = conn.transaction().map_err(|e| sqlite(path, e))?;
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(from as usize) {
        tx.execute_batch(sql).map_err(|e| sqlite(path, e))?;
        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)",
            [index as i64 + 1],
        )
        .map_err(|e| sqlite(path, e))?;
    }
    tx.commit().map_err(|e| sqlite(path, e))?;
    register_functions(conn).map_err(|e| sqlite(path, e))?;
    Ok(())
}

fn not_a_project(path: &Path) -> StorageError {
    StorageError::NotAProject(path.display().to_string())
}

fn register_functions(conn: &Connection) -> rusqlite::Result<()> {
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    conn.create_scalar_function("first_line", 1, flags, |context| {
        let text: Option<String> = context.get(0)?;
        Ok(first_line(text.as_deref()))
    })?;
    conn.create_scalar_function("type_text", 4, flags, |context| {
        let base: Option<String> = context.get(0)?;
        Ok(type_text(
            base.as_deref(),
            context.get(1)?,
            context.get(2)?,
            context.get(3)?,
        ))
    })
}

/// 备注的第一行：第一个不是空白的行，去掉首尾空白。没有就返回 `None`。
/// 没有中文名的对象把它当中文名显示，并标成手工的（设计方案 5.4）。
pub fn first_line(text: Option<&str>) -> Option<String> {
    text?
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

/// 结构层字段的类型文字。库里读来的是类型名和长度、精度这几个数，拼成平时看到的写法：
/// `VARCHAR2(32)`、`NUMBER(16,2)`、`DECIMAL(10)`、`DATE`。
/// MySQL 的类型名是小写的，统一写成大写。INT 这些不拼数字：MySQL 给它们的“精度”没有意义。
pub fn type_text(
    base: Option<&str>,
    char_length: Option<i64>,
    precision: Option<i64>,
    scale: Option<i64>,
) -> Option<String> {
    let base = base?.trim().to_uppercase();
    if base.is_empty() {
        return None;
    }
    let text = if matches!(base.as_str(), "NUMBER" | "DECIMAL" | "NUMERIC" | "DEC") {
        match (precision, scale) {
            (Some(precision), Some(scale)) => format!("{base}({precision},{scale})"),
            (Some(precision), None) => format!("{base}({precision})"),
            (None, _) => base,
        }
    } else if let Some(length) = char_length {
        format!("{base}({length})")
    } else {
        base
    };
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一个内存里的数据文件，表都建好了
    fn memory() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        register_functions(&conn).unwrap();
        conn
    }

    fn add_pdm_table(
        conn: &Connection,
        key: &str,
        name: &str,
        name_zh: Option<&str>,
        comment: Option<&str>,
    ) {
        conn.execute(
            "INSERT INTO pdm_tables (name, key, kind, name_zh, comment, module, position) VALUES (?1, ?2, 'table', ?3, ?4, NULL, 1)",
            rusqlite::params![name, key, name_zh, comment],
        )
        .unwrap();
    }

    fn add_pdm_column(
        conn: &Connection,
        table: &str,
        key: &str,
        name: &str,
        name_zh: Option<&str>,
        data_type: Option<&str>,
        mandatory: Option<i64>,
    ) {
        conn.execute(
            "INSERT INTO pdm_columns (table_key, key, name, name_zh, comment, data_type, mandatory, is_pk, position)
             VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, 0, 1)",
            rusqlite::params![table, key, name, name_zh, data_type, mandatory],
        )
        .unwrap();
    }

    fn add_db_table(conn: &Connection, key: &str, comment: Option<&str>) {
        conn.execute(
            "INSERT INTO db_tables (name, key, kind, comment, position) VALUES (?1, ?1, 'table', ?2, 1)",
            rusqlite::params![key, comment],
        )
        .unwrap();
    }

    fn add_db_column(
        conn: &Connection,
        table: &str,
        key: &str,
        data_type: &str,
        char_length: Option<i64>,
        comment: Option<&str>,
    ) {
        conn.execute(
            "INSERT INTO db_columns (table_key, key, name, data_type, char_length, nullable, is_pk, comment, position)
             VALUES (?1, ?2, ?2, ?3, ?4, 1, 0, ?5, 1)",
            rusqlite::params![table, key, data_type, char_length, comment],
        )
        .unwrap();
    }

    fn set_note(conn: &Connection, table: &str, column: &str, content: &str) {
        conn.execute(
            "INSERT INTO notes (table_key, column_key, content, author, updated_at) VALUES (?1, ?2, ?3, '我', '2026-11-26T10:00:00+08:00')",
            [table, column, content],
        )
        .unwrap();
    }

    fn table(
        conn: &Connection,
        key: &str,
    ) -> (
        String,
        bool,
        Option<String>,
        bool,
        Option<String>,
        Option<String>,
    ) {
        conn.query_row(
            "SELECT name, gone, name_zh, name_zh_manual, comment, note FROM v_table WHERE key = ?1",
            [key],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .unwrap()
    }

    struct Field {
        gone: bool,
        name_zh: Option<String>,
        name_zh_manual: bool,
        data_type: Option<String>,
        nullable: bool,
    }

    fn column(conn: &Connection, table: &str, key: &str) -> Field {
        conn.query_row(
            "SELECT gone, name_zh, name_zh_manual, data_type, nullable FROM v_column WHERE table_key = ?1 AND key = ?2",
            [table, key],
            |row| {
                Ok(Field {
                    gone: row.get(0)?,
                    name_zh: row.get(1)?,
                    name_zh_manual: row.get(2)?,
                    data_type: row.get(3)?,
                    nullable: row.get(4)?,
                })
            },
        )
        .unwrap()
    }

    #[test]
    fn 没连过库时结构和注释都取pdm层() {
        let conn = memory();
        add_pdm_table(&conn, "TUSER", "TUSER", Some("用户"), Some("用户表"));
        add_pdm_column(
            &conn,
            "TUSER",
            "C_ID",
            "C_ID",
            Some("编号"),
            Some("NUMBER(10)"),
            Some(1),
        );
        add_pdm_column(
            &conn,
            "TUSER",
            "C_NAME",
            "C_NAME",
            None,
            Some("VARCHAR2(32)"),
            None,
        );

        let (name, gone, name_zh, manual, comment, note) = table(&conn, "TUSER");
        assert_eq!(name, "TUSER");
        assert!(!gone);
        assert_eq!(name_zh.as_deref(), Some("用户"));
        assert!(!manual);
        assert_eq!(comment.as_deref(), Some("用户表"));
        assert_eq!(note, None);

        let id = column(&conn, "TUSER", "C_ID");
        assert_eq!(id.data_type.as_deref(), Some("NUMBER(10)"));
        // pdm 里 Mandatory=1 是必填
        assert!(!id.nullable);
        assert!(!id.gone);
        // pdm 里没有 Mandatory 的按可空算
        assert!(column(&conn, "TUSER", "C_NAME").nullable);
    }

    #[test]
    fn 中文名的取法() {
        let conn = memory();
        // Name 和 Code 不同才是中文名
        add_pdm_table(
            &conn,
            "A",
            "TCUSTBROKER",
            Some("tcustbroker"),
            Some("投资者的对应关系"),
        );
        // Name 和 Code 完全一样，取注释。区分大小写，所以 TCUSTBROKER 和 tCustBroker 都算不同
        add_pdm_table(&conn, "B", "torder", Some("torder"), Some("订单表"));
        add_pdm_table(&conn, "C", "torder2", Some("TOrder2"), Some("订单表二"));
        // 中文名和注释都没有，用手工备注的第一行，并标成手工的
        add_pdm_table(&conn, "D", "tnothing", Some("tnothing"), None);
        set_note(&conn, "D", "", "\n  备注的第一行  \n第二行");

        assert_eq!(table(&conn, "A").2.as_deref(), Some("tcustbroker"));
        assert!(!table(&conn, "A").3);
        assert_eq!(table(&conn, "B").2.as_deref(), Some("订单表"));
        assert_eq!(table(&conn, "C").2.as_deref(), Some("TOrder2"));
        let (_, _, name_zh, manual, _, note) = table(&conn, "D");
        assert_eq!(name_zh.as_deref(), Some("备注的第一行"));
        assert!(manual);
        assert_eq!(note.as_deref(), Some("\n  备注的第一行  \n第二行"));
    }

    #[test]
    fn 连过库之后结构以库为准并标出库中不存在的() {
        let conn = memory();
        add_pdm_table(&conn, "TUSER", "TUSER", Some("用户"), Some("pdm 的表注释"));
        add_pdm_column(
            &conn,
            "TUSER",
            "C_ID",
            "C_ID",
            Some("编号"),
            Some("NUMBER(10)"),
            Some(1),
        );
        add_pdm_column(&conn, "TUSER", "C_OLD", "C_OLD", None, Some("DATE"), None);
        add_pdm_table(&conn, "TGONE", "TGONE", Some("删掉的表"), None);
        // 库里：TUSER 还在，C_OLD 没了，多了一个 C_NEW；TGONE 没了；多了一张 TADDED
        add_db_table(&conn, "TUSER", Some("库里的表注释"));
        add_db_column(&conn, "TUSER", "C_ID", "VARCHAR2", Some(10), None);
        add_db_column(
            &conn,
            "TUSER",
            "C_NEW",
            "VARCHAR2",
            Some(32),
            Some("库里新加的字段"),
        );
        add_db_table(&conn, "TADDED", Some("库里新加的表"));
        conn.execute(
            "INSERT INTO meta (key, value) VALUES ('db_synced_at', '2026-11-26T10:00:00+08:00')",
            [],
        )
        .unwrap();

        // 表：库里有就用库里的注释，没有用 pdm 的
        let (_, gone, name_zh, manual, comment, _) = table(&conn, "TUSER");
        assert!(!gone);
        assert_eq!(name_zh.as_deref(), Some("用户"));
        assert!(!manual);
        assert_eq!(comment.as_deref(), Some("库里的表注释"));
        // pdm 里有、库里没有的表：库中不存在
        assert!(table(&conn, "TGONE").1);
        // 库里新加的表：中文名只能用库里的注释
        let (_, gone, name_zh, manual, comment, _) = table(&conn, "TADDED");
        assert!(!gone);
        assert_eq!(name_zh.as_deref(), Some("库里新加的表"));
        assert!(!manual);
        assert_eq!(comment.as_deref(), Some("库里新加的表"));

        // 字段：结构取库里的，类型文字是拼出来的
        let id = column(&conn, "TUSER", "C_ID");
        assert_eq!(id.data_type.as_deref(), Some("VARCHAR2(10)"));
        assert!(id.nullable);
        assert!(!id.gone);
        assert!(!id.name_zh_manual);
        assert!(column(&conn, "TUSER", "C_OLD").gone);
        let new = column(&conn, "TUSER", "C_NEW");
        assert!(!new.gone);
        assert_eq!(new.name_zh.as_deref(), Some("库里新加的字段"));
    }

    #[test]
    fn 类型文字的拼法() {
        assert_eq!(
            type_text(Some("VARCHAR2"), Some(32), None, None).as_deref(),
            Some("VARCHAR2(32)")
        );
        assert_eq!(
            type_text(Some("number"), None, Some(16), Some(2)).as_deref(),
            Some("NUMBER(16,2)")
        );
        assert_eq!(
            type_text(Some("decimal"), None, Some(10), None).as_deref(),
            Some("DECIMAL(10)")
        );
        assert_eq!(
            type_text(Some("number"), None, None, None).as_deref(),
            Some("NUMBER")
        );
        // INT 的“精度”没有意义，不拼上去
        assert_eq!(
            type_text(Some("bigint"), None, Some(20), Some(0)).as_deref(),
            Some("BIGINT")
        );
        assert_eq!(
            type_text(Some("TIMESTAMP(6)"), None, None, None).as_deref(),
            Some("TIMESTAMP(6)")
        );
        assert_eq!(
            type_text(Some("date"), None, None, None).as_deref(),
            Some("DATE")
        );
        assert_eq!(type_text(None, Some(32), None, None), None);
        assert_eq!(type_text(Some("  "), None, None, None), None);
    }

    #[test]
    fn 备注的第一行() {
        assert_eq!(
            first_line(Some("第一行\n第二行")).as_deref(),
            Some("第一行")
        );
        assert_eq!(
            first_line(Some("  \n\n  第一行  \r\n第二行")).as_deref(),
            Some("第一行")
        );
        assert_eq!(first_line(Some("   \n  ")), None);
        assert_eq!(first_line(None), None);
    }

    #[test]
    fn 新建的数据文件能打开而且格式版本是对的() {
        let dir = crate::test_support::TempDir::new("schema");
        let path = dir.path().join("新项目.sqlite");
        let conn = create(&path).unwrap();
        assert_eq!(
            meta(&conn, &path, "schema_version").unwrap().as_deref(),
            Some("1")
        );
        drop(conn);

        let conn = open(&path, false).unwrap();
        assert_eq!(
            meta(&conn, &path, "schema_version").unwrap().as_deref(),
            Some("1")
        );
        drop(conn);

        let conn = open(&path, true).unwrap();
        set_meta(&conn, &path, "name", Some("直销 3.8")).unwrap();
        set_meta(&conn, &path, "临时的", Some("x")).unwrap();
        set_meta(&conn, &path, "临时的", None).unwrap();
        drop(conn);
        let conn = open(&path, false).unwrap();
        assert_eq!(
            meta(&conn, &path, "name").unwrap().as_deref(),
            Some("直销 3.8")
        );
        assert_eq!(meta(&conn, &path, "临时的").unwrap(), None);
        // journal_mode 不是 wal
        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(mode.to_lowercase(), "delete");
    }

    #[test]
    fn 不是数据文件的打不开并说清楚() {
        let dir = crate::test_support::TempDir::new("not-project");
        let text = dir.path().join("说明.txt");
        std::fs::write(&text, "这不是数据文件").unwrap();
        assert!(matches!(
            open(&text, false),
            Err(StorageError::NotAProject(_))
        ));

        // 是 SQLite 库，但没有 meta 表
        let other = dir.path().join("别的.db");
        Connection::open(&other)
            .unwrap()
            .execute_batch("CREATE TABLE t (x)")
            .unwrap();
        assert!(matches!(
            open(&other, false),
            Err(StorageError::NotAProject(_))
        ));
    }
}
