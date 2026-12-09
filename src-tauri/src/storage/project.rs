//! 项目：清单、从 pdm 新建项目、手工备注。

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde::Serialize;

use super::{PROJECT_EXT, Result, StorageError, backup, io, schema, sqlite};
use crate::pdm::{PdmKind, PdmModel};

/// meta 里的属性名
pub const META_PROJECT_ID: &str = "project_id";
pub const META_NAME: &str = "name";
pub const META_SOURCE_FILE: &str = "source_file";
pub const META_SOURCE_FILE_MTIME: &str = "source_file_mtime";
pub const META_TARGET: &str = "pdm_target";
pub const META_DESIGNER_VERSION: &str = "pdm_designer_version";
pub const META_SYNCED_AT: &str = "db_synced_at";
pub const META_DB_SOURCE: &str = "db_source_id";
pub const META_DB_SCHEMA: &str = "db_schema";
// 下面三项是上次连的库的样子，原样记在数据文件里。数据源以后改了名或者被删掉，界面上还能说清上次连的是哪个库
pub const META_DB_SOURCE_NAME: &str = "db_source_name";
pub const META_DB_KIND: &str = "db_kind";
pub const META_DB_SERVER: &str = "db_server";

/// 项目清单里的一项：左边列表上要显示的东西
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    /// 数据文件在哪
    pub path: String,
    /// 新建项目时读的 pdm 文件名
    pub source_file: Option<String>,
    /// pdm 文件的修改时间
    pub source_file_mtime: Option<String>,
    /// pdm 文件头里记的目标库，例如 `ORACLE Version 11g`
    pub target: String,
    /// 上次连库同步的时间。没连过库是 `None`
    pub synced_at: Option<String>,
    /// 上次连的数据源的 ID，对应 settings.json 里数据源的 `id`。没连过库是 `None`
    pub db_source_id: Option<String>,
    /// 上次同步的范围（勾了哪些用户或库）
    pub db_schema: Option<String>,
    /// 上次连的数据源的名字
    pub db_source_name: Option<String>,
    /// 上次连的是哪种库：`oracle` 或 `mysql`
    pub db_kind: Option<String>,
    /// 上次连的 Oracle 服务名或 MySQL 的库名
    pub db_server: Option<String>,
    /// 库里已经不存在的表数。清单上的“显示库中不存在”按钮靠它决定出不出现
    pub gone_table_count: u64,
    pub table_count: u64,
    pub view_count: u64,
    /// 不算库里已经不存在的字段
    pub column_count: u64,
    /// 模块（pdm 里的物理图）和各自的表数
    pub modules: Vec<Module>,
    /// 不在任何模块里的表数
    pub unassigned_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Module {
    pub name: String,
    pub table_count: u64,
}

/// 一条手工备注
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub content: String,
    pub author: String,
    /// 带时区的 ISO 时间
    pub updated_at: String,
}

/// 读一个数据文件，整理成清单里的一项
pub fn load(path: &Path) -> Result<Project> {
    let conn = schema::open(path, false)?;
    let meta = |key: &str| schema::meta(&conn, path, key);
    let Some(id) = meta(META_PROJECT_ID)? else {
        return Err(StorageError::NotAProject(path.display().to_string()));
    };
    // 表数、视图数、字段数、模块一次查出来：表扫一遍，字段整体数一遍再按表归堆。
    // 启动时每个项目都要这么读一遍，查的次数越少越好
    let mut statement = conn
        .prepare_cached(&format!(
            "SELECT t.gone, t.kind, t.module, COALESCE(f.field_count, 0)
               FROM v_table t
               LEFT JOIN ({}) f ON f.table_key = t.key
              ORDER BY t.module COLLATE NOCASE",
            super::query::FIELD_COUNTS
        ))
        .map_err(|e| sqlite(path, e))?;
    let mut rows = statement.query([]).map_err(|e| sqlite(path, e))?;
    let (
        mut table_count,
        mut view_count,
        mut column_count,
        mut unassigned_count,
        mut gone_table_count,
    ) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut modules: Vec<Module> = Vec::new();
    while let Some(row) = rows.next().map_err(|e| sqlite(path, e))? {
        // 库里已经不存在的表只数个数，不进各项统计
        if row.get::<_, bool>(0).map_err(|e| sqlite(path, e))? {
            gone_table_count += 1;
            continue;
        }
        let fields = row.get::<_, i64>(3).map_err(|e| sqlite(path, e))? as u64;
        if row.get::<_, String>(1).map_err(|e| sqlite(path, e))? == "view" {
            view_count += 1;
        } else {
            table_count += 1;
        }
        column_count += fields;
        match row
            .get::<_, Option<String>>(2)
            .map_err(|e| sqlite(path, e))?
        {
            Some(name) => match modules.last_mut() {
                // 已经按名字排过了，同一个模块的表挨在一起
                Some(last) if last.name == name => last.table_count += 1,
                _ => modules.push(Module {
                    name,
                    table_count: 1,
                }),
            },
            None => unassigned_count += 1,
        }
    }

    Ok(Project {
        id,
        name: meta(META_NAME)?.unwrap_or_default(),
        path: path.display().to_string(),
        source_file: meta(META_SOURCE_FILE)?,
        source_file_mtime: meta(META_SOURCE_FILE_MTIME)?,
        target: meta(META_TARGET)?.unwrap_or_default(),
        synced_at: meta(META_SYNCED_AT)?,
        db_source_id: meta(META_DB_SOURCE)?,
        db_schema: meta(META_DB_SCHEMA)?,
        db_source_name: meta(META_DB_SOURCE_NAME)?,
        db_kind: meta(META_DB_KIND)?,
        db_server: meta(META_DB_SERVER)?,
        gone_table_count,
        table_count,
        view_count,
        column_count,
        modules,
        unassigned_count,
    })
}

/// 是不是数据文件。旧版的 .pdmreader 也算
pub fn is_project_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| super::is_project_ext(&ext.to_string_lossy()))
}

/// 列出数据目录里所有的项目。打不开的文件跳过并记日志，不让一个坏文件挡住整个程序
pub fn scan(data_dir: &Path) -> Vec<Project> {
    let Ok(entries) = std::fs::read_dir(data_dir) else {
        return Vec::new();
    };
    let mut projects = Vec::new();
    for path in entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_project_file(path))
    {
        match load(&path) {
            Ok(project) => projects.push(project),
            Err(e) => tracing::warn!(file = %path.display(), "数据文件读不了，先跳过：{e}"),
        }
    }
    projects.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.path.cmp(&b.path))
    });
    projects
}

/// 项目名默认取 pdm 的文件名
fn project_name(pdm_path: &Path) -> String {
    pdm_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("未命名项目")
        .to_string()
}

/// 数据文件的路径。已经有同名的了就加序号：`直销 3.8 2.sqlite`、`直销 3.8 3.sqlite`
pub(super) fn free_path(data_dir: &Path, name: &str) -> PathBuf {
    (1..10_000)
        .map(|index| {
            let name = if index == 1 {
                name.to_string()
            } else {
                format!("{name} {index}")
            };
            data_dir.join(format!("{name}.{PROJECT_EXT}"))
        })
        .find(|path| !path.exists())
        .expect("序号总会用完")
}

/// pdm 文件的修改时间
fn file_mtime(path: &Path) -> Option<String> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let time: chrono::DateTime<chrono::Local> = modified.into();
    Some(time.format("%Y-%m-%d %H:%M").to_string())
}

/// 当前登录系统的用户名，记在备注上
fn current_user() -> String {
    // Windows 是 USERNAME，Mac 和 Linux 是 USER
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "不知道是谁".to_string())
}

/// 现在的时间，带时区
pub(crate) fn now() -> String {
    chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
}

/// 用一个 pdm 新建项目（设计方案 5.1）。项目名默认取 pdm 的文件名，重名时加序号。
/// pdm 层只在这时写这一次。
pub fn create(data_dir: &Path, pdm_path: &Path, model: &PdmModel) -> Result<Project> {
    std::fs::create_dir_all(data_dir).map_err(|e| io(data_dir, e))?;
    let path = free_path(data_dir, &project_name(pdm_path));
    let id = uuid::Uuid::new_v4().to_string();
    let name = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_string();
    let source_file = pdm_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string();

    let mut conn = schema::create(&path)?;
    let tx = conn.transaction().map_err(|e| sqlite(&path, e))?;
    for (key, value) in [
        (META_PROJECT_ID, Some(id.as_str())),
        (META_NAME, Some(name.as_str())),
        (META_SOURCE_FILE, Some(source_file.as_str())),
        (META_SOURCE_FILE_MTIME, file_mtime(pdm_path).as_deref()),
        (META_TARGET, Some(model.target.as_str())),
        (META_DESIGNER_VERSION, Some(model.designer_version.as_str())),
    ] {
        schema::set_meta(&tx, &path, key, value)?;
    }
    write_pdm(&tx, &path, model)?;
    tx.commit().map_err(|e| sqlite(&path, e))?;
    drop(conn);

    let project = load(&path)?;
    tracing::info!(
        file = %path.display(),
        tables = project.table_count,
        views = project.view_count,
        columns = project.column_count,
        "新建了项目"
    );
    Ok(project)
}

/// 删除一个项目（2026-11-28 用户要求）：数据文件和它在 backup 里的备份一起处理。
/// `delete` 决定怎么删：正式版放进回收站（`trash` 这个库，Windows 和 Mac 都有），
/// 测试里直接删文件，免得把测试数据塞进系统的回收站。返回跟着一起处理的备份份数
pub fn remove(data_dir: &Path, project: &Project) -> Result<usize> {
    remove_with(data_dir, project, |path| {
        trash::delete(path).map_err(|e| io(path, std::io::Error::other(e.to_string())))
    })
}

pub(crate) fn remove_with(
    data_dir: &Path,
    project: &Project,
    mut delete: impl FnMut(&Path) -> Result<()>,
) -> Result<usize> {
    let path = Path::new(&project.path);
    // 先删数据文件：它删失败了（比如正被别的程序开着），备份原封不动。
    // 文件已经不在的（删过一次，或被别的程序删了）不算错，接着清备份
    if path.exists() {
        delete(path)?;
    }
    let mut removed = 0;
    for backup in backup::files_for(data_dir, path) {
        delete(&backup)?;
        removed += 1;
    }
    tracing::info!(
        project = %project.name,
        file = %path.display(),
        backups = removed,
        "删除了项目"
    );
    Ok(removed)
}

/// 项目名会直接当数据文件的文件名，先查一遍能不能用。返回去掉首尾空白以后的名字
pub fn check_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(StorageError::ProjectName("项目名不能为空".to_string()));
    }
    let forbidden: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|'];
    if let Some(c) = name.chars().find(|c| forbidden.contains(c)) {
        return Err(StorageError::ProjectName(format!(
            "项目名“{name}”里有文件名不能用的字符 {c}，换一个名字"
        )));
    }
    // Windows 会把文件名末尾的句点和空格悄悄去掉，名字和文件就对不上了
    if name.ends_with('.') {
        return Err(StorageError::ProjectName(format!(
            "项目名“{name}”不能以句点结尾，换一个名字"
        )));
    }
    if name.chars().count() > 80 {
        return Err(StorageError::ProjectName(
            "项目名太长了，最多 80 个字".to_string(),
        ));
    }
    Ok(name.to_string())
}

/// 不读 pdm，直接建一个空项目，表结构随后从数据库同步进来。
/// 设计方案里新建项目都是先读 pdm，这条是后来加的：手头没有 pdm、只想看库里结构的时候用。
/// 项目名重名时加序号，和从 pdm 新建一样
pub fn create_empty(data_dir: &Path, name: &str) -> Result<Project> {
    let name = check_name(name)?;
    std::fs::create_dir_all(data_dir).map_err(|e| io(data_dir, e))?;
    let path = free_path(data_dir, &name);
    let id = uuid::Uuid::new_v4().to_string();
    let name = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_string();
    let mut conn = schema::create(&path)?;
    let tx = conn.transaction().map_err(|e| sqlite(&path, e))?;
    schema::set_meta(&tx, &path, META_PROJECT_ID, Some(id.as_str()))?;
    schema::set_meta(&tx, &path, META_NAME, Some(name.as_str()))?;
    tx.commit().map_err(|e| sqlite(&path, e))?;
    drop(conn);
    tracing::info!(file = %path.display(), "新建了一个空项目，表结构将从数据库同步进来");
    load(&path)
}

/// 把解析出来的 pdm 写进 pdm 层
fn write_pdm(conn: &Connection, path: &Path, model: &PdmModel) -> Result<()> {
    let mut tables = conn
        .prepare("INSERT INTO pdm_tables (name, key, kind, name_zh, comment, module, position) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")
        .map_err(|e| sqlite(path, e))?;
    let mut columns = conn
        .prepare(
            "INSERT INTO pdm_columns (table_key, key, name, name_zh, comment, data_type, length, precision, scale,
                                      mandatory, default_value, is_pk, position)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        )
        .map_err(|e| sqlite(path, e))?;
    for table in &model.tables {
        tables
            .execute(rusqlite::params![
                table.name,
                table.key,
                kind(table.kind),
                table.name_zh,
                table.comment,
                table.module,
                table.position
            ])
            .map_err(|e| sqlite(path, e))?;
        for column in &table.columns {
            columns
                .execute(rusqlite::params![
                    table.key,
                    column.key,
                    column.name,
                    column.name_zh,
                    column.comment,
                    column.data_type,
                    column.length,
                    column.precision,
                    column.scale,
                    column.mandatory.map(|mandatory| mandatory as i64),
                    column.default_value,
                    column.is_pk as i64,
                    column.position
                ])
                .map_err(|e| sqlite(path, e))?;
        }
    }
    Ok(())
}

fn kind(kind: PdmKind) -> &'static str {
    match kind {
        PdmKind::Table => "table",
        PdmKind::View => "view",
    }
}

/// 写一条手工备注。内容是空的就删掉这条备注（设计方案 5.4）。
/// `column_key` 为空字符串表示表级备注。
pub fn set_note(
    conn: &Connection,
    path: &Path,
    table_key: &str,
    column_key: &str,
    content: &str,
) -> Result<Option<Note>> {
    let content = content.trim();
    if content.is_empty() {
        conn.execute(
            "DELETE FROM notes WHERE table_key = ?1 AND column_key = ?2",
            [table_key, column_key],
        )
        .map_err(|e| sqlite(path, e))?;
        return Ok(None);
    }
    let note = Note {
        content: content.to_string(),
        author: current_user(),
        updated_at: now(),
    };
    conn.execute(
        "INSERT INTO notes (table_key, column_key, content, author, updated_at, origin)
         VALUES (?1, ?2, ?3, ?4, ?5, 'manual')
         ON CONFLICT(table_key, column_key)
         DO UPDATE SET content = excluded.content, author = excluded.author, updated_at = excluded.updated_at",
        rusqlite::params![table_key, column_key, note.content, note.author, note.updated_at],
    )
    .map_err(|e| sqlite(path, e))?;
    Ok(Some(note))
}

/// 从查询结果的一行里读出备注。没有内容的那几列都是空的
pub(crate) fn note_of(
    row: &rusqlite::Row<'_>,
    content: usize,
    author: usize,
    updated_at: usize,
) -> rusqlite::Result<Option<Note>> {
    let content: Option<String> = row.get(content)?;
    let Some(content) = content else {
        return Ok(None);
    };
    Ok(Some(Note {
        content,
        author: row.get(author)?,
        updated_at: row.get(updated_at)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdm::{PdmColumn, PdmTable};
    use crate::test_support::TempDir;

    fn model() -> PdmModel {
        PdmModel {
            name: "演示".into(),
            code: "Demo".into(),
            target: "ORACLE Version 11g".into(),
            designer_version: "15.1.0.2850".into(),
            tables: vec![
                PdmTable {
                    name: "tuser".into(),
                    key: "TUSER".into(),
                    kind: PdmKind::Table,
                    name_zh: Some("用户".into()),
                    comment: Some("用户表".into()),
                    module: Some("sale".into()),
                    position: 1,
                    columns: vec![
                        PdmColumn {
                            name: "C_ID".into(),
                            key: "C_ID".into(),
                            name_zh: Some("编号".into()),
                            comment: None,
                            data_type: Some("NUMBER(10)".into()),
                            length: Some(10),
                            precision: Some(10),
                            scale: None,
                            mandatory: Some(true),
                            default_value: None,
                            is_pk: true,
                            position: 1,
                        },
                        PdmColumn {
                            name: "en_amt".into(),
                            key: "EN_AMT".into(),
                            name_zh: None,
                            comment: Some("金额".into()),
                            data_type: Some("NUMBER(16,2)".into()),
                            length: Some(16),
                            precision: Some(16),
                            scale: Some(2),
                            mandatory: None,
                            default_value: Some("'0'".into()),
                            is_pk: false,
                            position: 2,
                        },
                    ],
                },
                PdmTable {
                    name: "VUSER".into(),
                    key: "VUSER".into(),
                    kind: PdmKind::View,
                    name_zh: None,
                    comment: None,
                    module: None,
                    position: 2,
                    columns: Vec::new(),
                },
            ],
            stats: Default::default(),
        }
    }

    #[test]
    fn 新建项目并把pdm层写进去() {
        let dir = TempDir::new("project");
        let pdm = dir.path().join("演示.pdm");
        std::fs::write(&pdm, "<o:Model/>").unwrap();
        let project = create(dir.path(), &pdm, &model()).unwrap();

        // 项目名取 pdm 的文件名
        assert_eq!(project.name, "演示");
        assert!(project.path.ends_with("演示.sqlite"));
        assert_eq!(project.source_file.as_deref(), Some("演示.pdm"));
        assert!(project.source_file_mtime.is_some());
        assert_eq!(project.target, "ORACLE Version 11g");
        assert_eq!(project.synced_at, None);
        assert_eq!(project.table_count, 1);
        assert_eq!(project.view_count, 1);
        assert_eq!(project.column_count, 2);
        assert_eq!(
            project.modules,
            [Module {
                name: "sale".into(),
                table_count: 1
            }]
        );
        assert_eq!(project.unassigned_count, 1);
        assert!(!project.id.is_empty());

        // 表名原样保存，键是大写的
        let conn = schema::open(Path::new(&project.path), false).unwrap();
        let mut statement = conn
            .prepare("SELECT name, key, data_type FROM v_column ORDER BY position")
            .unwrap();
        let mut stored = Vec::new();
        let mut rows = statement.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            stored.push((
                row.get::<_, String>(0).unwrap(),
                row.get::<_, String>(1).unwrap(),
                row.get::<_, String>(2).unwrap(),
            ));
        }
        assert_eq!(
            stored,
            [
                (
                    "C_ID".to_string(),
                    "C_ID".to_string(),
                    "NUMBER(10)".to_string()
                ),
                (
                    "en_amt".to_string(),
                    "EN_AMT".to_string(),
                    "NUMBER(16,2)".to_string()
                )
            ]
        );
    }

    #[test]
    fn 重名时加序号() {
        let dir = TempDir::new("project-seq");
        let pdm = dir.path().join("演示.pdm");
        std::fs::write(&pdm, "<o:Model/>").unwrap();
        let first = create(dir.path(), &pdm, &model()).unwrap();
        let second = create(dir.path(), &pdm, &model()).unwrap();
        let third = create(dir.path(), &pdm, &model()).unwrap();
        assert_eq!(first.name, "演示");
        assert_eq!(second.name, "演示 2");
        assert_eq!(third.name, "演示 3");
        // 是三个各自独立的项目
        assert_ne!(first.id, second.id);
        assert_eq!(scan(dir.path()).len(), 3);
    }

    #[test]
    fn 扫描时跳过打不开的文件并按名字排序() {
        let dir = TempDir::new("project-scan");
        for name in ["乙.pdm", "甲.pdm"] {
            let pdm = dir.path().join(name);
            std::fs::write(&pdm, "<o:Model/>").unwrap();
            create(dir.path(), &pdm, &model()).unwrap();
        }
        std::fs::write(dir.path().join("坏文件.pdmreader"), "不是数据文件").unwrap();
        std::fs::write(dir.path().join("说明.txt"), "不是数据文件").unwrap();
        let projects = scan(dir.path());
        let names: Vec<&str> = projects.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["乙", "甲"]);
    }

    #[test]
    fn 手工备注写了改了再删掉() {
        let dir = TempDir::new("project-note");
        let pdm = dir.path().join("演示.pdm");
        std::fs::write(&pdm, "<o:Model/>").unwrap();
        let project = create(dir.path(), &pdm, &model()).unwrap();
        let path = Path::new(&project.path);
        let conn = schema::open(path, true).unwrap();

        let note = set_note(&conn, path, "TUSER", "", "  系统参数的定义 \n")
            .unwrap()
            .unwrap();
        assert_eq!(note.content, "系统参数的定义");
        assert!(!note.author.is_empty());
        assert!(
            note.updated_at.contains('T')
                && (note.updated_at.contains('+') || note.updated_at.contains('-'))
        );
        // 改了以后还是一条
        let note = set_note(&conn, path, "TUSER", "", "改过的")
            .unwrap()
            .unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM notes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
        assert_eq!(note.content, "改过的");
        // 内容清空就是删除
        assert_eq!(set_note(&conn, path, "TUSER", "", "   ").unwrap(), None);
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM notes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
        // 字段级和表级的键不一样，互不影响
        set_note(&conn, path, "TUSER", "EN_AMT", "金额的含义").unwrap();
        set_note(&conn, path, "TUSER", "", "表的说明").unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM notes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn 删除项目_数据文件和备份一起() {
        let dir = TempDir::new("project-remove");
        let pdm = dir.path().join("演示.pdm");
        std::fs::write(&pdm, "<o:Model/>").unwrap();
        let project = create(dir.path(), &pdm, &model()).unwrap();
        let path = Path::new(&project.path);
        // 写一条备注、做两份备份
        let conn = schema::open(path, true).unwrap();
        set_note(&conn, path, "TUSER", "", "备注").unwrap();
        drop(conn);
        backup::before_write(dir.path(), path).unwrap();
        backup::before_write(dir.path(), path).unwrap();
        assert_eq!(backup::files_for(dir.path(), path).len(), 2);

        // 测试里直接删文件（正式版走回收站）：数据文件和两份备份一起没了
        let removed = remove_with(dir.path(), &project, |p| {
            std::fs::remove_file(p).map_err(|e| io(p, e))
        })
        .unwrap();
        assert_eq!(removed, 2);
        assert!(!path.exists());
        assert_eq!(backup::files_for(dir.path(), path).len(), 0);
        assert_eq!(scan(dir.path()).len(), 0);

        // 再删一次：什么都不剩，也不报错
        let again = remove_with(dir.path(), &project, |p| {
            std::fs::remove_file(p).map_err(|e| io(p, e))
        })
        .unwrap();
        assert_eq!(again, 0);
    }

    #[test]
    fn 不读pdm直接建空项目() {
        let dir = TempDir::new("project-empty");
        let project = create_empty(dir.path(), "  UPS ").unwrap();
        // 名字去掉首尾空白，其它的和从 pdm 新建的项目一样
        assert_eq!(project.name, "UPS");
        assert!(project.path.ends_with("UPS.sqlite"));
        assert_eq!((project.table_count, project.column_count), (0, 0));
        assert_eq!((project.synced_at, project.source_file), (None, None));
        assert_eq!(scan(dir.path()).len(), 1);

        // 重名时加序号，两个项目各自独立
        let second = create_empty(dir.path(), "UPS").unwrap();
        assert_eq!(second.name, "UPS 2");
        assert_ne!(second.id, project.id);

        // 名字不对的说清楚哪里不对，也不会留下文件
        let bad = |name: &str| create_empty(dir.path(), name).unwrap_err().to_string();
        assert!(bad("  ").contains("不能为空"));
        assert!(bad("a/b").contains("文件名不能用"));
        assert!(bad("a:b").contains("文件名不能用"));
        assert!(bad("UPS.").contains("句点"));
        assert_eq!(scan(dir.path()).len(), 2);
    }

    #[test]
    fn 没有项目id的文件不算是项目() {
        let dir = TempDir::new("project-noid");
        let path = dir.path().join("空的.pdmreader");
        schema::create(&path).unwrap();
        assert!(matches!(load(&path), Err(StorageError::NotAProject(_))));
    }
}
