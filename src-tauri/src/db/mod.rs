//! 连库读取数据字典。
//!
//! Oracle 用官方的 `oracledb` 驱动（不需要 Oracle 客户端，要求 19c 及以上），
//! MySQL 用 `mysql` 驱动。两种库各读各的视图，读成 [`crate::dictionary`] 里的统一结构，见设计方案 5.3。
//! 只用只读账号，只查数据字典，不查业务数据。只在用户自己点了按钮之后才连接。
//!
//! 这个模块只在 Windows 上编译，Mac 第一版不连库（设计方案 1、5.3）。

pub mod mysql;
pub mod oracle;

// 统一的结构放在平台无关的模块里，这里原样再导出一次，读库的代码用起来顺手
pub use crate::dictionary::{
    Column, DbError, Dictionary, SchemaCount, SchemaList, Step, Table, TableKind,
};

use std::collections::HashMap;
use std::time::Duration;

/// 建立连接的超时。
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 每次网络读写的超时。数据字典在大库上可能很慢，所以给得宽；等不及可以取消。
const CALL_TIMEOUT: Duration = Duration::from_secs(300);

/// 连接一个库要的地址和账号。密码不在这里：调用方从系统钥匙串取出来，连的时候再传进去。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    /// Oracle 是服务名，驱动不支持老的 SID 写法；MySQL 是登录时默认的库，可以留空
    pub service: String,
    pub user: String,
}

/// 连上之后能确认的身份信息，用来验证登录，也显示在界面上。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    /// 库的版本号，原样。例如 Oracle 的 `19.0.0.0.0`、MySQL 的 `5.7.44-log`
    pub version: String,
    /// 实际登录进去的账号
    pub user: String,
}

/// 读的过程中会调用：每一步开始时调一次（行数为 0），之后每读完一行调一次。
/// 返回 `false` 表示取消。
pub type OnProgress<'a> = &'a mut dyn FnMut(Step, usize) -> bool;

pub type Result<T> = std::result::Result<T, DbError>;

/// 同步范围不能为空，也不能有空的名字。
pub(crate) fn check_scope(schemas: &[String]) -> Result<()> {
    if schemas.is_empty() || schemas.iter().any(|s| s.trim().is_empty()) {
        return Err(DbError::Query("没有选择同步范围".into()));
    }
    Ok(())
}

/// 开始一步：报一次进度（行数为 0），同时给调用方一个取消的机会。
pub(crate) fn begin_step(on_progress: &mut OnProgress<'_>, step: Step) -> Result<()> {
    if on_progress(step, 0) {
        Ok(())
    } else {
        Err(DbError::Cancelled)
    }
}

/// Oracle 分四步、MySQL 分三步读，但把读到的行拼成数据字典的办法是一样的，放在这里共用。
#[derive(Default)]
pub(crate) struct Assembler {
    tables: Vec<Table>,
    /// 用户（或库）名 → 表名 → `tables` 的下标，都是原样的名字。
    /// 分两层是为了用 `&str` 查的时候不用临时拼出新的字符串
    index: HashMap<String, HashMap<String, usize>>,
}

impl Assembler {
    pub fn add_table(
        &mut self,
        schema: String,
        name: String,
        kind: TableKind,
        comment: Option<String>,
    ) {
        // 数据字典视图偶尔会给出重复的行，同一个用户下的同名表只留第一条。
        // 不同用户下的同名表在这里各自算一张表；写进数据文件时只能留一张，那是在 sync 里处理的
        if self.table_of(&schema, &name).is_some() {
            tracing::warn!(schema, table = %name, "数据字典里出现了重复的表，只留第一条");
            return;
        }
        let position = self.tables.len() as u32 + 1;
        self.index
            .entry(schema.clone())
            .or_default()
            .insert(name.clone(), self.tables.len());
        self.tables.push(Table {
            schema,
            name,
            kind,
            comment,
            position,
            columns: Vec::new(),
        });
    }

    /// 按用户（或库）和表名找表，找不到返回 `None`
    fn table_of(&self, schema: &str, name: &str) -> Option<usize> {
        self.index
            .get(schema)
            .and_then(|tables| tables.get(name))
            .copied()
    }

    pub fn add_column(&mut self, schema: &str, table: &str, column: Column) {
        match self.table_of(schema, table) {
            Some(i) => {
                let cols = &mut self.tables[i].columns;
                if cols.iter().any(|c| c.name == column.name) {
                    tracing::warn!(schema, table, column = %column.name, "数据字典里出现了重复的字段，只留第一条");
                    return;
                }
                cols.push(column);
            }
            None => {
                tracing::warn!(schema, table, column = %column.name, "字段所属的表不在表清单里，跳过")
            }
        }
    }

    /// `comment` 为 `None` 表示这个字段没有注释。真库上试过：一个用户下 3841 个字段，
    /// 有 1461 个的 COMMENTS 是空的，所以这里必须收得下空值
    pub fn set_column_comment(
        &mut self,
        schema: &str,
        table: &str,
        column: &str,
        comment: Option<String>,
    ) {
        let Some(comment) = comment else {
            return;
        };
        if let Some(i) = self.table_of(schema, table) {
            match self.tables[i].columns.iter_mut().find(|c| c.name == column) {
                Some(c) => c.comment = Some(comment),
                None => tracing::warn!(schema, table, column, "注释所属的字段没有读到，跳过"),
            }
        }
    }

    pub fn mark_pk(&mut self, schema: &str, table: &str, column: &str) {
        if let Some(i) = self.table_of(schema, table) {
            match self.tables[i].columns.iter_mut().find(|c| c.name == column) {
                Some(c) => c.is_pk = true,
                None => tracing::warn!(schema, table, column, "主键列所属的字段没有读到，跳过"),
            }
        }
    }

    /// 字段按库里的顺序排好，交出结果。
    pub fn finish(mut self) -> Dictionary {
        for table in &mut self.tables {
            table.columns.sort_by_key(|c| c.position);
        }
        Dictionary {
            tables: self.tables,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, position: u32) -> Column {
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
            position,
        }
    }

    #[test]
    fn 拼装_字段注释主键各归各位() {
        let mut asm = Assembler::default();
        asm.add_table(
            "TC".into(),
            "TUSER".into(),
            TableKind::Table,
            Some("用户".into()),
        );
        asm.add_column("TC", "TUSER", column("C_NAME", 2));
        asm.add_column("TC", "TUSER", column("C_ID", 1));
        asm.set_column_comment("TC", "TUSER", "C_NAME", Some("姓名".into()));
        // 没有注释的那一行是空值，不能把已有的注释冲掉
        asm.set_column_comment("TC", "TUSER", "C_NAME", None);
        asm.mark_pk("TC", "TUSER", "C_ID");

        let dict = asm.finish();
        assert_eq!(dict.tables.len(), 1);
        let t = &dict.tables[0];
        assert_eq!(t.position, 1);
        assert_eq!(t.comment.as_deref(), Some("用户"));
        // 乱序读进来的字段按库里的顺序排好
        let names: Vec<&str> = t.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["C_ID", "C_NAME"]);
        assert!(t.columns[0].is_pk);
        assert_eq!(t.columns[1].comment.as_deref(), Some("姓名"));
    }

    #[test]
    fn 拼装_找不到所属的表或字段就跳过() {
        let mut asm = Assembler::default();
        asm.add_table("TC".into(), "TUSER".into(), TableKind::Table, None);
        asm.add_column("TC", "T_NOPE", column("C_X", 1));
        asm.set_column_comment("TC", "TUSER", "C_NOPE", Some("无主注释".into()));
        asm.mark_pk("TC", "T_NOPE", "C_ID");
        // 同一个字段重复读到只留一条
        asm.add_column("TC", "TUSER", column("C_ID", 1));
        asm.add_column("TC", "TUSER", column("C_ID", 1));

        let dict = asm.finish();
        assert_eq!(dict.tables[0].columns.len(), 1);
        assert!(!dict.tables[0].columns[0].is_pk);
        assert_eq!(dict.tables[0].columns[0].comment, None);
    }

    #[test]
    fn 拼装_不同用户下的同名表各自分开() {
        let mut asm = Assembler::default();
        asm.add_table("TC".into(), "TLOG".into(), TableKind::Table, None);
        asm.add_table("TC_HIS".into(), "TLOG".into(), TableKind::Table, None);
        asm.add_column("TC_HIS", "TLOG", column("C_ID", 1));

        let dict = asm.finish();
        assert_eq!(dict.tables[0].schema, "TC");
        assert_eq!(dict.tables[0].columns.len(), 0);
        assert_eq!(dict.tables[1].schema, "TC_HIS");
        assert_eq!(dict.tables[1].columns.len(), 1);
        assert_eq!(dict.tables[1].position, 2);
    }

    #[test]
    fn 拼装_同一张表重复读到只留第一条() {
        let mut asm = Assembler::default();
        asm.add_table(
            "TC".into(),
            "TLOG".into(),
            TableKind::Table,
            Some("第一条".into()),
        );
        asm.add_table(
            "TC".into(),
            "TLOG".into(),
            TableKind::View,
            Some("第二条".into()),
        );
        asm.add_table("TC".into(), "TUSER".into(), TableKind::Table, None);

        let dict = asm.finish();
        assert_eq!(dict.tables.len(), 2);
        assert_eq!(dict.tables[0].kind, TableKind::Table);
        assert_eq!(dict.tables[0].comment.as_deref(), Some("第一条"));
        assert_eq!(dict.tables[1].position, 2);
    }

    #[test]
    fn 同步范围不能为空() {
        assert!(check_scope(&[]).is_err());
        assert!(check_scope(&["  ".into()]).is_err());
        assert!(check_scope(&["TC".into()]).is_ok());
    }
}
