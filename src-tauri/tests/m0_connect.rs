//! M0 连库验证（设计方案第 9 节）。
//!
//! 要用真实的只读账号，所以标成了 ignore，默认不跑。M0 做完后也留着：
//! 以后升级 oracledb 或 mysql 驱动之前重跑一遍。
//!
//! 账号从环境变量读，不写进任何文件。Oracle：
//!
//! ```sh
//! export PDMR_ORACLE_HOST=192.0.2.10
//! export PDMR_ORACLE_PORT=1521             # 不设就是 1521
//! export PDMR_ORACLE_SERVICE=ORCL       # 服务名，不是 SID
//! export PDMR_ORACLE_USER=DEMO_RO
//! export PDMR_ORACLE_PASSWORD='密码'
//! export PDMR_ORACLE_SCHEMAS=TC,TC_HIS     # 同步范围。不设就读登录账号自己的
//! cargo test --manifest-path src-tauri/Cargo.toml --test m0_connect m0_oracle -- --ignored --nocapture
//! ```
//!
//! MySQL 换成 `PDMR_MYSQL_HOST`、`PDMR_MYSQL_PORT`（默认 3306）、`PDMR_MYSQL_DATABASE`（登录的库，可不设）、
//! `PDMR_MYSQL_USER`、`PDMR_MYSQL_PASSWORD`、`PDMR_MYSQL_SCHEMAS`，测试名是 `m0_mysql`。

#![cfg(all(windows, not(no_db)))]

use std::net::TcpListener;
use std::time::{Duration, Instant};

use pdm_reader_lib::db::{
    DbError, Dictionary, Endpoint, OnProgress, SchemaCount, SchemaList, ServerInfo, Step,
    TableKind, mysql, oracle,
};

/// 读库的三个动作，Oracle 和 MySQL 各一套
struct Driver {
    name: &'static str,
    default_port: u16,
    /// “服务名”那一个环境变量在两种库里叫法不同：Oracle 叫 SERVICE，MySQL 的其实是登录的库
    service_var: &'static str,
    /// “用户”在 Oracle 里叫用户，在 MySQL 里叫库
    scope_word: &'static str,
    server_info: fn(&Endpoint, &str) -> Result<ServerInfo, DbError>,
    list_schemas: fn(&Endpoint, &str) -> Result<SchemaList, DbError>,
    /// 每个用户（库）各有几张表。Oracle 故意和列用户分开，因为慢
    count_tables: fn(&Endpoint, &str) -> Result<Vec<SchemaCount>, DbError>,
    read_dictionary:
        for<'a> fn(&Endpoint, &str, &[String], OnProgress<'a>) -> Result<Dictionary, DbError>,
    /// 每一步读的是哪个视图，只用在输出里
    view: fn(Step) -> &'static str,
}

fn oracle_view(step: Step) -> &'static str {
    match step {
        Step::Tables => "DBA_TAB_COMMENTS",
        Step::Columns => "DBA_TAB_COLUMNS",
        Step::ColumnComments => "DBA_COL_COMMENTS",
        Step::PrimaryKeys => "DBA_CONSTRAINTS + DBA_CONS_COLUMNS",
    }
}

fn mysql_view(step: Step) -> &'static str {
    match step {
        Step::Tables => "information_schema.TABLES",
        Step::Columns => "information_schema.COLUMNS",
        Step::ColumnComments => unreachable!("MySQL 的字段注释跟字段在一起，没有单独的一步"),
        Step::PrimaryKeys => "information_schema.KEY_COLUMN_USAGE",
    }
}

const ORACLE: Driver = Driver {
    name: "ORACLE",
    default_port: 1521,
    service_var: "SERVICE",
    scope_word: "用户",
    server_info: oracle::server_info,
    list_schemas: oracle::list_schemas,
    count_tables: oracle::count_tables,
    read_dictionary: oracle::read_dictionary,
    view: oracle_view,
};

const MYSQL: Driver = Driver {
    name: "MYSQL",
    default_port: 3306,
    service_var: "DATABASE",
    scope_word: "库",
    server_info: mysql::server_info,
    list_schemas: mysql::list_schemas,
    count_tables: mysql::count_tables,
    read_dictionary: mysql::read_dictionary,
    view: mysql_view,
};

#[test]
#[ignore = "要真实的 Oracle 只读账号，见文件开头的说明"]
fn m0_oracle() {
    verify(&ORACLE);
}

#[test]
#[ignore = "要真实的 MySQL 只读账号，见文件开头的说明"]
fn m0_mysql() {
    verify(&MYSQL);
}

/// 连不上时的错误要能看懂。用一个刚放开的本地端口试，不碰任何真实的库。
#[test]
fn 连不上的错误能看懂() {
    let port = closed_local_port();
    let oracle_err = oracle::server_info(
        &Endpoint {
            host: "127.0.0.1".into(),
            port,
            service: "ORCL".into(),
            user: "nobody".into(),
        },
        "wrong",
    )
    .expect_err("应该连不上");
    let DbError::Connect(message) = &oracle_err else {
        panic!("Oracle 连不上应该报 Connect，实际是 {oracle_err:?}");
    };
    println!("Oracle 连不上时的提示：{message}");

    let mysql_err = mysql::server_info(
        &Endpoint {
            host: "127.0.0.1".into(),
            port,
            service: String::new(),
            user: "nobody".into(),
        },
        "wrong",
    )
    .expect_err("应该连不上");
    let DbError::Connect(message) = &mysql_err else {
        panic!("MySQL 连不上应该报 Connect，实际是 {mysql_err:?}");
    };
    println!("MySQL 连不上时的提示：{message}");
}

/// 先占一个端口再放开，得到一个确定没人监听的本地端口
fn closed_local_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本地端口");
    let port = listener.local_addr().expect("读取端口").port();
    drop(listener);
    port
}

struct Config {
    endpoint: Endpoint,
    password: String,
    /// 同步范围。环境变量里没设就是 `None`，由读到的用户列表来定
    schemas: Option<Vec<String>>,
}

fn load(driver: &Driver) -> Config {
    let get =
        |field: &str| std::env::var(format!("PDMR_{}_{field}", driver.name)).unwrap_or_default();
    let missing = ["HOST", "USER", "PASSWORD"]
        .into_iter()
        .filter(|field| get(field).is_empty())
        .map(|field| format!("PDMR_{}_{field}", driver.name))
        .collect::<Vec<_>>();
    assert!(
        missing.is_empty(),
        "没有设置环境变量 {}。M0 验证要真实的只读账号，设置方法见 tests/m0_connect.rs 开头的说明",
        missing.join("、")
    );
    let port = match get("PORT").trim() {
        "" => driver.default_port,
        text => text.parse().expect("PDMR_*_PORT 不是端口号"),
    };
    let schemas = get("SCHEMAS");
    Config {
        endpoint: Endpoint {
            host: get("HOST").trim().to_string(),
            port,
            service: get(driver.service_var).trim().to_string(),
            user: get("USER").trim().to_string(),
        },
        password: get("PASSWORD"),
        schemas: (!schemas.is_empty()).then(|| {
            schemas
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        }),
    }
}

/// 记下每一步读了多少行、用了多久
struct Stopwatch {
    current: Option<Step>,
    started: Instant,
    rows: usize,
    /// （步骤，行数，用时）
    steps: Vec<(Step, usize, Duration)>,
}

impl Stopwatch {
    fn new() -> Self {
        Stopwatch {
            current: None,
            started: Instant::now(),
            rows: 0,
            steps: Vec::new(),
        }
    }

    fn tick(&mut self, step: Step, rows: usize) -> bool {
        if self.current != Some(step) {
            self.close_step();
            self.current = Some(step);
            self.started = Instant::now();
        }
        self.rows = rows;
        true
    }

    fn close_step(&mut self) {
        if let Some(step) = self.current.take() {
            self.steps.push((step, self.rows, self.started.elapsed()));
        }
    }

    fn finish(mut self) -> Vec<(Step, usize, Duration)> {
        self.close_step();
        self.steps
    }
}

/// 读到第几个字段时取消。等查询已经在走了再取消，才看得出取消到底快不快
struct Canceller {
    at: usize,
    cancelled_at: Option<Instant>,
}

impl Canceller {
    fn tick(&mut self, step: Step, rows: usize) -> bool {
        if step == Step::Columns && rows >= self.at {
            self.cancelled_at = Some(Instant::now());
            return false;
        }
        true
    }
}

fn verify(driver: &Driver) {
    // 读的过程中遇到不认识的类型、对不上的行都会记警告，在这里打出来看
    let _ = tracing_subscriber::fmt()
        .with_test_writer()
        .with_max_level(tracing::Level::WARN)
        .try_init();

    let config = load(driver);
    let endpoint = &config.endpoint;
    println!(
        "===== {} {}:{} =====",
        driver.name, endpoint.host, endpoint.port
    );

    // 1. 连上并通过登录验证：看版本和实际登录进去的账号
    let started = Instant::now();
    let info =
        (driver.server_info)(endpoint, &config.password).unwrap_or_else(|e| panic!("连不上：{e}"));
    println!(
        "[{}] 连接并登录 {:?}；版本 {}；登录账号 {}",
        driver.name,
        started.elapsed(),
        info.version,
        info.user
    );

    // 2. 列出同步范围
    let started = Instant::now();
    let listed = (driver.list_schemas)(endpoint, &config.password)
        .unwrap_or_else(|e| panic!("列不出{}：{e}", driver.scope_word));
    println!(
        "[{}] 列出 {} 个{}，用时 {:?}{}",
        driver.name,
        listed.schemas.len(),
        driver.scope_word,
        started.elapsed(),
        if listed.counts_complete {
            String::new()
        } else {
            "（表数没数完，只列了名字）".to_string()
        }
    );
    let mut scopes = listed.schemas;
    if !listed.counts_complete {
        // 表数没数：另外数一遍，只为了核对同步范围里确实有表，顺便记下这一步要多久
        let started = Instant::now();
        let counts = (driver.count_tables)(endpoint, &config.password)
            .unwrap_or_else(|e| panic!("数不出表数：{e}"));
        println!(
            "[{}] 数各个{}的表数 {} 个，用时 {:?}",
            driver.name,
            driver.scope_word,
            counts.len(),
            started.elapsed()
        );
        for schema in &mut scopes {
            schema.table_count = counts
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(&schema.name))
                .map_or(0, |s| s.table_count);
        }
    }
    let mut by_count = scopes.clone();
    by_count.sort_by(|a, b| {
        b.table_count
            .cmp(&a.table_count)
            .then_with(|| a.name.cmp(&b.name))
    });
    println!(
        "      表数最多的几个：{}",
        by_count
            .iter()
            .take(15)
            .map(|s| format!("{}（{}）", s.name, s.table_count))
            .collect::<Vec<_>>()
            .join("、")
    );

    let schemas = config.schemas.unwrap_or_else(|| {
        // 不指定就读登录账号自己的。只读账号自己名下多半没有表，那就得指定
        let own = if driver.name == "ORACLE" {
            endpoint.user.to_uppercase()
        } else {
            endpoint.service.clone()
        };
        assert!(
            !own.is_empty(),
            "没有指定同步范围，请设置 PDMR_{}_SCHEMAS",
            driver.name
        );
        vec![own]
    });
    for schema in &schemas {
        let count = scopes
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(schema))
            .map(|s| s.table_count);
        assert!(
            count.unwrap_or(0) > 0,
            "同步范围里的 {schema} 名下一张表都没有（{}）。换一个，用 PDMR_{}_SCHEMAS 指定",
            count
                .map(|c| format!("表数 {c}"))
                .unwrap_or_else(|| "不在列表里".into()),
            driver.name
        );
    }
    println!("      同步范围：{}", schemas.join("、"));

    // 3. 读两遍。第一遍库要现解析 SQL，第二遍是热的结果，两个时间都记下来
    let mut dictionaries = Vec::new();
    for round in 1..=2 {
        let mut watch = Stopwatch::new();
        let started = Instant::now();
        let dictionary =
            (driver.read_dictionary)(endpoint, &config.password, &schemas, &mut |step, rows| {
                watch.tick(step, rows)
            })
            .unwrap_or_else(|e| panic!("读数据字典失败：{e}"));
        let elapsed = started.elapsed();
        for (step, rows, took) in watch.finish() {
            println!(
                "      {:<44} {:>8} 行  {:>8.3?} 秒",
                (driver.view)(step),
                rows,
                took.as_secs_f32()
            );
        }
        println!(
            "[{}] 第 {round} 遍合计 {:.3?} 秒",
            driver.name,
            elapsed.as_secs_f32()
        );
        dictionaries.push(dictionary);
    }
    assert_eq!(dictionaries[0], dictionaries[1], "读两遍的结果应该一模一样");

    // 4. 检查读到的内容
    check(driver, &dictionaries[0]);

    // 5. 取消。看从点下取消到函数返回要多久，这里面包括断开连接
    let mut canceller = Canceller {
        at: 1,
        cancelled_at: None,
    };
    let result =
        (driver.read_dictionary)(endpoint, &config.password, &schemas, &mut |step, rows| {
            canceller.tick(step, rows)
        });
    let cancelled_at = canceller
        .cancelled_at
        .expect("取消没有生效，查询直接跑完了");
    match result {
        Err(DbError::Cancelled) => {
            println!(
                "[{}] 读到一半取消，从取消到返回（含断开连接）用了 {:.3?}",
                driver.name,
                cancelled_at.elapsed()
            );
        }
        Err(e) => panic!("取消之后应该返回“已取消”，实际是 {e:?}"),
        Ok(_) => unreachable!(),
    }
}

fn check(driver: &Driver, dictionary: &Dictionary) {
    assert!(!dictionary.tables.is_empty(), "一张表都没读到");

    let views = dictionary
        .tables
        .iter()
        .filter(|t| t.kind == TableKind::View)
        .count();
    let mut columns = 0;
    let mut commented_columns = 0;
    let mut pk_columns = 0;
    let mut defaulted = 0;
    let mut longest_default = 0;
    let mut non_ascii_comments = 0;
    let mut replacement_chars = 0;
    let mut char_semantics = 0;

    for table in &dictionary.tables {
        let mut last_position = 0;
        for column in &table.columns {
            assert!(
                column.position > last_position,
                "{}.{} 的字段顺序乱了：{} 排在 {} 后面",
                table.name,
                column.name,
                column.position,
                last_position
            );
            last_position = column.position;
            assert!(
                !column.data_type.is_empty(),
                "{}.{} 没有类型",
                table.name,
                column.name
            );

            columns += 1;
            if column.comment.as_ref().is_some_and(|c| !c.is_empty()) {
                commented_columns += 1;
            }
            // 中文注释能读对，说明字符集的转换没问题
            non_ascii_comments += [column.comment.as_deref(), table.comment.as_deref()]
                .into_iter()
                .flatten()
                .filter(|c| !c.is_ascii())
                .count();
            replacement_chars += [column.comment.as_deref(), table.comment.as_deref()]
                .into_iter()
                .flatten()
                .map(|c| c.matches('\u{fffd}').count())
                .sum::<usize>();
            pk_columns += usize::from(column.is_pk);
            // 默认值：Oracle 这一列的类型是 LONG，M0 要确认驱动能取
            if let Some(default) = column.default_value.as_ref().filter(|d| !d.is_empty()) {
                defaulted += 1;
                longest_default = longest_default.max(default.chars().count());
            }
            char_semantics += usize::from(
                column
                    .byte_length
                    .is_some_and(|b| column.char_length != Some(b)),
            );
        }
    }
    assert!(columns > 0, "一个字段都没读到");
    assert_eq!(
        replacement_chars, 0,
        "有 {replacement_chars} 处注释里出现替换字符，字符集转换可能有问题"
    );

    let sample = dictionary
        .tables
        .iter()
        .flat_map(|t| t.columns.iter().map(move |c| (t, c)))
        .filter_map(|(t, c)| c.default_value.as_ref().map(|d| (t, c, d)))
        .max_by_key(|(_, _, d)| d.chars().count());

    println!(
        "[{}] 读到 {} 个对象（其中视图 {} 个）、{} 个字段；带注释的字段 {} 个，主键列 {} 个，有默认值的字段 {} 个（最长 {} 个字符）；按字符定义的字段 {} 个",
        driver.name,
        dictionary.tables.len(),
        views,
        columns,
        commented_columns,
        pk_columns,
        defaulted,
        longest_default,
        char_semantics,
    );
    println!(
        "[{}] 含非 ASCII 字符（多半是中文）的注释 {} 条",
        driver.name, non_ascii_comments
    );
    if let Some((table, column, default)) = sample {
        let shown: String = default.chars().take(120).collect();
        println!(
            "[{}] 最长的默认值示例 {}.{}：{shown}",
            driver.name, table.name, column.name
        );
    }
}
