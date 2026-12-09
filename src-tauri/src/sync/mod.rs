//! 连库同步（设计方案 5.3）：读库、比对、写入。
//!
//! 读库本身在 `db` 里，只在 Windows 上编译。这里管同步的整个过程，不连库也能测：
//!
//! 1. 读数据字典。读的过程中随时可以取消，取消或者读出错时什么都不写；
//! 2. 安全阀：同步过的项目，新读到的表数不到上次的 80% 就中止，什么都不写；
//! 3. 写入前把数据文件备份到 `backup\`；
//! 4. 在一个事务里整层替换结构层，更新同步时间、范围和数据源，重写“新增”“变更”的角标。
//!
//! 备注层不碰；中文名在 pdm 层里，也不碰。比对只在写入的时候做一次，结果记在 `sync_marks` 里，
//! 界面拿它打角标。
//!
//! “库中不存在”不用专门记：连过库以后（meta 里有同步时间），pdm 层或备注层里有、结构层里没有的就是，
//! 两个视图里现算（见 `storage::schema`）。

pub mod compare;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::Connection;
use serde::Serialize;
use thiserror::Error;

use crate::dictionary::{DbError, Dictionary, Step, Table, TableKind};
use crate::pdm::match_key;
use crate::storage::project::{
    self, META_DB_KIND, META_DB_SCHEMA, META_DB_SERVER, META_DB_SOURCE, META_DB_SOURCE_NAME,
    META_SYNCED_AT,
};
use crate::storage::{StorageError, backup, schema, sqlite};

pub use compare::{
    CompareItem, ITEMS as COMPARE_ITEMS, ItemInfo, TableChange, TableShape, parse as parse_compare,
};

/// 整个读取过程最多等多久。单次查询另有驱动自己的超时；这里管的是几步加起来一共别超过这个数
pub const READ_TIMEOUT: Duration = Duration::from_secs(600);

/// 新读到的表数不到上次的百分之多少就中止
const MIN_PERCENT: i64 = 80;

/// 这次同步连的是哪个库。写进数据文件，界面上显示“上次连的是哪个库”
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceInfo {
    /// 数据源的 ID，对应 settings.json 里的数据源
    pub id: String,
    pub name: String,
    /// `oracle` 或 `mysql`
    pub kind: String,
    /// Oracle 的服务名，MySQL 的库名
    pub server: String,
}

/// 读数据字典的办法。真正读库的实现只在 Windows 上有（`db` 模块）；测试里给一份造好的字典
pub trait Reader {
    /// 读出同步范围里的数据字典。每读一行调一次 `progress`（哪一步、这一步读到第几行），
    /// 它返回 `false` 表示不用再读了（用户取消了，或者超时），这时应该停下来，
    /// 返回 [`DbError::Cancelled`]
    fn read(
        &mut self,
        progress: &mut dyn FnMut(Step, usize) -> bool,
    ) -> std::result::Result<Dictionary, DbError>;
}

/// 同步过程中报给界面的事
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Progress {
    /// 正在连接
    Connecting,
    /// 正在读取
    Reading { step: Step, rows: usize },
    /// 读完了，正在比对、备份、写入
    Writing,
}

#[derive(Debug, Error)]
pub enum SyncError {
    #[error(transparent)]
    Storage(#[from] StorageError),
    #[error(
        "这次从库里读到 {current} 张表，不到上次的 {previous} 张的 {MIN_PERCENT}%，同步中止了，数据文件没有改动。先确认数据源和同步范围（{scope}）选得对不对"
    )]
    Shrunk {
        previous: u64,
        current: u64,
        scope: String,
    },
    #[error(
        "这次从库里一张表都没读到，同步中止了，数据文件没有改动。先确认只读账号能读数据字典，同步范围（{scope}）下也确实有表"
    )]
    Empty { scope: String },
    #[error("备份失败，没有写入。{source}")]
    Backup {
        #[source]
        source: StorageError,
    },
}

pub type Result<T> = std::result::Result<T, SyncError>;

/// 同步没做成的原因。不管是哪一种，数据文件都没有改动
#[derive(Debug, Error)]
pub enum Interrupted {
    #[error("读取超时：等了 {secs} 秒还没读完。库大的时候会慢一些，可以稍后再试")]
    Timeout { secs: u64 },
    #[error("已取消同步，数据文件没有改动")]
    Cancelled,
    #[error(transparent)]
    Db(#[from] DbError),
    #[error(transparent)]
    Sync(#[from] SyncError),
}

/// 同步的全过程（设计方案 5.3 的“步骤”）：读库，读完了再交给 `write` 写进数据文件。
/// 读的过程中每一行之间都会问一次 `cancelled`，用户点了取消就停下来。
/// `limit` 是整个读取过程的时间上限。不管在哪一步停下来，`write` 都不会被调到
pub fn run(
    reader: &mut dyn Reader,
    cancelled: &dyn Fn() -> bool,
    limit: Duration,
    on_progress: &mut dyn FnMut(Progress),
    write: impl FnOnce(&Dictionary) -> Result<Summary>,
) -> std::result::Result<Summary, Interrupted> {
    if cancelled() {
        return Err(Interrupted::Cancelled);
    }
    on_progress(Progress::Connecting);
    let started = Instant::now();
    let mut timed_out = false;
    let dictionary = reader.read(&mut |step, rows| {
        if started.elapsed() >= limit {
            timed_out = true;
            return false;
        }
        on_progress(Progress::Reading { step, rows });
        !cancelled()
    });
    let dictionary = match dictionary {
        Ok(dictionary) => dictionary,
        // 超时也是从进度回调这里喊停的，驱动的眼里只是被取消了
        Err(DbError::Cancelled) if timed_out => {
            return Err(Interrupted::Timeout {
                secs: limit.as_secs(),
            });
        }
        Err(DbError::Cancelled) => return Err(Interrupted::Cancelled),
        Err(e) => return Err(e.into()),
    };
    // 读完到写入之间还有一点时间，这时候点了取消也不写
    if cancelled() {
        return Err(Interrupted::Cancelled);
    }
    on_progress(Progress::Writing);
    write(&dictionary).map_err(Interrupted::from)
}

/// 同步完成后的汇总。只给数量，不给明细（设计方案 5.3）
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    /// 库里的表和视图
    pub table_count: u64,
    pub column_count: u64,
    pub table_comment_count: u64,
    pub column_comment_count: u64,
    pub pk_column_count: u64,
    /// 这次新增的表
    pub new_table_count: u64,
    /// 有变更的表：新增字段、删除字段、字段长度变化
    pub changed_table_count: u64,
    /// 没有变化的表
    pub same_table_count: u64,
    /// 库里已经不存在的表
    pub gone_table_count: u64,
    /// 库里已经不存在的字段。表本身已经不存在的不算，它们跟着表走
    pub gone_column_count: u64,
    /// 有中文说明的字段：pdm 读进来的中文名、库里的注释、手工备注的第一行
    pub named_column_count: u64,
    /// 同步范围里几个用户下重名，没有写进去的表
    pub skipped: Vec<Skipped>,
    /// 写入前的备份放在哪里
    pub backup_file: String,
}

/// 一张因为重名没有写进去的表
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Skipped {
    pub schema: String,
    pub name: String,
    /// 留下的是哪个用户（库）下的同名表
    pub kept_schema: String,
}

/// 把读到的数据字典写进一个项目（设计方案 5.3 步骤的 3 到 5）。
/// 顺序是：安全阀、备份、在一个事务里整层替换。前面任何一步没过，数据文件都不会有改动
pub fn apply(
    conn: &mut Connection,
    path: &Path,
    data_dir: &Path,
    dictionary: &Dictionary,
    source: &SourceInfo,
    schemas: &[String],
    compare: &[CompareItem],
) -> Result<Summary> {
    let scope = schemas.join(", ");
    if dictionary.tables.is_empty() {
        return Err(SyncError::Empty { scope });
    }
    let synced_before =
        schema::meta(conn, path, META_SYNCED_AT)?.is_some_and(|value| !value.trim().is_empty());

    // 1. 安全阀。只对同步过的项目生效：第一次同步没有“上次的表数”
    if synced_before {
        let previous: i64 = conn
            .query_row("SELECT COUNT(*) FROM db_tables", [], |row| row.get(0))
            .map_err(|e| sqlite(path, e))?;
        let current = dictionary.tables.len() as i64;
        if current * 100 < previous * MIN_PERCENT {
            tracing::warn!(project = %path.display(), previous, current, "表数骤降，同步中止");
            return Err(SyncError::Shrunk {
                previous: previous as u64,
                current: current as u64,
                scope,
            });
        }
    }

    // 2. 比对用的“原来”：同步过取上次的结构层，第一次同步取 pdm 层
    let (existed, shapes) = load_before(conn, path, synced_before)?;
    let (kept, skipped) = resolve_duplicates(dictionary, &load_pdm_names(conn, path)?);

    // 3. 备份。备份不下来就不写。
    // 项目里本来就是空的（不读 pdm 直接建的，第一次同步），没什么可丢的，不用备份
    let (has_anything,): (bool,) = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM pdm_tables) OR EXISTS (SELECT 1 FROM notes)",
            [],
            |row| Ok((row.get(0)?,)),
        )
        .map_err(|e| sqlite(path, e))?;
    let backup_file = if synced_before || has_anything {
        Some(backup::before_write(data_dir, path).map_err(|source| SyncError::Backup { source })?)
    } else {
        None
    };

    // 4. 一个事务里整层替换。事务没提交之前，数据文件还是原来的样子
    let tx = conn.transaction().map_err(|e| sqlite(path, e))?;
    tx.execute_batch("DELETE FROM db_columns; DELETE FROM db_tables; DELETE FROM sync_marks;")
        .map_err(|e| sqlite(path, e))?;
    {
        let mut insert_table = tx
            .prepare(
                "INSERT INTO db_tables (name, key, kind, name_zh, comment, module, position)
                 VALUES (?1, ?2, ?3, NULL, ?4, NULL, ?5)",
            )
            .map_err(|e| sqlite(path, e))?;
        let mut insert_column = tx
            .prepare(
                "INSERT INTO db_columns (table_key, key, name, data_type, char_length, byte_length,
                                         numeric_precision, numeric_scale, nullable, default_value, is_pk,
                                         comment, position)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            )
            .map_err(|e| sqlite(path, e))?;
        let mut insert_mark = tx
            .prepare("INSERT INTO sync_marks (table_key, kind, note) VALUES (?1, ?2, ?3)")
            .map_err(|e| sqlite(path, e))?;
        for (index, table) in kept.iter().enumerate() {
            let key = match_key(&table.name);
            insert_table
                .execute(rusqlite::params![
                    table.name,
                    key,
                    kind(table.kind),
                    table.comment,
                    index as i64 + 1
                ])
                .map_err(|e| sqlite(path, e))?;
            // 字段名只差大小写的两个字段，键是一样的，数据文件里也只放得下一个。留第一个
            let mut seen = HashSet::with_capacity(table.columns.len());
            for column in &table.columns {
                let column_key = match_key(&column.name);
                if !seen.insert(column_key.clone()) {
                    tracing::warn!(
                        table = %table.name,
                        column = %column.name,
                        "同一张表里有两个字段的名字只差大小写，只留了第一个"
                    );
                    continue;
                }
                insert_column
                    .execute(rusqlite::params![
                        key,
                        column_key,
                        column.name,
                        column.data_type,
                        column.char_length,
                        column.byte_length,
                        column.numeric_precision,
                        column.numeric_scale,
                        column.nullable,
                        column.default_value,
                        column.is_pk,
                        column.comment,
                        column.position
                    ])
                    .map_err(|e| sqlite(path, e))?;
            }
            let change = compare::compare_table(
                existed.contains(&key).then(|| shapes.get(&key)).flatten(),
                &table.columns,
                compare,
            );
            if !existed.contains(&key) {
                insert_mark
                    .execute(rusqlite::params![key, "new", ""])
                    .map_err(|e| sqlite(path, e))?;
            } else if change.is_changed() {
                insert_mark
                    .execute(rusqlite::params![key, "change", change.note()])
                    .map_err(|e| sqlite(path, e))?;
            }
        }
    }
    let synced_at = project::now();
    for (key, value) in [
        (META_SYNCED_AT, Some(synced_at.as_str())),
        (META_DB_SCHEMA, Some(scope.as_str())),
        (META_DB_SOURCE, Some(source.id.as_str())),
        (META_DB_SOURCE_NAME, Some(source.name.as_str())),
        (META_DB_KIND, Some(source.kind.as_str())),
        (META_DB_SERVER, Some(source.server.as_str())),
    ] {
        schema::set_meta(&tx, path, key, value)?;
    }
    tx.commit().map_err(|e| sqlite(path, e))?;

    let summary = load_summary(conn, path, skipped, backup_file)?;
    tracing::info!(
        project = %path.display(),
        tables = summary.table_count,
        new = summary.new_table_count,
        changed = summary.changed_table_count,
        gone = summary.gone_table_count,
        skipped = summary.skipped.len(),
        "连库同步完成，已写入数据文件"
    );
    Ok(summary)
}

fn kind(kind: TableKind) -> &'static str {
    match kind {
        TableKind::Table => "table",
        TableKind::View => "view",
    }
}

/// 同步范围里几个用户下有同名表时，数据文件只放得下一张（键只有表名）。留哪一张：
/// 和 pdm 层里的名字一模一样的那张优先（大小写撞名时“保留原样匹配的那一个”，设计方案第 10 节），
/// 都不一样就留先读到的那张。其余的跳过并记日志
fn resolve_duplicates<'a>(
    dictionary: &'a Dictionary,
    pdm_names: &HashMap<String, String>,
) -> (Vec<&'a Table>, Vec<Skipped>) {
    let mut kept: Vec<&Table> = Vec::with_capacity(dictionary.tables.len());
    let mut at_of: HashMap<String, usize> = HashMap::new();
    let mut skipped = Vec::new();
    for table in &dictionary.tables {
        let key = match_key(&table.name);
        let Some(&at) = at_of.get(&key) else {
            at_of.insert(key, kept.len());
            kept.push(table);
            continue;
        };
        let exact = |candidate: &Table| {
            pdm_names
                .get(&key)
                .is_some_and(|name| *name == candidate.name)
        };
        let (winner, loser) = match (exact(kept[at]), exact(table)) {
            (false, true) => (table, kept[at]),
            _ => (kept[at], table),
        };
        kept[at] = winner;
        tracing::warn!(
            schema = %loser.schema,
            table = %loser.name,
            kept_schema = %winner.schema,
            "两个用户下有同名的表，只保留了一个用户下的那张"
        );
        skipped.push(Skipped {
            schema: loser.schema.clone(),
            name: loser.name.clone(),
            kept_schema: winner.schema.clone(),
        });
    }
    (kept, skipped)
}

fn load_pdm_names(conn: &Connection, path: &Path) -> Result<HashMap<String, String>> {
    let mut statement = conn
        .prepare("SELECT key, name FROM pdm_tables")
        .map_err(|e| sqlite(path, e))?;
    let mut names = HashMap::new();
    let mut rows = statement.query([]).map_err(|e| sqlite(path, e))?;
    while let Some(row) = rows.next().map_err(|e| sqlite(path, e))? {
        names.insert(
            row.get::<_, String>(0).map_err(|e| sqlite(path, e))?,
            row.get::<_, String>(1).map_err(|e| sqlite(path, e))?,
        );
    }
    Ok(names)
}

/// 比对用的“原来”。返回原来有哪些表，和每张表每个字段的长度信息
fn load_before(
    conn: &Connection,
    path: &Path,
    synced: bool,
) -> Result<(HashSet<String>, HashMap<String, TableShape>)> {
    let (tables, columns) = if synced {
        (
            "SELECT key FROM db_tables",
            "SELECT table_key, key, data_type, char_length, numeric_precision, numeric_scale FROM db_columns",
        )
    } else {
        (
            "SELECT key FROM pdm_tables",
            "SELECT table_key, key, data_type, length, precision, scale FROM pdm_columns",
        )
    };
    let mut existed = HashSet::new();
    let mut statement = conn.prepare(tables).map_err(|e| sqlite(path, e))?;
    let mut rows = statement.query([]).map_err(|e| sqlite(path, e))?;
    while let Some(row) = rows.next().map_err(|e| sqlite(path, e))? {
        existed.insert(row.get::<_, String>(0).map_err(|e| sqlite(path, e))?);
    }
    drop(rows);
    drop(statement);

    let mut shapes: HashMap<String, TableShape> = HashMap::new();
    let mut statement = conn.prepare(columns).map_err(|e| sqlite(path, e))?;
    let mut rows = statement.query([]).map_err(|e| sqlite(path, e))?;
    while let Some(row) = rows.next().map_err(|e| sqlite(path, e))? {
        let table_key: String = row.get(0).map_err(|e| sqlite(path, e))?;
        let key: String = row.get(1).map_err(|e| sqlite(path, e))?;
        let data_type: Option<String> = row.get(2).map_err(|e| sqlite(path, e))?;
        let number = |at: usize| row.get::<_, Option<i64>>(at).map_err(|e| sqlite(path, e));
        let (first, second, third) = (number(3)?, number(4)?, number(5)?);
        let shape = if synced {
            compare::Shape::db(data_type.as_deref().unwrap_or(""), first, second, third)
        } else {
            compare::Shape::pdm(data_type.as_deref(), first, second, third)
        };
        shapes.entry(table_key).or_default().insert(key, shape);
    }
    Ok((existed, shapes))
}

/// 写完以后从数据文件里数出来的汇总
fn load_summary(
    conn: &Connection,
    path: &Path,
    skipped: Vec<Skipped>,
    backup_file: Option<PathBuf>,
) -> Result<Summary> {
    let (table_count, table_comment_count, gone_table_count, new_table_count, changed_table_count): (
        i64,
        i64,
        i64,
        i64,
        i64,
    ) = conn
        .query_row(
            "SELECT
               (SELECT COUNT(*) FROM v_table WHERE NOT gone),
               (SELECT COUNT(*) FROM v_table WHERE NOT gone AND comment IS NOT NULL AND comment <> ''),
               (SELECT COUNT(*) FROM v_table WHERE gone),
               (SELECT COUNT(*) FROM sync_marks WHERE kind = 'new'),
               (SELECT COUNT(*) FROM sync_marks WHERE kind = 'change')",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .map_err(|e| sqlite(path, e))?;
    let (column_count, column_comment_count, pk_column_count, named_column_count, gone_column_count): (
        i64,
        i64,
        i64,
        i64,
        i64,
    ) = conn
        .query_row(
            "SELECT
               (SELECT COUNT(*) FROM v_column WHERE NOT gone),
               (SELECT COUNT(*) FROM v_column WHERE NOT gone AND comment IS NOT NULL AND comment <> ''),
               (SELECT COUNT(*) FROM v_column WHERE NOT gone AND is_pk),
               (SELECT COUNT(*) FROM v_column WHERE NOT gone AND name_zh IS NOT NULL),
               (SELECT COUNT(*) FROM v_column c
                 WHERE c.gone
                   AND EXISTS (SELECT 1 FROM v_table t WHERE t.key = c.table_key AND NOT t.gone))",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .map_err(|e| sqlite(path, e))?;
    let count = |value: i64| value.max(0) as u64;
    let new_table_count = count(new_table_count);
    let changed_table_count = count(changed_table_count);
    let table_count = count(table_count);
    Ok(Summary {
        table_count,
        column_count: count(column_count),
        table_comment_count: count(table_comment_count),
        column_comment_count: count(column_comment_count),
        pk_column_count: count(pk_column_count),
        new_table_count,
        changed_table_count,
        same_table_count: table_count
            .saturating_sub(new_table_count)
            .saturating_sub(changed_table_count),
        gone_table_count: count(gone_table_count),
        gone_column_count: count(gone_column_count),
        named_column_count: count(named_column_count),
        skipped,
        backup_file: backup_file.map_or_else(String::new, |path| path.display().to_string()),
    })
}
