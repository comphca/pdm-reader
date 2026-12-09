//! 从数据库读到的一份数据字典：所选范围里的全部表、视图和字段。
//!
//! Oracle 和 MySQL 各读各的视图（在 `db` 里），都读成这里的统一结构，再交给 `sync` 比对和写入。
//! 读的步骤和读的时候会出的错也放在这里。结构放在这个单独的模块里，
//! 是因为 `db` 只在 Windows 上编译，而同步的整个过程要在 Mac 上也能测。

use serde::Serialize;
use thiserror::Error;

/// 表还是视图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    Table,
    View,
}

/// 从库里读到的一张表或视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    /// 表属于哪个用户（Oracle）或哪个库（MySQL），原样
    pub schema: String,
    /// 原样保存的表名或视图名
    pub name: String,
    pub kind: TableKind,
    /// 库里的注释
    pub comment: Option<String>,
    /// 读到的顺序，从 1 开始
    pub position: u32,
    /// 按字段在库里的顺序排好
    pub columns: Vec<Column>,
}

/// 从库里读到的一个字段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    /// 原样保存的字段名
    pub name: String,
    /// 库里的类型名，原样。Oracle 如 `VARCHAR2`，MySQL 如 `varchar`
    pub data_type: String,
    /// 字符类型的长度。Oracle 按字符定义的取 CHAR_LENGTH，按字节定义的取 DATA_LENGTH
    pub char_length: Option<i64>,
    /// 字节长度。MySQL 的 information_schema 不给字节长度，留空
    pub byte_length: Option<i64>,
    pub numeric_precision: Option<i64>,
    pub numeric_scale: Option<i64>,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub is_pk: bool,
    /// 库里的注释
    pub comment: Option<String>,
    /// 库里的字段顺序，从 1 开始
    pub position: u32,
}

/// 一次读到的数据字典：所选范围里的全部表、视图和字段。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dictionary {
    pub tables: Vec<Table>,
}

/// 同步范围里可以勾选的一项：Oracle 是一个用户，MySQL 是一个库。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchemaCount {
    pub name: String,
    pub table_count: u64,
}

/// 可以勾选的同步范围。`counts_complete` 为 false 表示表数没有数出来，每个的 `table_count` 都是 0
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaList {
    pub schemas: Vec<SchemaCount>,
    pub counts_complete: bool,
}

/// 读数据字典的步骤。界面上的进度按它显示每一步读了多少。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    /// 表和视图
    Tables,
    /// 字段
    Columns,
    /// 字段注释。只有 Oracle 要单独读一步，MySQL 的字段注释跟字段在一起
    ColumnComments,
    /// 主键
    PrimaryKeys,
}

#[derive(Debug, Error)]
pub enum DbError {
    /// 连不上：地址或端口不通、服务名不对、账号或密码错、没有登录权限
    #[error("连不上数据库：{0}")]
    Connect(String),
    /// 查询出错、超时，或者账号没有读数据字典的权限
    #[error("读取数据字典出错：{0}")]
    Query(String),
    /// 用户取消了
    #[error("已取消")]
    Cancelled,
}

pub type DbResult<T> = std::result::Result<T, DbError>;
