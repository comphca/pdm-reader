//! MySQL：用 `mysql` 驱动读数据字典，纯 Rust 实现，不需要装客户端。
//!
//! 表、视图、字段、注释和主键都在 `information_schema` 里。它只列出这个账号有权限的表，
//! 所以只读账号要对目标的库有 `SELECT` 权限，否则读出来是空的。

use std::collections::HashMap;

use mysql::{Conn, DriverError, OptsBuilder, Params, Row, Value, prelude::Queryable};

use super::{
    Assembler, CALL_TIMEOUT, CONNECT_TIMEOUT, Column, DbError, Dictionary, Endpoint, OnProgress,
    Result, SchemaCount, SchemaList, ServerInfo, Step, TableKind, begin_step, check_scope,
};

/// 连上去确认一下：能登录、库是什么版本。连库同步的弹窗里点“连接”时用。
pub fn server_info(endpoint: &Endpoint, password: &str) -> Result<ServerInfo> {
    let mut conn = connect(endpoint, password)?;
    // VERSION() 带着发行版的后缀（比如 -log），比握手时拿到的三个数字更全
    let sql = "SELECT VERSION() AS VERSION_NAME, USER() AS LOGIN_USER";
    let row = conn
        .query_first::<Row, _>(sql)
        .map_err(query_err)?
        .ok_or_else(|| DbError::Query("查询版本信息没有返回结果".into()))?;
    let version = req_text(&row, "VERSION_NAME")?;
    let user = req_text(&row, "LOGIN_USER")?;
    Ok(ServerInfo { version, user })
}

/// 列出所有的库和各自的表数，用来选同步范围。没有表的库也会列出来，表数是 0。
pub fn list_schemas(endpoint: &Endpoint, password: &str) -> Result<SchemaList> {
    let mut conn = connect(endpoint, password)?;

    // 分两次查：TABLES 只列出这个账号有权限的库，SCHEMATA 才是全部的库。没查到表数的记 0
    let mut counts: HashMap<String, i64> = HashMap::new();
    let sql = "SELECT TABLE_SCHEMA, COUNT(*) AS TABLE_COUNT FROM information_schema.TABLES GROUP BY TABLE_SCHEMA";
    for row in conn.query_iter(sql).map_err(query_err)? {
        let row = row.map_err(query_err)?;
        let name = req_text(&row, "TABLE_SCHEMA")?;
        let count = req_int(&row, "TABLE_COUNT")?;
        counts.insert(name, count);
    }

    let sql = "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA ORDER BY SCHEMA_NAME";
    let mut out = Vec::new();
    for row in conn.query_iter(sql).map_err(query_err)? {
        let row = row.map_err(query_err)?;
        let name = req_text(&row, "SCHEMA_NAME")?;
        let table_count = counts.remove(&name).unwrap_or(0);
        out.push(SchemaCount {
            name,
            table_count: table_count as u64,
        });
    }
    // information_schema 查起来很快，列库的时候顺手就数完了
    Ok(SchemaList {
        schemas: out,
        counts_complete: true,
    })
}

/// 每个库各有几张表。MySQL 在列库的时候就数过了，这里把同样的数再给一遍
pub fn count_tables(endpoint: &Endpoint, password: &str) -> Result<Vec<SchemaCount>> {
    Ok(list_schemas(endpoint, password)?.schemas)
}

/// 读出所选库下的数据字典：表、视图、字段、注释和主键。
///
/// 取消之后直接返回，连接也跟着断开，不要再拿这个连接做别的事。
pub fn read_dictionary(
    endpoint: &Endpoint,
    password: &str,
    schemas: &[String],
    mut on_progress: OnProgress<'_>,
) -> Result<Dictionary> {
    check_scope(schemas)?;
    let mut conn = connect(endpoint, password)?;
    let scope = Scope::new(schemas);
    let mut asm = Assembler::default();

    // 1. 表、视图和表注释
    let sql = format!(
        "SELECT TABLE_SCHEMA, TABLE_NAME, TABLE_TYPE, TABLE_COMMENT
           FROM information_schema.TABLES
          WHERE TABLE_SCHEMA IN ({})
          ORDER BY TABLE_SCHEMA, TABLE_NAME",
        scope.in_list
    );
    read(
        &mut conn,
        &sql,
        scope.params(),
        Step::Tables,
        &mut on_progress,
        |row| {
            let schema = req_text(row, "TABLE_SCHEMA")?;
            let name = req_text(row, "TABLE_NAME")?;
            let kind = table_kind(&req_text(row, "TABLE_TYPE")?);
            let comment = text(row, "TABLE_COMMENT")?;
            asm.add_table(schema, name, kind, comment);
            Ok(())
        },
    )?;

    // 2. 字段和字段注释
    let sql = format!(
        "SELECT TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME, ORDINAL_POSITION, DATA_TYPE,
                CHARACTER_MAXIMUM_LENGTH, NUMERIC_PRECISION, NUMERIC_SCALE,
                IS_NULLABLE, COLUMN_DEFAULT, COLUMN_COMMENT
           FROM information_schema.COLUMNS
          WHERE TABLE_SCHEMA IN ({})
          ORDER BY TABLE_SCHEMA, TABLE_NAME, ORDINAL_POSITION",
        scope.in_list
    );
    read(
        &mut conn,
        &sql,
        scope.params(),
        Step::Columns,
        &mut on_progress,
        |row| {
            let schema = req_text(row, "TABLE_SCHEMA")?;
            let table = req_text(row, "TABLE_NAME")?;
            let ordinal = req_int(row, "ORDINAL_POSITION")?;
            let position = u32::try_from(ordinal).map_err(|_| {
                DbError::Query(format!(
                    "{schema}.{table} 的字段顺序 ORDINAL_POSITION 是 {ordinal}，不是正整数"
                ))
            })?;
            asm.add_column(
                &schema,
                &table,
                Column {
                    name: req_text(row, "COLUMN_NAME")?,
                    data_type: req_text(row, "DATA_TYPE")?,
                    char_length: integer(row, "CHARACTER_MAXIMUM_LENGTH")?,
                    // information_schema 不给字节长度，留空
                    byte_length: None,
                    numeric_precision: integer(row, "NUMERIC_PRECISION")?,
                    numeric_scale: integer(row, "NUMERIC_SCALE")?,
                    nullable: req_text(row, "IS_NULLABLE")? == "YES",
                    default_value: text(row, "COLUMN_DEFAULT")?,
                    is_pk: false,
                    comment: text(row, "COLUMN_COMMENT")?,
                    position,
                },
            );
            Ok(())
        },
    )?;

    // 3. 主键。每个主键列一行
    let sql = format!(
        "SELECT TABLE_SCHEMA, TABLE_NAME, COLUMN_NAME
           FROM information_schema.KEY_COLUMN_USAGE
          WHERE TABLE_SCHEMA IN ({}) AND CONSTRAINT_NAME = 'PRIMARY'",
        scope.in_list
    );
    read(
        &mut conn,
        &sql,
        scope.params(),
        Step::PrimaryKeys,
        &mut on_progress,
        |row| {
            let schema = req_text(row, "TABLE_SCHEMA")?;
            let table = req_text(row, "TABLE_NAME")?;
            let column = req_text(row, "COLUMN_NAME")?;
            asm.mark_pk(&schema, &table, &column);
            Ok(())
        },
    )?;

    Ok(asm.finish())
}

fn table_kind(table_type: &str) -> TableKind {
    match table_type {
        "BASE TABLE" => TableKind::Table,
        "VIEW" | "SYSTEM VIEW" => TableKind::View,
        // 系统库里的表类型写成别的，不丢，按表处理
        other => {
            tracing::warn!(table_type = other, "不认识的表类型，按表处理");
            TableKind::Table
        }
    }
}

/// 同步范围在 SQL 里的样子：`IN (...)` 里的占位符和绑定值。库名一律走绑定变量，不拼进 SQL。
struct Scope {
    in_list: String,
    schemas: Vec<String>,
}

impl Scope {
    fn new(schemas: &[String]) -> Self {
        Scope {
            in_list: vec!["?"; schemas.len()].join(", "),
            schemas: schemas.to_vec(),
        }
    }

    fn params(&self) -> Params {
        Params::Positional(
            self.schemas
                .iter()
                .map(|s| Value::from(s.as_str()))
                .collect(),
        )
    }
}

/// 执行一步的查询，逐行交给 `handle`。
fn read<F>(
    conn: &mut Conn,
    sql: &str,
    params: Params,
    step: Step,
    on_progress: &mut OnProgress<'_>,
    mut handle: F,
) -> Result<()>
where
    F: FnMut(&Row) -> Result<()>,
{
    // 执行到第一批结果回来之前是最慢的一段，所以先报一次进度，也给取消一个机会
    begin_step(on_progress, step)?;
    let mut result = conn.exec_iter(sql, params).map_err(query_err)?;
    let mut rows = 0usize;
    loop {
        // 驱动没有中断正在执行的查询的接口，取消只能在两行之间生效
        if !on_progress(step, rows) {
            // 结果集被丢弃时，驱动会把剩下的行全部读完才罢休，取消时等不起。
            // 所以不清理它，直接扔掉，连接也不再用了，断开了事
            std::mem::forget(result);
            return Err(DbError::Cancelled);
        }
        match result.next() {
            Some(Ok(row)) => handle(&row)?,
            Some(Err(e)) => return Err(query_err(e)),
            None => return Ok(()),
        }
        rows += 1;
    }
}

/// 按列名取一个值。列找不到算读取出错；列在而值取不到，按空值处理。
fn cell<'r>(row: &'r Row, name: &str) -> Result<&'r Value> {
    let found = row
        .columns_ref()
        .iter()
        .position(|c| c.name_str().eq_ignore_ascii_case(name));
    match found {
        Some(index) => Ok(row.as_ref(index).unwrap_or(&Value::NULL)),
        None => Err(DbError::Query(format!("结果里没有 {name} 这一列"))),
    }
}

fn text_of(value: &Value) -> Option<String> {
    match value {
        Value::NULL => None,
        // 库里的文字都会转成 utf8mb4 再传过来。万一遇到非法的字节序列，用替换字符顶上，不让整次读取失败
        Value::Bytes(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        // 驱动自带的 String 转换遇到数字会 panic，所以数字自己转
        Value::Int(v) => Some(v.to_string()),
        Value::UInt(v) => Some(v.to_string()),
        Value::Float(v) => Some(v.to_string()),
        Value::Double(v) => Some(v.to_string()),
        // 这里读的都是文字和数字列，不会遇到日期和时间
        _ => None,
    }
}

fn int_of(value: &Value) -> Option<i64> {
    match value {
        Value::NULL => None,
        Value::Int(v) => Some(*v),
        Value::UInt(v) => i64::try_from(*v).ok(),
        Value::Bytes(bytes) => Some(String::from_utf8_lossy(bytes).trim().parse().ok()?),
        _ => None,
    }
}

/// 文字列，可以有空值
fn text(row: &Row, name: &str) -> Result<Option<String>> {
    Ok(text_of(cell(row, name)?))
}

/// 整数列，可以有空值
fn integer(row: &Row, name: &str) -> Result<Option<i64>> {
    Ok(int_of(cell(row, name)?))
}

/// 文字列，按理不会是空的。空了说明库和预期的不一样，按读取出错处理
fn req_text(row: &Row, name: &str) -> Result<String> {
    text(row, name)?
        .ok_or_else(|| DbError::Query(format!("{name} 是空的，和预期的 information_schema 不一样")))
}

/// 整数列，按理不会是空的
fn req_int(row: &Row, name: &str) -> Result<i64> {
    integer(row, name)?
        .ok_or_else(|| DbError::Query(format!("{name} 是空的，和预期的 information_schema 不一样")))
}

fn connect(endpoint: &Endpoint, password: &str) -> Result<Conn> {
    let has_db = !endpoint.service.is_empty();
    let opts = OptsBuilder::new()
        .ip_or_hostname(Some(endpoint.host.clone()))
        .tcp_port(endpoint.port)
        .user(Some(endpoint.user.clone()))
        .pass(Some(password.to_string()))
        .db_name(has_db.then(|| endpoint.service.clone()))
        .tcp_connect_timeout(Some(CONNECT_TIMEOUT))
        .read_timeout(Some(CALL_TIMEOUT))
        .write_timeout(Some(CALL_TIMEOUT));
    Conn::new(opts).map_err(connect_err)
}

fn connect_err(e: mysql::Error) -> DbError {
    DbError::Connect(describe(&e))
}

fn query_err(e: mysql::Error) -> DbError {
    DbError::Query(describe(&e))
}

/// 常见的几种错误补一句原因，省得对着错误码去查
fn describe(e: &mysql::Error) -> String {
    match e {
        mysql::Error::MySqlError(err) => {
            let hint = match err.code {
                1044 => "账号没有权限访问这个库",
                1045 => "用户名或密码不对",
                1049 => "没有这个库，检查填的库名",
                1142 => "账号没有读这个库的权限",
                _ => return err.to_string(),
            };
            format!("{err}（{hint}）")
        }
        mysql::Error::DriverError(DriverError::ConnectTimeout) => {
            format!(
                "等了 {} 秒还连不上，检查主机、端口和防火墙",
                CONNECT_TIMEOUT.as_secs()
            )
        }
        mysql::Error::DriverError(DriverError::CouldNotConnect(_)) => {
            format!("{e}（连不上这个地址和端口，检查主机、端口和防火墙）")
        }
        mysql::Error::DriverError(DriverError::Timeout) => {
            format!("等了 {} 秒数据库还没有返回", CALL_TIMEOUT.as_secs())
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 同步范围生成占位符和绑定值() {
        let scope = Scope::new(&["liquidate".to_string(), "liquidate_his".to_string()]);
        assert_eq!(scope.in_list, "?, ?");
        assert_eq!(scope.schemas, ["liquidate", "liquidate_his"]);
    }

    #[test]
    fn 表和视图各归各类() {
        assert_eq!(table_kind("BASE TABLE"), TableKind::Table);
        assert_eq!(table_kind("VIEW"), TableKind::View);
        // 不认识的类型不丢，按表处理
        assert_eq!(table_kind("SYSTEM BASE TABLE"), TableKind::Table);
    }

    #[test]
    fn 取值_空值文字和整数() {
        assert_eq!(text_of(&Value::NULL), None);
        assert_eq!(
            text_of(&Value::Bytes("表注释".as_bytes().to_vec())).as_deref(),
            Some("表注释")
        );
        assert_eq!(text_of(&Value::Int(7)).as_deref(), Some("7"));
        // 非法的字节序列不报错，用替换字符顶上
        assert_eq!(
            text_of(&Value::Bytes(vec![0xff, b'a'])).as_deref(),
            Some("\u{fffd}a")
        );

        assert_eq!(int_of(&Value::NULL), None);
        assert_eq!(int_of(&Value::Int(-1)), Some(-1));
        assert_eq!(int_of(&Value::UInt(3)), Some(3));
        assert_eq!(int_of(&Value::Bytes(b" 12 ".to_vec())), Some(12));
        assert_eq!(int_of(&Value::Bytes(b"x".to_vec())), None);
    }
}
