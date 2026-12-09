//! Oracle 19c：用官方的 `oracledb` 驱动读数据字典，不需要装 Oracle 客户端。
//!
//! 读的都是 `DBA_` 开头的视图，所以只读账号除了 `CREATE SESSION` 还要有 `SELECT_CATALOG_ROLE`。
//! 回收站里的对象（`BIN$` 开头）和索引组织表的溢出表（`SYS_IOT_OVER_` 开头）不算业务表，不读。
//! 第一版不读索引。

use oracledb::{Connection, ErrorKind, ToDbValue};

use super::{
    Assembler, CALL_TIMEOUT, CONNECT_TIMEOUT, Column, DbError, Dictionary, Endpoint, OnProgress,
    Result, SchemaCount, SchemaList, ServerInfo, Step, TableKind, begin_step, check_scope,
};

/// 连上去确认一下：能登录、库是什么版本。连库同步的弹窗里点“连接”时用。
pub fn server_info(endpoint: &Endpoint, password: &str) -> Result<ServerInfo> {
    let conn = connect(endpoint, password)?;
    // 版本号是登录时带回来的，不用另外查
    let version = conn.version().map_err(query_err)?.to_string();
    let row = conn
        .query_row("SELECT USER FROM DUAL", &[])
        .map_err(query_err)?;
    let user: String = row.get(0).map_err(query_err)?;
    Ok(ServerInfo { version, user })
}

/// 列出库里所有的用户，用来选同步范围。只查 `DBA_USERS`，很快。
///
/// 表数不在这里数：那要把整个库的对象表扫一遍，一个有近百万个对象的库，缓存热的时候三秒，
/// 冷的时候实测要三分钟。所以连接先回来，表数由 [`count_tables`] 另外去数。
/// 这里的 `counts_complete` 一直是 false，每个用户的表数都是 0
pub fn list_schemas(endpoint: &Endpoint, password: &str) -> Result<SchemaList> {
    let conn = connect(endpoint, password)?;
    let sql = "SELECT USERNAME FROM DBA_USERS ORDER BY USERNAME";
    let mut out = Vec::new();
    for row in conn.query(sql, &[]).map_err(query_err)? {
        let row = row.map_err(query_err)?;
        let name: String = row.get(0).map_err(query_err)?;
        out.push(SchemaCount {
            name,
            table_count: 0,
        });
    }
    Ok(SchemaList {
        schemas: out,
        counts_complete: false,
    })
}

/// 每个用户各有几张表（和同步时会读到的数一致，回收站里的不算）。慢，不要让用户干等这一步
pub fn count_tables(endpoint: &Endpoint, password: &str) -> Result<Vec<SchemaCount>> {
    let conn = connect(endpoint, password)?;
    // 分两次查，不用外连接：数据字典视图一旦参与连接，执行计划容易变差
    let sql = format!(
        "SELECT OWNER, COUNT(*) FROM DBA_TAB_COMMENTS WHERE {} GROUP BY OWNER",
        not_junk("TABLE_NAME")
    );
    let mut out = Vec::new();
    for row in conn.query(&sql, &[]).map_err(query_err)? {
        let row = row.map_err(query_err)?;
        let name: String = row.get(0).map_err(query_err)?;
        let count: i64 = row.get(1).map_err(query_err)?;
        out.push(SchemaCount {
            name,
            table_count: count.max(0) as u64,
        });
    }
    Ok(out)
}

/// 读出所选用户下的数据字典：表、视图、字段、注释和主键。
///
/// 取消之后直接返回，连接也跟着断开，不要再拿这个连接做别的事。
pub fn read_dictionary(
    endpoint: &Endpoint,
    password: &str,
    schemas: &[String],
    mut on_progress: OnProgress<'_>,
) -> Result<Dictionary> {
    check_scope(schemas)?;
    let conn = connect(endpoint, password)?;
    let scope = Scope::new(schemas);
    let binds = scope.binds();
    let mut asm = Assembler::default();

    // 1. 表、视图和表注释
    let sql = format!(
        "SELECT OWNER, TABLE_NAME, TABLE_TYPE, COMMENTS
           FROM DBA_TAB_COMMENTS
          WHERE OWNER IN ({}) AND {}
          ORDER BY OWNER, TABLE_NAME",
        scope.in_list,
        not_junk("TABLE_NAME")
    );
    read(&conn, &sql, &binds, Step::Tables, &mut on_progress, |row| {
        let schema: String = cell(&row, 0)?;
        let name: String = cell(&row, 1)?;
        // TABLE_TYPE 和 COMMENTS 在 Oracle 的定义里都可以是空的，按可能为空读
        let table_type: Option<String> = cell(&row, 2)?;
        let comment: Option<String> = cell(&row, 3)?;
        asm.add_table(
            schema,
            name,
            table_kind(table_type.as_deref().unwrap_or("TABLE")),
            comment,
        );
        Ok(())
    })?;

    // 2. 字段。默认值那一列 DATA_DEFAULT 的类型是 LONG，驱动能直接按字符串取。
    // 字符长度：按字符定义的取 CHAR_LENGTH，按字节定义的取 DATA_LENGTH（设计方案 5.3）
    let sql = format!(
        "SELECT OWNER, TABLE_NAME, COLUMN_NAME, DATA_TYPE, COLUMN_ID,
                CASE WHEN DATA_TYPE IN ('CHAR', 'VARCHAR2', 'NCHAR', 'NVARCHAR2')
                     THEN CASE WHEN CHAR_USED = 'C' THEN CHAR_LENGTH ELSE DATA_LENGTH END
                END AS CHAR_LENGTH,
                DATA_LENGTH AS BYTE_LENGTH,
                DATA_PRECISION, DATA_SCALE, NULLABLE, DATA_DEFAULT
           FROM DBA_TAB_COLUMNS
          WHERE OWNER IN ({}) AND {}
          ORDER BY TABLE_NAME, COLUMN_ID",
        scope.in_list,
        not_junk("TABLE_NAME")
    );
    read(
        &conn,
        &sql,
        &binds,
        Step::Columns,
        &mut on_progress,
        |row| {
            let schema: String = cell(&row, 0)?;
            let table: String = cell(&row, 1)?;
            let name: String = cell(&row, 2)?;
            // 这几列一般都有值，可 Oracle 没保证过。真库上这个用户下没有空的，
            // 别的库里有隐式字段时 COLUMN_ID 就是空的，所以都按可能为空读
            let data_type: Option<String> = cell(&row, 3)?;
            let column_id: Option<i64> = cell(&row, 4)?;
            let char_length: Option<i64> = cell(&row, 5)?;
            let byte_length: Option<i64> = cell(&row, 6)?;
            let numeric_precision: Option<i64> = cell(&row, 7)?;
            let numeric_scale: Option<i64> = cell(&row, 8)?;
            let nullable: Option<String> = cell(&row, 9)?;
            let default_value: Option<String> = cell(&row, 10)?;
            // 顺序号是空的或者大得离谱的，排在表的最后
            let position = column_id.and_then(|id| u32::try_from(id).ok());
            if position.is_none() {
                tracing::warn!(
                    schema = %schema,
                    table = %table,
                    column = %name,
                    column_id = ?column_id,
                    "字段顺序 COLUMN_ID 不正常，排到最后"
                );
            }
            asm.add_column(
                &schema,
                &table,
                Column {
                    name,
                    data_type: data_type.unwrap_or_default(),
                    char_length,
                    byte_length,
                    numeric_precision,
                    numeric_scale,
                    // 只有明确是 N 的才算必填
                    nullable: nullable.as_deref() != Some("N"),
                    // DATA_DEFAULT 里经常带换行，去掉首尾空白
                    default_value: default_value.map(|v| v.trim().to_string()),
                    is_pk: false,
                    comment: None,
                    position: position.unwrap_or(u32::MAX),
                },
            );
            Ok(())
        },
    )?;

    // 3. 字段注释
    let sql = format!(
        "SELECT OWNER, TABLE_NAME, COLUMN_NAME, COMMENTS
           FROM DBA_COL_COMMENTS
          WHERE OWNER IN ({}) AND {}",
        scope.in_list,
        not_junk("TABLE_NAME")
    );
    read(
        &conn,
        &sql,
        &binds,
        Step::ColumnComments,
        &mut on_progress,
        |row| {
            let schema: String = cell(&row, 0)?;
            let table: String = cell(&row, 1)?;
            let column: String = cell(&row, 2)?;
            // 没有注释的字段，COMMENTS 就是空的。真库上 3841 个字段里有 1461 个是这样
            let comment: Option<String> = cell(&row, 3)?;
            asm.set_column_comment(&schema, &table, &column, comment);
            Ok(())
        },
    )?;

    // 4. 主键。带主键的表在 DBA_CONS_COLUMNS 里每个主键列一行
    let sql = format!(
        "SELECT c.OWNER, c.TABLE_NAME, cc.COLUMN_NAME
           FROM DBA_CONSTRAINTS c
           JOIN DBA_CONS_COLUMNS cc
             ON cc.OWNER = c.OWNER AND cc.CONSTRAINT_NAME = c.CONSTRAINT_NAME
          WHERE c.CONSTRAINT_TYPE = 'P'
            AND c.OWNER IN ({})
            AND {}",
        scope.in_list,
        not_junk("c.TABLE_NAME")
    );
    read(
        &conn,
        &sql,
        &binds,
        Step::PrimaryKeys,
        &mut on_progress,
        |row| {
            let schema: String = row.get(0).map_err(query_err)?;
            let table: String = row.get(1).map_err(query_err)?;
            let column: String = row.get(2).map_err(query_err)?;
            asm.mark_pk(&schema, &table, &column);
            Ok(())
        },
    )?;

    Ok(asm.finish())
}

/// 回收站里的对象和索引组织表的溢出表不算业务表。`_` 在 LIKE 里是通配符，所以要转义
fn not_junk(table: &str) -> String {
    format!("{table} NOT LIKE 'BIN$%' AND {table} NOT LIKE 'SYS\\_IOT\\_OVER\\_%' ESCAPE '\\'")
}

fn table_kind(table_type: &str) -> TableKind {
    match table_type {
        "TABLE" => TableKind::Table,
        "VIEW" => TableKind::View,
        // 物化视图的容器表在有的版本里类型写成别的，按表处理
        other => {
            tracing::warn!(table_type = other, "不认识的表类型，按表处理");
            TableKind::Table
        }
    }
}

/// 同步范围在 SQL 里的样子：`IN (...)` 里的占位符和绑定值。用户名一律走绑定变量，不拼进 SQL。
struct Scope {
    in_list: String,
    schemas: Vec<String>,
}

impl Scope {
    fn new(schemas: &[String]) -> Self {
        Scope {
            in_list: (1..=schemas.len())
                .map(|i| format!(":{i}"))
                .collect::<Vec<_>>()
                .join(", "),
            schemas: schemas.to_vec(),
        }
    }

    fn binds(&self) -> Vec<&dyn ToDbValue> {
        self.schemas.iter().map(|s| s as &dyn ToDbValue).collect()
    }
}

/// 读一格。出错的报法和别处一样
fn cell<'a, T: oracledb::FromDbValue<'a>>(row: &'a oracledb::Row, at: usize) -> Result<T> {
    row.get(at).map_err(query_err)
}

/// 执行一步的查询，逐行交给 `handle`。
fn read<F>(
    conn: &Connection,
    sql: &str,
    binds: &[&dyn ToDbValue],
    step: Step,
    on_progress: &mut OnProgress<'_>,
    mut handle: F,
) -> Result<()>
where
    F: FnMut(oracledb::Row) -> Result<()>,
{
    // 执行到第一批结果回来之前是最慢的一段，所以先报一次进度，也给取消一个机会
    begin_step(on_progress, step)?;
    let cursor = conn.query(sql, binds).map_err(query_err)?;
    for (rows, row) in cursor.enumerate() {
        // 驱动没有中断正在执行的查询的接口，取消只能在两行之间生效
        if !on_progress(step, rows) {
            return Err(DbError::Cancelled);
        }
        handle(row.map_err(query_err)?)?;
    }
    Ok(())
}

fn connect(endpoint: &Endpoint, password: &str) -> Result<Connection> {
    // 连接串用 Easy Connect 的写法：主机:端口/服务名
    let connect_string = format!("{}:{}/{}", endpoint.host, endpoint.port, endpoint.service);
    let config = oracledb::Config::default()
        .set_credentials(&endpoint.user, password)
        .set_transport_connect_timeout(Some(CONNECT_TIMEOUT))
        .set_connect_string(&connect_string)
        .map_err(connect_err)?;
    let conn = oracledb::connect(config).map_err(connect_err)?;
    conn.set_call_timeout(Some(CALL_TIMEOUT))
        .map_err(connect_err)?;
    Ok(conn)
}

fn connect_err(e: oracledb::Error) -> DbError {
    DbError::Connect(describe(&e))
}

fn query_err(e: oracledb::Error) -> DbError {
    DbError::Query(describe(&e))
}

/// 错误信息带上 ORA 编号和底层的原因，常见的几种再补一句该检查什么，省得对着编号去查。
/// 驱动的 Display 不带底层原因，原因只在 `source()` 里，要自己串上去。
fn describe(e: &oracledb::Error) -> String {
    let mut text = match e.db_error_code() {
        Some(code) => match ora_hint(code) {
            Some(hint) => format!("ORA-{code:05} {e}（{hint}）"),
            None => format!("ORA-{code:05} {e}"),
        },
        None => match e.kind() {
            ErrorKind::CallTimeoutExceeded => {
                format!("{e}（等了 {} 秒数据库还没有返回）", CALL_TIMEOUT.as_secs())
            }
            ErrorKind::StreamOperation => {
                format!(
                    "{e}（网络连接出了问题：一开始就连不上，检查主机、端口和防火墙；读的过程中出现，是连接被断开了）"
                )
            }
            ErrorKind::ListenerRefusedConnection(..) => {
                format!("{e}（监听拒绝了连接：检查服务名，以及这个端口上是不是 Oracle）")
            }
            _ => e.to_string(),
        },
    };
    let mut cause = std::error::Error::source(e);
    while let Some(current) = cause {
        text.push('：');
        text.push_str(&current.to_string());
        cause = current.source();
    }
    text
}

/// 常见的 ORA 编号对应的原因。没有的话返回 `None`，只报编号和原文
fn ora_hint(code: usize) -> Option<&'static str> {
    Some(match code {
        942 => "账号没有 SELECT_CATALOG_ROLE，查不了 DBA_ 开头的视图",
        1017 => "用户名或密码不对",
        1045 => "账号没有 CREATE SESSION 权限，登录不了",
        12170 => "连接超时，网络不通或者被防火墙挡了",
        12514 => "监听里没有这个服务名，检查服务名",
        12541 => "这个地址和端口上没有监听，检查主机和端口",
        28000 => "账号被锁了",
        28001 => "密码过期了",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 同步范围生成占位符和绑定值() {
        let scope = Scope::new(&["TC".to_string(), "TC_HIS".to_string()]);
        assert_eq!(scope.in_list, ":1, :2");
        assert_eq!(scope.schemas, ["TC", "TC_HIS"]);
        assert_eq!(scope.binds().len(), 2);
    }

    #[test]
    fn 表和视图各归各类() {
        assert_eq!(table_kind("TABLE"), TableKind::Table);
        assert_eq!(table_kind("VIEW"), TableKind::View);
        // 不认识的类型不丢，按表处理
        assert_eq!(table_kind("MVIEW"), TableKind::Table);
    }

    #[test]
    fn 排除回收站和溢出表的片段() {
        let sql = not_junk("c.TABLE_NAME");
        assert!(sql.starts_with("c.TABLE_NAME NOT LIKE 'BIN$%'"));
        // 下划线要转义，否则 LIKE 会把它当成任意一个字符
        assert!(sql.contains("'SYS\\_IOT\\_OVER\\_%' ESCAPE"));
    }
}
