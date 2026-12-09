//! 开发和验证用的假库。只在调试版里编译。
//!
//! 不连任何数据库，读出来的是造好的数据字典，用来在没有真实只读账号的时候
//! 把“连库同步”的整条路（命令、后台线程、进度事件、取消、写入）在真实的程序里走一遍。
//! 数据源的类型填 `fake` 就用它。这个类型名写死在 `cmds::sync` 的 `is_fake` 里，
//! 因为那边在发布版里引用不到这个模块。发布版里数据源的检查不认这个类型，所以假库进不了正式版。

use std::thread::sleep;
use std::time::Duration;

use crate::dictionary::{Column, DbError, Dictionary, SchemaCount, Step, Table, TableKind};
use crate::sync::Reader;

/// 勾了 SLOW 的话每读一行歇多久，这样来得及点“取消”
const PAUSE: Duration = Duration::from_millis(20);

/// 假库里可以勾的范围：FAST 很快读完；SLOW 有 200 张表，读得慢；ONE 只有一张表，用来试安全阀；
/// EMPTY 一张表都没有
pub fn schemas() -> Vec<SchemaCount> {
    let mut schemas: Vec<SchemaCount> = [("FAST", 4), ("SLOW", 200), ("ONE", 1), ("EMPTY", 0)]
        .into_iter()
        .map(|(name, table_count)| SchemaCount {
            name: name.into(),
            table_count,
        })
        .collect();
    // 再加一批没有表的用户，凑够十几个，界面上才会出现筛选框，好拿它试筛选
    schemas.extend((1..=14).map(|index| SchemaCount {
        name: format!("DUMMY{index:02}"),
        table_count: 0,
    }));
    schemas
}

fn column(
    name: &str,
    data_type: &str,
    char_length: Option<i64>,
    precision: Option<i64>,
    scale: Option<i64>,
    position: u32,
) -> Column {
    Column {
        name: name.into(),
        data_type: data_type.into(),
        char_length,
        byte_length: char_length,
        numeric_precision: precision,
        numeric_scale: scale,
        nullable: position != 1,
        default_value: None,
        is_pk: position == 1,
        comment: None,
        position,
    }
}

fn table(schema: &str, name: &str, comment: Option<&str>, columns: Vec<Column>) -> Table {
    Table {
        schema: schema.into(),
        name: name.into(),
        kind: TableKind::Table,
        comment: comment.map(str::to_string),
        position: 0,
        columns,
    }
}

/// FAST 和 ONE 里的表。TUSER、TORDER 的名字故意和 pdm 里常见的一样，好看出“和 pdm 层比”的结果
fn small_tables() -> Vec<Table> {
    vec![
        table(
            "FAST",
            "TUSER",
            Some("用户"),
            vec![
                column("C_ID", "NUMBER", None, Some(10), Some(0), 1),
                column("C_NAME", "VARCHAR2", Some(32), None, None, 2),
                column("C_NEW", "VARCHAR2", Some(10), None, None, 3),
            ],
        ),
        table(
            "FAST",
            "TORDER",
            None,
            vec![column("C_NO", "VARCHAR2", Some(20), None, None, 1)],
        ),
        table(
            "FAST",
            "TADDED",
            Some("库里后加的表"),
            vec![column("C_A", "VARCHAR2", Some(5), None, None, 1)],
        ),
        // TradeCenter1.pdm 里有这张表，是三个字段。这里少给一个，好看出“表还在、字段库中不存在”
        table(
            "FAST",
            "TC_TUSERGROUP",
            None,
            vec![
                column("L_GROUP_ID", "NUMBER", None, Some(10), Some(0), 1),
                column("L_USER_ID", "NUMBER", None, Some(10), Some(0), 2),
            ],
        ),
        table(
            "ONE",
            "TONLY",
            None,
            vec![column("C_ID", "NUMBER", None, Some(10), Some(0), 1)],
        ),
    ]
}

/// 读出勾选的范围里的数据字典。像真驱动一样每读一行报一次进度、问一次“还读不读”
pub fn read(
    schemas: &[String],
    progress: &mut dyn FnMut(Step, usize) -> bool,
) -> Result<Dictionary, DbError> {
    let has = |name: &str| schemas.iter().any(|schema| schema == name);
    let mut tables = small_tables()
        .into_iter()
        .filter(|table| has(&table.schema))
        .collect::<Vec<_>>();
    if has("SLOW") {
        for index in 1..=200 {
            tables.push(table(
                "SLOW",
                &format!("SLOW{index:03}"),
                None,
                vec![
                    column("C_ID", "NUMBER", None, Some(10), Some(0), 1),
                    column("C_A", "VARCHAR2", Some(10), None, None, 2),
                    column("C_B", "VARCHAR2", Some(50), None, None, 3),
                    column("C_C", "DATE", None, None, None, 4),
                    column("C_D", "NUMBER", None, Some(14), Some(2), 5),
                ],
            ));
        }
        // 勾了 SLOW 的这一次，TUSER 的 C_NAME 比上一次长了。这样同步完能看到“变更”的角标
        if let Some(name) = tables
            .iter_mut()
            .find(|table| table.name == "TUSER")
            .and_then(|table| {
                table
                    .columns
                    .iter_mut()
                    .find(|column| column.name == "C_NAME")
            })
        {
            name.char_length = Some(64);
        }
    }
    let slow = has("SLOW");
    let columns: Vec<usize> = tables.iter().map(|table| table.columns.len()).collect();
    let mut report = |step: Step, rows: usize| -> Result<(), DbError> {
        if !progress(step, rows) {
            return Err(DbError::Cancelled);
        }
        // 勾了 SLOW 的话，读表和读字段这两步每一行都歇一会儿，好来得及点“取消”
        if slow && rows > 0 && matches!(step, Step::Tables | Step::Columns) {
            sleep(PAUSE);
        }
        Ok(())
    };
    for rows in 0..=tables.len() {
        report(Step::Tables, rows)?;
    }
    let total: usize = columns.iter().sum();
    for rows in 0..=total {
        report(Step::Columns, rows)?;
    }
    for rows in 0..=total {
        report(Step::ColumnComments, rows)?;
    }
    let keys: usize = tables.len();
    for rows in 0..=keys {
        report(Step::PrimaryKeys, rows)?;
    }
    Ok(Dictionary { tables })
}

/// 交给 `sync::run` 用的读法
pub struct FakeReader {
    pub schemas: Vec<String>,
}

impl Reader for FakeReader {
    fn read(
        &mut self,
        progress: &mut dyn FnMut(Step, usize) -> bool,
    ) -> Result<Dictionary, DbError> {
        read(&self.schemas, progress)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scopes(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn 快的范围读出四张表() {
        let dictionary = read(&scopes(&["FAST"]), &mut |_, _| true).unwrap();
        assert_eq!(dictionary.tables.len(), 4);
        let names: Vec<&str> = dictionary.tables.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["TUSER", "TORDER", "TADDED", "TC_TUSERGROUP"]);
        assert_eq!(dictionary.tables[0].columns.len(), 3);
        assert!(dictionary.tables[0].columns[0].is_pk);
        assert_eq!(dictionary.tables[0].columns[1].char_length, Some(32));
    }

    #[test]
    fn 勾了慢的范围时字段变长() {
        let dictionary = read(&scopes(&["FAST", "SLOW"]), &mut |_, _| true).unwrap();
        assert_eq!(dictionary.tables.len(), 204);
        let name = &dictionary.tables[0].columns[1];
        assert_eq!((name.name.as_str(), name.char_length), ("C_NAME", Some(64)));
    }

    #[test]
    fn 慢的范围读到一半可以停下() {
        let mut asked = 0;
        let result = read(&scopes(&["FAST", "SLOW"]), &mut |step, rows| {
            asked += 1;
            !(step == Step::Tables && rows >= 5)
        });
        assert!(matches!(result, Err(DbError::Cancelled)));
        assert!(asked >= 6);
        // 勾了 EMPTY 什么表都没有
        assert!(
            read(&scopes(&["EMPTY"]), &mut |_, _| true)
                .unwrap()
                .tables
                .is_empty()
        );
    }
}
