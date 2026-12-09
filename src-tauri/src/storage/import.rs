//! 导入同事的数据文件（设计方案 5.6）。“打开项目”是同一个入口，按文件分：`.pdm` 新建项目
//! （在 `project.rs`），同事给的数据文件（.sqlite，旧版的 .pdmreader 也行）走这里。
//!
//! 按文件里的项目 ID 认：
//! - 本机没有这个项目：把文件拷进数据目录，新增一个项目；
//! - 本机已有：合并。表结构和中文名整体取上次同步时间新的那份。手工备注按四条规则处理：
//!   对方写了、本机没写的自动填入；本机写了的不会被对方的空值覆盖；
//!   两边都写了、内容一样的不动；两边都写了、内容不一样的逐条由用户选。
//!   本机的数据源绑定保留。
//!
//! 合并前先备份本机的数据文件，整个合并在一个事务里做完。
//!
//! 同事的文件只读，不改它。合并时先把它拷一份到临时文件再用：一是原文件要是老版本的格式，
//! 升级的是这份拷贝；二是做到一半原文件被人改了也不受影响。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::project::{
    self, META_DB_KIND, META_DB_SCHEMA, META_DB_SERVER, META_NAME, META_PROJECT_ID, META_SYNCED_AT,
    Note, Project,
};
use super::{Library, PROJECT_EXT, Result, StorageError, backup, schema, sqlite};

/// 表结构和中文名采用哪一边的
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    /// 本机的
    Mine,
    /// 同事文件里的
    Theirs,
}

/// 一条手工备注的位置
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteKey {
    pub table_key: String,
    /// 空字符串表示表级备注
    pub column_key: String,
}

/// 一条备注摆在哪个位置、写了什么。位置带上名字，界面上好认
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlacedNote {
    #[serde(flatten)]
    pub key: NoteKey,
    /// 表名，原样。原名已经没处查的，就是键
    pub table_name: String,
    /// 字段名。表级备注是空字符串
    pub column_name: String,
    pub note: Note,
}

/// 两边都写了、内容不一样的备注
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Clash {
    #[serde(flatten)]
    pub key: NoteKey,
    pub table_name: String,
    pub column_name: String,
    pub mine: Note,
    pub theirs: Note,
}

/// 导入之前先看一眼会怎么处理，界面上告诉用户以后再动手
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPlan {
    /// 本机对应的那个项目。本机还没有这个项目时，是照着同事文件的样子拼出来的，
    /// 路径是它将被拷到的地方
    pub project: Project,
    /// 本机还没有这个项目：新增一个，不用合并
    pub is_new: bool,
    /// 表结构和中文名采用哪一边的。新增项目时一定是 `Theirs`
    pub structure: Side,
    /// 为什么采用这一边，一句话
    pub structure_why: String,
    /// 对方写了、本机没写：自动填入
    pub fill: Vec<PlacedNote>,
    /// 本机写了、对方没写：保留不动
    pub kept: usize,
    /// 两边都写了、内容一样：不动
    pub same: usize,
    /// 两边都写了、内容不一样：逐条选
    pub clashes: Vec<Clash>,
}

/// 导入的结果
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
    pub project: Project,
    pub is_new: bool,
    pub structure: Side,
    /// 对方写了、本机没写，填进来多少条
    pub filled: usize,
    /// 本机写了、对方没写，留着多少条
    pub kept: usize,
    /// 两边都写了、内容一样，多少条
    pub same: usize,
    /// 两边都写了、内容不一样，多少条
    pub clashed: usize,
    /// 冲突的里面，用了同事那边多少条
    pub took_theirs: usize,
    /// 合并前本机数据文件的备份。新增项目时是空串
    pub backup_file: String,
}

/// 同事文件的临时拷贝，用完就删
struct WorkingCopy {
    path: PathBuf,
}

impl WorkingCopy {
    fn new(incoming: &Path) -> Result<Self> {
        let path = std::env::temp_dir().join(format!(
            "pdm-reader-import-{}.{}",
            uuid::Uuid::new_v4().simple(),
            PROJECT_EXT
        ));
        std::fs::copy(incoming, &path).map_err(|e| super::io(incoming, e))?;
        Ok(WorkingCopy { path })
    }
}

impl Drop for WorkingCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// 打开同事文件的拷贝。老版本格式的在拷贝上顺手升级。
/// 报错里说的是原文件，不是那份拷贝
fn open_copy(copy: &WorkingCopy, incoming: &Path) -> Result<Connection> {
    // 先按只读打开：不是数据文件的话这里就会说清楚。以可写方式打开会先执行 PRAGMA，
    // 对着一个不是数据库的文件报出来的错不好懂
    let opened = match schema::open(&copy.path, false) {
        Err(StorageError::NeedsUpgrade { .. }) => schema::open(&copy.path, true),
        other => other,
    };
    opened.map_err(|e| {
        let shown = incoming.display().to_string();
        match e {
            StorageError::NotAProject(_) => StorageError::NotAProject(shown),
            StorageError::NewerVersion { .. } => StorageError::NewerVersion { path: shown },
            StorageError::NeedsUpgrade { .. } => StorageError::NeedsUpgrade { path: shown },
            StorageError::Sqlite { source, .. } => StorageError::Sqlite {
                path: shown,
                source,
            },
            other => other,
        }
    })
}

/// 两个路径指的是不是同一个文件。判断不了（文件不在了之类）就当不是
fn same_file(a: &Path, b: &Path) -> bool {
    let a = std::fs::canonicalize(a).ok();
    let b = std::fs::canonicalize(b).ok();
    a.zip(b).is_some_and(|(a, b)| a == b)
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("未命名项目")
        .to_string()
}

/// 上次同步的时间，原样。没连过库是 `None`
fn synced_at(conn: &Connection, path: &Path) -> Result<Option<String>> {
    Ok(schema::meta(conn, path, META_SYNCED_AT)?.filter(|at| !at.trim().is_empty()))
}

fn parse_time(at: &str) -> Option<chrono::DateTime<chrono::FixedOffset>> {
    chrono::DateTime::parse_from_rfc3339(at.trim()).ok()
}

/// 表结构和中文名采用哪一边的（设计方案 5.6）：上次同步时间新的那份。
/// 没连过库的算最旧；两边都没连过库时，结构本来就是同一份 pdm 读出来的，留本机的。
/// 返回采用哪一边，和一句给人看的理由
fn choose_structure(
    mine: &Connection,
    mine_path: &Path,
    theirs: &Connection,
    theirs_path: &Path,
) -> Result<(Side, String)> {
    let my_at = synced_at(mine, mine_path)?;
    let their_at = synced_at(theirs, theirs_path)?;
    // 显示成“11-27 07:03”
    let show = |at: &str| {
        parse_time(at)
            .map(|time| time.format("%m-%d %H:%M").to_string())
            .unwrap_or_else(|| at.trim().chars().take(16).collect())
    };
    let newer = |a: &str, b: &str| match (parse_time(a), parse_time(b)) {
        (Some(a), Some(b)) => a > b,
        // 有读不懂的就按文字比，总得有个结果
        _ => a.trim() > b.trim(),
    };
    Ok(match (my_at, their_at) {
        (Some(my), Some(their)) if newer(&their, &my) => (
            Side::Theirs,
            format!(
                "他上次同步 {}，比本机的 {} 新，表结构和中文名采用他那边的",
                show(&their),
                show(&my)
            ),
        ),
        (Some(my), Some(their)) => (
            Side::Mine,
            format!(
                "本机上次同步 {}，不比他的 {} 旧，表结构和中文名保留本机的",
                show(&my),
                show(&their)
            ),
        ),
        (None, Some(their)) => (
            Side::Theirs,
            format!(
                "他连过库（上次同步 {}），本机没连过，表结构和中文名采用他那边的",
                show(&their)
            ),
        ),
        (Some(my), None) => (
            Side::Mine,
            format!(
                "本机连过库（上次同步 {}），他没连过，表结构和中文名保留本机的",
                show(&my)
            ),
        ),
        (None, None) => (
            Side::Mine,
            "两边都没连过库，表结构是同一份 pdm 读出来的，保留本机的".to_string(),
        ),
    })
}

fn read_notes(conn: &Connection, path: &Path) -> Result<BTreeMap<NoteKey, Note>> {
    let mut statement = conn
        .prepare("SELECT table_key, column_key, content, author, updated_at FROM notes")
        .map_err(|e| sqlite(path, e))?;
    let mut rows = statement.query([]).map_err(|e| sqlite(path, e))?;
    let mut notes = BTreeMap::new();
    while let Some(row) = rows.next().map_err(|e| sqlite(path, e))? {
        let text = |at: usize| row.get::<_, String>(at).map_err(|e| sqlite(path, e));
        notes.insert(
            NoteKey {
                table_key: text(0)?,
                column_key: text(1)?,
            },
            Note {
                content: text(2)?,
                author: text(3)?,
                updated_at: text(4)?,
            },
        );
    }
    Ok(notes)
}

/// 备注所在的表和字段叫什么，原样的名字。原名查不到的用键
fn place(conn: &Connection, path: &Path, key: &NoteKey) -> Result<(String, String)> {
    let table_name = conn
        .query_row(
            "SELECT name FROM v_table WHERE key = ?1",
            [&key.table_key],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| sqlite(path, e))?
        .unwrap_or_else(|| key.table_key.clone());
    let column_name = if key.column_key.is_empty() {
        String::new()
    } else {
        conn.query_row(
            "SELECT name FROM v_column WHERE table_key = ?1 AND key = ?2",
            [&key.table_key, &key.column_key],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| sqlite(path, e))?
        .unwrap_or_else(|| key.column_key.clone())
    };
    Ok((table_name, column_name))
}

/// 比两边的手工备注，分成四类（设计方案 5.6）：
/// 对方写了本机没写的、本机写了对方没写的条数、两边一样的条数、两边不一样的
fn compare_notes(
    mine: &Connection,
    mine_path: &Path,
    theirs: &Connection,
    theirs_path: &Path,
) -> Result<(Vec<PlacedNote>, usize, usize, Vec<Clash>)> {
    let my_notes = read_notes(mine, mine_path)?;
    let their_notes = read_notes(theirs, theirs_path)?;
    let mut fill = Vec::new();
    let mut kept = 0;
    let mut same = 0;
    let mut clashes = Vec::new();
    for (key, note) in &my_notes {
        match their_notes.get(key) {
            None => kept += 1,
            Some(their) if their.content == note.content => same += 1,
            Some(their) => {
                let (table_name, column_name) = place(mine, mine_path, key)?;
                clashes.push(Clash {
                    key: key.clone(),
                    table_name,
                    column_name,
                    mine: note.clone(),
                    theirs: their.clone(),
                });
            }
        }
    }
    for (key, note) in &their_notes {
        if my_notes.contains_key(key) {
            continue;
        }
        let (table_name, column_name) = place(theirs, theirs_path, key)?;
        fill.push(PlacedNote {
            key: key.clone(),
            table_name,
            column_name,
            note: note.clone(),
        });
    }
    Ok((fill, kept, same, clashes))
}

impl Library {
    /// 看看导入这个数据文件会怎么处理（设计方案 5.6）。不改任何东西
    pub fn plan_import(&self, incoming: &Path) -> Result<ImportPlan> {
        let copy = WorkingCopy::new(incoming)?;
        let theirs = open_copy(&copy, incoming)?;
        let Some(id) = schema::meta(&theirs, &copy.path, META_PROJECT_ID)? else {
            return Err(StorageError::NotAProject(incoming.display().to_string()));
        };
        let Some(mine) = self.projects.iter().find(|project| project.id == id) else {
            // 本机还没有这个项目：新增一个。项目名跟着拷进去以后的文件名走，重名时加序号，和新建项目一样
            let mut project = project::load(&copy.path)?;
            let name = schema::meta(&theirs, &copy.path, META_NAME)?
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| "未命名项目".to_string());
            let target = project::free_path(&self.data_dir, &name);
            project.path = target.display().to_string();
            project.name = file_stem(&target);
            return Ok(ImportPlan {
                project,
                is_new: true,
                structure: Side::Theirs,
                structure_why: "本机还没有这个项目，新增一个".to_string(),
                fill: Vec::new(),
                kept: 0,
                same: 0,
                clashes: Vec::new(),
            });
        };
        // 选的就是数据目录里本机自己的那个文件
        if same_file(incoming, Path::new(&mine.path)) {
            return Err(StorageError::Import(
                "这是本机自己的项目，不用导入".to_string(),
            ));
        }
        let my_conn = self.open(mine)?;
        let my_path = Path::new(&mine.path);
        let (structure, structure_why) = choose_structure(&my_conn, my_path, &theirs, &copy.path)?;
        let (fill, kept, same, clashes) = compare_notes(&my_conn, my_path, &theirs, &copy.path)?;
        Ok(ImportPlan {
            project: mine.clone(),
            is_new: false,
            structure,
            structure_why,
            fill,
            kept,
            same,
            clashes,
        })
    }

    /// 按用户选好的做导入（设计方案 5.6）。本机没有这个项目就是新增；有的话合并：
    /// 先备份，表结构和中文名整层换成该用的那一边，备注按四条规则处理，都在一个事务里。
    /// `take_theirs` 是冲突的备注里决定用同事那边的那些，不在名单里的冲突都保留本机的
    pub fn import(&self, incoming: &Path, take_theirs: &[NoteKey]) -> Result<Imported> {
        let plan = self.plan_import(incoming)?;
        let copy = WorkingCopy::new(incoming)?;
        let theirs = open_copy(&copy, incoming)?;
        if plan.is_new {
            return self.add_project(&copy.path, &plan);
        }
        let mine = Path::new(&plan.project.path);

        let backup_file = backup::before_write(&self.data_dir, mine)?;
        let mut conn = schema::open(mine, true)?;
        let attached = copy.path.to_string_lossy().into_owned();
        conn.execute("ATTACH DATABASE ?1 AS theirs", [attached])
            .map_err(|e| sqlite(mine, e))?;
        let tx = conn.transaction().map_err(|e| sqlite(mine, e))?;

        if plan.structure == Side::Theirs {
            // 整层换掉：pdm 层、结构层、上次同步的角标。备注层不动
            tx.execute_batch(
                "DELETE FROM main.pdm_columns; DELETE FROM main.pdm_tables;
                 DELETE FROM main.db_columns; DELETE FROM main.db_tables;
                 DELETE FROM main.sync_marks;
                 INSERT INTO main.pdm_tables SELECT * FROM theirs.pdm_tables;
                 INSERT INTO main.pdm_columns SELECT * FROM theirs.pdm_columns;
                 INSERT INTO main.db_tables SELECT * FROM theirs.db_tables;
                 INSERT INTO main.db_columns SELECT * FROM theirs.db_columns;
                 INSERT INTO main.sync_marks SELECT * FROM theirs.sync_marks;",
            )
            .map_err(|e| sqlite(mine, e))?;
            // 描述这份结构的几项跟着结构走。连的是哪个数据源是本机的事，留着
            for key in [META_SYNCED_AT, META_DB_SCHEMA, META_DB_KIND, META_DB_SERVER] {
                let value = schema::meta(&theirs, &copy.path, key)?;
                schema::set_meta(&tx, mine, key, value.as_deref())?;
            }
        }

        // 对方写了、本机没写的填进来。本机已经有的那条主键冲突，被忽略，不会被盖掉
        tx.execute(
            "INSERT OR IGNORE INTO main.notes (table_key, column_key, content, author, updated_at, origin)
             SELECT table_key, column_key, content, author, updated_at, origin FROM theirs.notes",
            [],
        )
        .map_err(|e| sqlite(mine, e))?;
        // 冲突的里面用户选了用他的
        let mut took_theirs = 0;
        for key in take_theirs {
            let changed = tx
                .execute(
                    "INSERT INTO main.notes (table_key, column_key, content, author, updated_at, origin)
                     SELECT table_key, column_key, content, author, updated_at, origin FROM theirs.notes
                      WHERE table_key = ?1 AND column_key = ?2
                     ON CONFLICT(table_key, column_key)
                     DO UPDATE SET content = excluded.content, author = excluded.author,
                                   updated_at = excluded.updated_at, origin = excluded.origin",
                    [&key.table_key, &key.column_key],
                )
                .map_err(|e| sqlite(mine, e))?;
            took_theirs += changed;
        }
        tx.commit().map_err(|e| sqlite(mine, e))?;
        drop(conn);

        tracing::info!(
            project = %plan.project.name,
            structure = ?plan.structure,
            filled = plan.fill.len(),
            kept = plan.kept,
            same = plan.same,
            clashed = plan.clashes.len(),
            took_theirs,
            "导入了同事的数据文件，合并完成"
        );
        Ok(Imported {
            project: project::load(mine)?,
            is_new: false,
            structure: plan.structure,
            filled: plan.fill.len(),
            kept: plan.kept,
            same: plan.same,
            clashed: plan.clashes.len(),
            took_theirs,
            backup_file: backup_file.display().to_string(),
        })
    }

    /// 本机还没有这个项目：把文件拷进数据目录
    fn add_project(&self, from: &Path, plan: &ImportPlan) -> Result<Imported> {
        std::fs::create_dir_all(&self.data_dir).map_err(|e| super::io(&self.data_dir, e))?;
        let target = Path::new(&plan.project.path);
        std::fs::copy(from, target).map_err(|e| super::io(target, e))?;
        let conn = schema::open(target, true)?;
        schema::set_meta(&conn, target, META_NAME, Some(&plan.project.name))?;
        drop(conn);
        tracing::info!(
            project = %plan.project.name,
            file = %target.display(),
            "导入了同事的数据文件，新增了一个项目"
        );
        Ok(Imported {
            project: project::load(target)?,
            is_new: true,
            structure: Side::Theirs,
            filled: 0,
            kept: 0,
            same: 0,
            clashed: 0,
            took_theirs: 0,
            backup_file: String::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdm::{PdmColumn, PdmKind, PdmModel, PdmTable};
    use crate::test_support::TempDir;

    fn model(tables: &[(&str, &[&str])]) -> PdmModel {
        PdmModel {
            name: "演示".into(),
            code: "Demo".into(),
            target: "ORACLE Version 11g".into(),
            designer_version: "15.1.0.2850".into(),
            tables: tables
                .iter()
                .enumerate()
                .map(|(index, (name, columns))| PdmTable {
                    name: (*name).into(),
                    key: name.to_uppercase(),
                    kind: PdmKind::Table,
                    name_zh: Some(format!("{name}的中文名")),
                    comment: None,
                    module: None,
                    position: index as u32 + 1,
                    columns: columns
                        .iter()
                        .enumerate()
                        .map(|(at, column)| PdmColumn {
                            name: (*column).into(),
                            key: column.to_uppercase(),
                            name_zh: Some(format!("{column}的中文名")),
                            comment: None,
                            data_type: Some("VARCHAR2(10)".into()),
                            length: Some(10),
                            precision: None,
                            scale: None,
                            mandatory: None,
                            default_value: None,
                            is_pk: at == 0,
                            position: at as u32 + 1,
                        })
                        .collect(),
                })
                .collect(),
            stats: Default::default(),
        }
    }

    const THEIR_TABLES: &[(&str, &[&str])] = &[
        ("tuser", &["c_id", "c_name", "c_new"]),
        ("torder", &["c_no"]),
        ("tadded", &["c_a"]),
    ];
    const MY_TABLES: &[(&str, &[&str])] = &[("tuser", &["c_id", "c_name"]), ("torder", &["c_no"])];

    /// 两个数据目录：本机的和同事的。各有一个项目，项目 ID 相同，表不一样多。
    /// 返回的第二个路径是同事的数据文件
    fn two_dirs() -> (TempDir, TempDir, PathBuf, PathBuf) {
        let mine = TempDir::new("import-mine");
        let theirs = TempDir::new("import-theirs");
        let pdm = mine.path().join("演示.pdm");
        std::fs::write(&pdm, "<o:Model/>").unwrap();
        let my_project = project::create(mine.path(), &pdm, &model(MY_TABLES)).unwrap();
        let their_project = project::create(theirs.path(), &pdm, &model(THEIR_TABLES)).unwrap();
        let my_path = PathBuf::from(&my_project.path);
        let their_path = PathBuf::from(&their_project.path);
        // 两个项目是各建各的，项目 ID 不一样。当成同一个项目：把同事那个的 ID 改成本机的
        let conn = schema::open(&their_path, true).unwrap();
        schema::set_meta(&conn, &their_path, META_PROJECT_ID, Some(&my_project.id)).unwrap();
        drop(conn);
        (mine, theirs, my_path, their_path)
    }

    /// 写一条备注，作者是 `author`
    fn note(path: &Path, table: &str, column: &str, content: &str, author: &str) {
        let conn = schema::open(path, true).unwrap();
        project::set_note(&conn, path, table, column, content).unwrap();
        conn.execute(
            "UPDATE notes SET author = ?1 WHERE table_key = ?2 AND column_key = ?3",
            [author, table, column],
        )
        .unwrap();
    }

    fn note_of(path: &Path, table: &str, column: &str) -> Option<(String, String)> {
        let conn = schema::open(path, false).unwrap();
        conn.query_row(
            "SELECT content, author FROM notes WHERE table_key = ?1 AND column_key = ?2",
            [table, column],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .unwrap()
    }

    /// 装成连过库的样子：记下同步时间和绑的数据源，结构层里放上全部的表（库里和 pdm 一样全）
    fn set_synced(path: &Path, at: Option<&str>, source: Option<&str>) {
        let conn = schema::open(path, true).unwrap();
        schema::set_meta(&conn, path, META_SYNCED_AT, at).unwrap();
        schema::set_meta(&conn, path, "db_source_id", source).unwrap();
        schema::set_meta(&conn, path, META_DB_SCHEMA, at.map(|_| "TC")).unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO db_tables (name, key, kind, position)
             SELECT name, key, kind, position FROM pdm_tables",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO db_columns (table_key, key, name, data_type, char_length, position)
             SELECT table_key, key, name, data_type, length, position FROM pdm_columns",
            [],
        )
        .unwrap();
    }

    fn key(table: &str, column: &str) -> NoteKey {
        NoteKey {
            table_key: table.into(),
            column_key: column.into(),
        }
    }

    fn placed(notes: &[PlacedNote]) -> Vec<String> {
        notes
            .iter()
            .map(|n| format!("{}.{}：{}", n.table_name, n.column_name, n.note.content))
            .collect()
    }

    #[test]
    fn 本机没有这个项目就新增一个() {
        let (mine, _theirs, my_path, their_path) = two_dirs();
        // 把本机项目的 ID 改掉，两边就不再是同一个项目了
        let conn = schema::open(&my_path, true).unwrap();
        schema::set_meta(&conn, &my_path, META_PROJECT_ID, Some("另一个项目")).unwrap();
        drop(conn);
        let their_id = {
            let conn = schema::open(&their_path, false).unwrap();
            schema::meta(&conn, &their_path, META_PROJECT_ID)
                .unwrap()
                .unwrap()
        };
        note(&their_path, "TUSER", "C_ID", "同事写的", "同事");
        let library = Library::scan(mine.path());

        let plan = library.plan_import(&their_path).unwrap();
        assert!(plan.is_new);
        assert_eq!(plan.structure, Side::Theirs);
        // 本机已经有一个叫“演示”的项目，新来的加序号
        assert!(
            plan.project.path.ends_with("演示 2.sqlite"),
            "{}",
            plan.project.path
        );
        assert_eq!(plan.project.name, "演示 2");
        assert_eq!(plan.project.table_count, 3);

        let imported = library.import(&their_path, &[]).unwrap();
        assert!(imported.is_new);
        assert_eq!(imported.project.name, "演示 2");
        assert_eq!(imported.backup_file, "");
        let projects = Library::scan(mine.path()).projects;
        let names: Vec<&str> = projects.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["演示", "演示 2"]);
        // 新来的那个带着它原来的项目 ID、内容和备注
        let added = projects.iter().find(|p| p.name == "演示 2").unwrap();
        assert_eq!(added.id, their_id);
        assert_eq!(added.table_count, 3);
        assert_eq!(
            note_of(Path::new(&added.path), "TUSER", "C_ID").unwrap().0,
            "同事写的"
        );
        // 同事的文件还在原地，没被动过
        assert!(their_path.exists());
    }

    #[test]
    fn 对方写了本机没写的自动填入_本机的没被空值盖掉() {
        let (mine, _theirs, my_path, their_path) = two_dirs();
        note(&my_path, "TUSER", "", "本机写的表备注", "我");
        note(&my_path, "TUSER", "C_ID", "本机写的字段备注", "我");
        note(&my_path, "TORDER", "", "只有本机写了", "我");
        note(&my_path, "TORDER", "C_NO", "两边一样的", "我");
        note(&their_path, "TUSER", "C_ID", "同事写的字段备注", "同事");
        note(&their_path, "TUSER", "C_NAME", "同事补的字段备注", "同事");
        note(&their_path, "TADDED", "", "同事补的表备注", "同事");
        note(&their_path, "TORDER", "C_NO", "两边一样的", "同事");
        let library = Library::scan(mine.path());

        let plan = library.plan_import(&their_path).unwrap();
        assert!(!plan.is_new);
        assert_eq!(plan.structure, Side::Mine);
        assert!(plan.structure_why.contains("都没连过库"));
        assert_eq!(
            placed(&plan.fill),
            ["tadded.：同事补的表备注", "tuser.c_name：同事补的字段备注"]
        );
        assert_eq!((plan.kept, plan.same, plan.clashes.len()), (2, 1, 1));
        let clash = &plan.clashes[0];
        assert_eq!(
            (clash.table_name.as_str(), clash.column_name.as_str()),
            ("tuser", "c_id")
        );
        assert_eq!(clash.mine.author, "我");
        assert_eq!(clash.theirs.author, "同事");

        // 什么都不选：冲突的都保留本机的
        let my_file_before = std::fs::read(&my_path).unwrap();
        let their_file_before = std::fs::read(&their_path).unwrap();
        let imported = library.import(&their_path, &[]).unwrap();
        assert_eq!(
            (
                imported.filled,
                imported.kept,
                imported.same,
                imported.clashed,
                imported.took_theirs
            ),
            (2, 2, 1, 1, 0)
        );
        assert!(!imported.is_new);
        // 合并前备份了，备份的是合并以前的文件
        assert_eq!(
            std::fs::read(&imported.backup_file).unwrap(),
            my_file_before
        );
        // 本机的没被盖掉
        assert_eq!(
            note_of(&my_path, "TUSER", "C_ID").unwrap().0,
            "本机写的字段备注"
        );
        assert_eq!(note_of(&my_path, "TORDER", "").unwrap().0, "只有本机写了");
        assert_eq!(note_of(&my_path, "TORDER", "C_NO").unwrap().1, "我");
        // 对方的填进来了，作者也是对方的
        assert_eq!(
            note_of(&my_path, "TUSER", "C_NAME").unwrap(),
            ("同事补的字段备注".to_string(), "同事".to_string())
        );
        assert_eq!(note_of(&my_path, "TADDED", "").unwrap().0, "同事补的表备注");
        // 表结构还是本机的
        assert_eq!(imported.project.table_count, 2);
        // 同事的文件没被改
        assert_eq!(std::fs::read(&their_path).unwrap(), their_file_before);

        // 再导一次，这次冲突的那条用他的
        let again = library
            .import(&their_path, &[key("TUSER", "C_ID")])
            .unwrap();
        assert_eq!((again.filled, again.took_theirs), (0, 1));
        assert_eq!(
            note_of(&my_path, "TUSER", "C_ID").unwrap(),
            ("同事写的字段备注".to_string(), "同事".to_string())
        );
    }

    #[test]
    fn 两边都写过的逐条选_选完和选的一致() {
        let (mine, _theirs, my_path, their_path) = two_dirs();
        for (table, column) in [("TUSER", "C_ID"), ("TUSER", "C_NAME"), ("TORDER", "C_NO")] {
            note(
                &my_path,
                table,
                column,
                &format!("{table}.{column} 我的版本"),
                "我",
            );
            note(
                &their_path,
                table,
                column,
                &format!("{table}.{column} 他的版本"),
                "同事",
            );
        }
        let library = Library::scan(mine.path());
        let plan = library.plan_import(&their_path).unwrap();
        assert_eq!(plan.clashes.len(), 3);
        assert!((plan.fill.is_empty() && plan.kept == 0 && plan.same == 0));

        // 三条冲突：第一条和第三条用他的，第二条留我的。名单里再塞一条已经不冲突的，应该被忽略
        let library = Library::scan(mine.path());
        let imported = library
            .import(
                &their_path,
                &[
                    key("TUSER", "C_ID"),
                    key("TORDER", "C_NO"),
                    key("TADDED", ""),
                ],
            )
            .unwrap();
        assert_eq!((imported.clashed, imported.took_theirs), (3, 2));
        assert_eq!(
            note_of(&my_path, "TUSER", "C_ID").unwrap().0,
            "TUSER.C_ID 他的版本"
        );
        assert_eq!(
            note_of(&my_path, "TUSER", "C_NAME").unwrap().0,
            "TUSER.C_NAME 我的版本"
        );
        assert_eq!(
            note_of(&my_path, "TORDER", "C_NO").unwrap().0,
            "TORDER.C_NO 他的版本"
        );
        // 名单里那条不冲突的没被写进来
        assert_eq!(note_of(&my_path, "TADDED", ""), None);
    }

    #[test]
    fn 表结构取上次同步时间新的那份_数据源绑定留本机的() {
        // 他连过库，本机没连过：采用他的
        let (mine, _theirs, _my_path, their_path) = two_dirs();
        set_synced(
            &their_path,
            Some("2026-11-20T09:12:00+08:00"),
            Some("src-他的"),
        );
        let library = Library::scan(mine.path());
        let plan = library.plan_import(&their_path).unwrap();
        assert_eq!(plan.structure, Side::Theirs);
        assert!(
            plan.structure_why.contains("他连过库"),
            "{}",
            plan.structure_why
        );
        let imported = library.import(&their_path, &[]).unwrap();
        // 表和中文名整层换成了他的：三张表，tuser 三个字段
        assert_eq!(imported.project.table_count, 3);
        assert_eq!(imported.project.column_count, 5);
        assert_eq!(
            imported.project.synced_at.as_deref(),
            Some("2026-11-20T09:12:00+08:00")
        );
        assert_eq!(imported.project.db_schema.as_deref(), Some("TC"));
        // 数据源绑定是本机的事：本机没绑过，还是没绑
        assert_eq!(imported.project.db_source_id, None);

        // 本机连过库，他没连过：留本机的
        let (mine, _theirs, my_path, their_path) = two_dirs();
        set_synced(
            &my_path,
            Some("2026-11-21T09:12:00+08:00"),
            Some("src-我的"),
        );
        let library = Library::scan(mine.path());
        let plan = library.plan_import(&their_path).unwrap();
        assert_eq!(plan.structure, Side::Mine);
        assert!(plan.structure_why.contains("他没连过"));
        let imported = library.import(&their_path, &[]).unwrap();
        assert_eq!(imported.project.table_count, 2);
        assert_eq!(imported.project.db_source_id.as_deref(), Some("src-我的"));

        // 两边都连过库：他的新，采用他的结构，数据源的绑定还是本机的
        set_synced(
            &their_path,
            Some("2026-11-25T14:02:00+08:00"),
            Some("src-他的"),
        );
        let library = Library::scan(mine.path());
        let plan = library.plan_import(&their_path).unwrap();
        assert_eq!(plan.structure, Side::Theirs);
        assert!(
            plan.structure_why.contains("11-25 14:02"),
            "{}",
            plan.structure_why
        );
        let imported = library.import(&their_path, &[]).unwrap();
        assert_eq!(imported.project.table_count, 3);
        assert_eq!(
            imported.project.synced_at.as_deref(),
            Some("2026-11-25T14:02:00+08:00")
        );
        assert_eq!(imported.project.db_source_id.as_deref(), Some("src-我的"));

        // 本机的比他的新：留本机的
        let (mine, _theirs, my_path, their_path) = two_dirs();
        set_synced(
            &my_path,
            Some("2026-11-26T08:00:00+08:00"),
            Some("src-我的"),
        );
        set_synced(
            &their_path,
            Some("2026-11-25T14:02:00+08:00"),
            Some("src-他的"),
        );
        let library = Library::scan(mine.path());
        let plan = library.plan_import(&their_path).unwrap();
        assert_eq!(plan.structure, Side::Mine);
        assert!(plan.structure_why.contains("不比他的"));
    }

    #[test]
    fn 选了本机自己的文件就说清楚() {
        let (mine, _theirs, my_path, _their_path) = two_dirs();
        let library = Library::scan(mine.path());
        let error = library.plan_import(&my_path).unwrap_err().to_string();
        assert!(error.contains("本机自己的项目"), "{error}");
    }

    #[test]
    fn 不是数据文件的文件说清楚() {
        let (mine, _theirs, _my_path, _their_path) = two_dirs();
        let text = mine.path().join("说明.txt");
        std::fs::write(&text, "这不是数据文件").unwrap();
        let library = Library::scan(mine.path());
        let error = library.plan_import(&text).unwrap_err().to_string();
        assert!(error.contains("不是 PDM Reader 的数据文件"), "{error}");
    }
}
