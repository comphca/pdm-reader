//! “库中不存在”的清理（设计方案 5.5）。
//!
//! 库里没有的表和字段默认隐藏，pdm 层的信息和挂在上面的备注都还留着。确认不要了再清理：
//! 先列出来，确认以后备份数据文件，再删掉它们在 pdm 层的记录和备注。删掉后搜不到也导不出。

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::{Result, backup, sqlite};

/// 一个库里已经不存在的表。`key` 是匹配用的键，`name` 是原样的名字
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoneTable {
    pub key: String,
    pub name: String,
}

/// 一个库里已经不存在的字段，它所在的表还在
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoneColumn {
    pub table_key: String,
    pub table_name: String,
    pub key: String,
    pub name: String,
}

/// 要清理的东西
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoneObjects {
    pub tables: Vec<GoneTable>,
    pub columns: Vec<GoneColumn>,
}

/// 列出库里已经不存在的表和字段。
/// 给了 `table_key` 就只看这一张表：它自己已经不存在时只列这张表（它的字段跟着表走），
/// 否则列它下面已经不存在的字段。不给就是整个项目
pub fn list(conn: &Connection, path: &Path, table_key: Option<&str>) -> Result<GoneObjects> {
    let only = table_key.map(crate::pdm::match_key);
    let mut gone = GoneObjects::default();

    let mut statement = conn
        .prepare(
            "SELECT key, name FROM v_table
              WHERE gone AND (?1 IS NULL OR key = ?1)
              ORDER BY name COLLATE NOCASE",
        )
        .map_err(|e| sqlite(path, e))?;
    let mut rows = statement
        .query([only.as_deref()])
        .map_err(|e| sqlite(path, e))?;
    while let Some(row) = rows.next().map_err(|e| sqlite(path, e))? {
        gone.tables.push(GoneTable {
            key: row.get(0).map_err(|e| sqlite(path, e))?,
            name: row.get(1).map_err(|e| sqlite(path, e))?,
        });
    }
    drop(rows);
    drop(statement);

    // 表本身已经不存在的，它的字段跟着表走，不单独列
    let mut statement = conn
        .prepare(
            "SELECT c.table_key, t.name, c.key, c.name
               FROM v_column c
               JOIN v_table t ON t.key = c.table_key
              WHERE c.gone AND NOT t.gone AND (?1 IS NULL OR c.table_key = ?1)
              ORDER BY t.name COLLATE NOCASE, c.position",
        )
        .map_err(|e| sqlite(path, e))?;
    let mut rows = statement
        .query([only.as_deref()])
        .map_err(|e| sqlite(path, e))?;
    while let Some(row) = rows.next().map_err(|e| sqlite(path, e))? {
        let text = |at: usize| -> Result<String> { row.get(at).map_err(|e| sqlite(path, e)) };
        gone.columns.push(GoneColumn {
            table_key: text(0)?,
            table_name: text(1)?,
            key: text(2)?,
            name: text(3)?,
        });
    }
    Ok(gone)
}

/// 清理的结果
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cleaned {
    pub tables: usize,
    pub columns: usize,
    /// 清理前的备份放在哪里。什么都没删时是空串
    pub backup_file: String,
}

/// 清理。先备份，再在一个事务里删。
/// 只删现在确实“库中不存在”的：从列出来到点确认之间要是又同步过，有的可能已经回来了，那些不删
pub fn cleanup(
    conn: &mut Connection,
    path: &Path,
    data_dir: &Path,
    targets: &GoneObjects,
) -> Result<Cleaned> {
    let current = list(conn, path, None)?;
    let tables: Vec<&GoneTable> = targets
        .tables
        .iter()
        .filter(|target| current.tables.contains(target))
        .collect();
    let columns: Vec<&GoneColumn> = targets
        .columns
        .iter()
        .filter(|target| current.columns.contains(target))
        .collect();
    if tables.is_empty() && columns.is_empty() {
        return Ok(Cleaned {
            tables: 0,
            columns: 0,
            backup_file: String::new(),
        });
    }
    let backup_file: PathBuf = backup::before_write(data_dir, path)?;

    let tx = conn.transaction().map_err(|e| sqlite(path, e))?;
    for table in &tables {
        // 表级和字段级的备注一起删：字段级的备注也是以这张表的键开头的
        tx.execute("DELETE FROM notes WHERE table_key = ?1", [&table.key])
            .map_err(|e| sqlite(path, e))?;
        tx.execute("DELETE FROM sync_marks WHERE table_key = ?1", [&table.key])
            .map_err(|e| sqlite(path, e))?;
        tx.execute("DELETE FROM pdm_columns WHERE table_key = ?1", [&table.key])
            .map_err(|e| sqlite(path, e))?;
        tx.execute("DELETE FROM pdm_tables WHERE key = ?1", [&table.key])
            .map_err(|e| sqlite(path, e))?;
    }
    for column in &columns {
        tx.execute(
            "DELETE FROM notes WHERE table_key = ?1 AND column_key = ?2",
            [&column.table_key, &column.key],
        )
        .map_err(|e| sqlite(path, e))?;
        tx.execute(
            "DELETE FROM pdm_columns WHERE table_key = ?1 AND key = ?2",
            [&column.table_key, &column.key],
        )
        .map_err(|e| sqlite(path, e))?;
    }
    tx.commit().map_err(|e| sqlite(path, e))?;
    tracing::info!(
        project = %path.display(),
        tables = tables.len(),
        columns = columns.len(),
        "清理了库里已经不存在的表和字段"
    );
    Ok(Cleaned {
        tables: tables.len(),
        columns: columns.len(),
        backup_file: backup_file.display().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dictionary::{Column, DbError, Dictionary, Step, Table, TableKind};
    use crate::pdm::{PdmColumn, PdmKind, PdmModel, PdmTable};
    use crate::storage::project::{self, set_note};
    use crate::storage::schema;
    use crate::sync::{self, CompareItem, Reader, SourceInfo};
    use crate::test_support::TempDir;

    /// 读库的办法：直接交出造好的字典
    struct Given(Dictionary);

    impl Reader for Given {
        fn read(
            &mut self,
            _: &mut dyn FnMut(Step, usize) -> bool,
        ) -> std::result::Result<Dictionary, DbError> {
            Ok(self.0.clone())
        }
    }

    fn column(name: &str) -> Column {
        Column {
            name: name.into(),
            data_type: "VARCHAR2".into(),
            char_length: Some(10),
            byte_length: Some(10),
            numeric_precision: None,
            numeric_scale: None,
            nullable: true,
            default_value: None,
            is_pk: false,
            comment: None,
            position: 1,
        }
    }

    fn table(name: &str, columns: Vec<Column>) -> Table {
        Table {
            schema: "TC".into(),
            name: name.into(),
            kind: TableKind::Table,
            comment: None,
            position: 1,
            columns,
        }
    }

    /// 往这个项目里同步一次
    fn sync(dir: &Path, project: &project::Project, tables: Vec<Table>) {
        let path = Path::new(&project.path);
        let mut conn = schema::open(path, true).unwrap();
        let mut reader = Given(Dictionary { tables });
        let source = SourceInfo {
            id: "src-1".into(),
            name: "测试库".into(),
            kind: "oracle".into(),
            server: "ORCL".into(),
        };
        let schemas = vec!["TC".to_string()];
        sync::run(
            &mut reader,
            &|| false,
            sync::READ_TIMEOUT,
            &mut |_| {},
            |dictionary| {
                sync::apply(
                    &mut conn,
                    path,
                    dir,
                    dictionary,
                    &source,
                    &schemas,
                    &[CompareItem::Length],
                )
            },
        )
        .unwrap();
    }

    /// pdm 里有 TDROP、TUSER（C_ID、C_OLD）。同步一次以后：库里没有 TDROP，TUSER 少了 C_OLD，
    /// 多了一张 pdm 里没有的 TADDED。另外有三张凑数的表，这样下次少一张也不会触发安全阀
    fn synced() -> (TempDir, project::Project) {
        let dir = TempDir::new("cleanup");
        let pdm_path = dir.path().join("演示.pdm");
        std::fs::write(&pdm_path, "<o:Model/>").unwrap();
        let pdm_column = |name: &str| PdmColumn {
            name: name.into(),
            key: name.into(),
            name_zh: None,
            comment: None,
            data_type: Some("VARCHAR2(10)".into()),
            length: Some(10),
            precision: None,
            scale: None,
            mandatory: None,
            default_value: None,
            is_pk: false,
            position: 1,
        };
        let pdm_table = |name: &str, columns: Vec<PdmColumn>| PdmTable {
            name: name.into(),
            key: name.into(),
            kind: PdmKind::Table,
            name_zh: None,
            comment: None,
            module: None,
            position: 1,
            columns,
        };
        let model = PdmModel {
            name: "演示".into(),
            code: "Demo".into(),
            target: "ORACLE Version 11g".into(),
            designer_version: "15.1.0.2850".into(),
            tables: vec![
                pdm_table("TDROP", vec![pdm_column("C_X")]),
                pdm_table("TUSER", vec![pdm_column("C_ID"), pdm_column("C_OLD")]),
            ],
            stats: Default::default(),
        };
        let project = project::create(dir.path(), &pdm_path, &model).unwrap();
        sync(
            dir.path(),
            &project,
            vec![
                table("TUSER", vec![column("C_ID")]),
                table("TADDED", vec![column("C_A")]),
                table("TFILL1", vec![column("C_A")]),
                table("TFILL2", vec![column("C_A")]),
                table("TFILL3", vec![column("C_A")]),
            ],
        );
        (dir, project)
    }

    /// 凑数的三张表
    fn fillers() -> Vec<Table> {
        (1..=3)
            .map(|index| table(&format!("TFILL{index}"), vec![column("C_A")]))
            .collect()
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn 列出库中不存在的表和字段() {
        let (_dir, project) = synced();
        let conn = schema::open(Path::new(&project.path), false).unwrap();
        let path = Path::new(&project.path);

        let all = list(&conn, path, None).unwrap();
        assert_eq!(
            all,
            GoneObjects {
                tables: vec![GoneTable {
                    key: "TDROP".into(),
                    name: "TDROP".into()
                }],
                columns: vec![GoneColumn {
                    table_key: "TUSER".into(),
                    table_name: "TUSER".into(),
                    key: "C_OLD".into(),
                    name: "C_OLD".into()
                }]
            }
        );
        // 只看 TUSER：只有它的字段
        let user = list(&conn, path, Some("tuser")).unwrap();
        assert!(user.tables.is_empty());
        assert_eq!(user.columns.len(), 1);
        // 只看 TDROP：它自己已经不存在，字段跟着表走
        let dropped = list(&conn, path, Some("TDROP")).unwrap();
        assert_eq!(dropped.tables.len(), 1);
        assert!(dropped.columns.is_empty());
        // 库里有的表什么都没有
        assert_eq!(
            list(&conn, path, Some("TNOPE")).unwrap(),
            GoneObjects::default()
        );
    }

    #[test]
    fn 清理删掉pdm层的记录和备注_别的都不动() {
        let (dir, project) = synced();
        let path = Path::new(&project.path);
        let mut conn = schema::open(path, true).unwrap();
        // 挂在要清理的东西上的备注，和不该被删的备注
        set_note(&conn, path, "TDROP", "", "要跟着表删掉的").unwrap();
        set_note(&conn, path, "TUSER", "C_OLD", "要跟着字段删掉的").unwrap();
        set_note(&conn, path, "TUSER", "", "表的备注要留着").unwrap();
        set_note(&conn, path, "TUSER", "C_ID", "别的字段的备注要留着").unwrap();

        let targets = list(&conn, path, None).unwrap();
        let cleaned = cleanup(&mut conn, path, dir.path(), &targets).unwrap();
        assert_eq!((cleaned.tables, cleaned.columns), (1, 1));
        // 清理前备了份
        assert!(Path::new(&cleaned.backup_file).exists());

        // pdm 层里没有它们了，结构层和别的 pdm 记录都还在
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM pdm_tables"), 1);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM pdm_columns"), 1);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM db_tables"), 5);
        assert_eq!(
            count(&conn, "SELECT COUNT(*) FROM v_table WHERE key = 'TDROP'"),
            0
        );
        assert_eq!(
            count(&conn, "SELECT COUNT(*) FROM v_column WHERE key = 'C_OLD'"),
            0
        );
        // 该留的备注都留着
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM notes"), 2);
        assert_eq!(list(&conn, path, None).unwrap(), GoneObjects::default());

        // 再清理一次：已经没有可清理的了，不备份也不报错
        let again = cleanup(&mut conn, path, dir.path(), &targets).unwrap();
        assert_eq!(
            again,
            Cleaned {
                tables: 0,
                columns: 0,
                backup_file: String::new()
            }
        );
    }

    #[test]
    fn 只剩备注的表也算库中不存在() {
        let (dir, project) = synced();
        let path = Path::new(&project.path);
        let conn = schema::open(path, true).unwrap();
        // 给库里新加的、pdm 里没有的表写一条备注
        set_note(&conn, path, "TADDED", "", "库里后加的表").unwrap();
        drop(conn);

        // 下一次同步 TADDED 也没了：pdm 层和结构层里都没有它，只剩备注
        let mut tables = fillers();
        tables.push(table("TUSER", vec![column("C_ID")]));
        sync(dir.path(), &project, tables);

        let conn = schema::open(path, false).unwrap();
        let gone = list(&conn, path, None).unwrap();
        let names: Vec<&str> = gone.tables.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["TADDED", "TDROP"]);
        // 备注的第一行当成它的中文名显示
        let name_zh: Option<String> = conn
            .query_row(
                "SELECT name_zh FROM v_table WHERE key = 'TADDED'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(name_zh.as_deref(), Some("库里后加的表"));

        // 清理它，备注也一起删掉
        let mut conn = schema::open(path, true).unwrap();
        let tadded = GoneObjects {
            tables: vec![GoneTable {
                key: "TADDED".into(),
                name: "TADDED".into(),
            }],
            columns: Vec::new(),
        };
        cleanup(&mut conn, path, dir.path(), &tadded).unwrap();
        assert_eq!(
            count(
                &conn,
                "SELECT COUNT(*) FROM notes WHERE table_key = 'TADDED'"
            ),
            0
        );
        assert_eq!(
            count(&conn, "SELECT COUNT(*) FROM v_table WHERE key = 'TADDED'"),
            0
        );
    }
}
