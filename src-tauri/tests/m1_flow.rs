//! M1 后端整体验证：拿真实的 pdm 走一遍“新建项目 → 扫描清单 → 搜索 → 详情 → 备注 → 导出”。
//!
//! 默认不跑，和 `m1_acceptance` 一样要本机的 pdm 原件：
//!
//! ```sh
//! cargo test --manifest-path src-tauri/Cargo.toml --test m1_flow -- --ignored --nocapture
//! ```
//!
//! 想看搜索到底多快，加上 `--release` 再跑一遍。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pdm_reader_lib::export::{self, ExportScope};
use pdm_reader_lib::pdm::parse_file;
use pdm_reader_lib::storage::project::{self, Project};
use pdm_reader_lib::storage::query::{Library, ListOptions, Scope, SortKey};
use pdm_reader_lib::storage::schema;

fn pdm_dir() -> PathBuf {
    std::env::var_os("PDMR_PDM_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\Tools\pdm38\PdmReader"))
}

/// 测试用的临时目录，离开作用域时连里面的东西一起删掉。先声明它，再打开里面的文件
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "pdm-reader-m1-flow-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&path).unwrap();
        TempDir(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 附录 B 里旧库导入过的那五个：文件、表、表的字段、视图、字段总数（表的字段加视图的字段）。
/// 视图的字段里，交易中心的视图 TC_VACCOREQUESTDETAIL 有 4 个列名重复、只留第一个，所以总数比标签数少 4
const FIVE: [(&str, usize, usize, usize, usize); 5] = [
    ("直销3.8.pdm", 670, 14087, 12, 14941),
    ("直销3.0.pdm", 569, 14592, 12, 15446),
    ("TradeCenter1.pdm", 294, 8166, 14, 9466),
    ("LiquidateCenter1.pdm", 136, 4387, 4, 4706),
    ("OperationsTerminal1.pdm", 37, 440, 0, 440),
];

fn mb(path: &Path) -> f64 {
    std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0) as f64 / 1048576.0
}

/// 跑几遍，返回最快的那一遍用了多久。这台机器上单次计时抖动很大（同样的活儿有时会慢十几倍，
/// 多半是杀毒软件在扫刚写出来的文件），所以只看最快的一次：退化是真的，抖动不是
fn fastest(times: usize, mut run: impl FnMut()) -> Duration {
    (0..times)
        .map(|_| {
            let started = Instant::now();
            run();
            started.elapsed()
        })
        .min()
        .unwrap_or_default()
}

/// 把五个 pdm 都新建成项目
fn import_all(dir: &Path) -> Vec<Project> {
    let mut projects = Vec::new();
    for (file, tables, table_fields, views, columns) in FIVE {
        let started = Instant::now();
        let model = parse_file(&pdm_dir().join(file)).unwrap();
        let project = project::create(dir, &pdm_dir().join(file), &model).unwrap();
        let took = started.elapsed();
        assert_eq!(
            (
                project.table_count,
                project.view_count,
                project.column_count
            ),
            (tables as u64, views as u64, columns as u64),
            "{file} 新建成项目以后的数量不对"
        );
        // 只数表的字段，和附录 B 对得上
        let table_only: usize = model
            .tables
            .iter()
            .filter(|table| table.kind == pdm_reader_lib::pdm::PdmKind::Table)
            .map(|table| table.columns.len())
            .sum();
        assert_eq!(
            table_only, table_fields,
            "{file} 的表的字段数和附录 B 不一样"
        );
        println!(
            "新建项目 {file:<26} {} 表、{} 视图、{} 字段（其中表的 {}），解析加写入 {:>9.3?}，数据文件 {:.2} MB",
            project.table_count,
            project.view_count,
            project.column_count,
            table_only,
            took,
            mb(Path::new(&project.path))
        );
        projects.push(project);
    }
    projects
}

#[test]
#[ignore = "要用本机的 pdm 原件，见文件开头的说明"]
fn m1_新建项目并扫描清单() {
    let dir = TempDir::new();
    let projects = import_all(dir.path());
    assert_eq!(projects.len(), 5);

    // 启动时做的事（设计方案 5.2）：扫数据目录，读每个文件的 meta
    let scan_took = fastest(5, || {
        assert_eq!(Library::scan(dir.path()).projects.len(), 5);
    });
    let library = Library::scan(dir.path());
    println!(
        "扫描 {} 个项目，读出各项数量，五次里最快的一次 {:?}",
        library.projects.len(),
        scan_took
    );
    assert_eq!(library.projects.len(), 5);
    // 按名字排，不区分大小写。英文名的字码比中文的小，排在前面
    let names: Vec<&str> = library
        .projects
        .iter()
        .map(|project| project.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "LiquidateCenter1",
            "OperationsTerminal1",
            "TradeCenter1",
            "直销3.0",
            "直销3.8"
        ]
    );
    if !cfg!(debug_assertions) {
        // 启动的时候要做的事，不能让用户等
        assert!(
            scan_took < Duration::from_millis(300),
            "扫描 5 个项目用了 {scan_took:?}"
        );
    }
    // 直销 3.8 有物理图
    let zhixiao = library
        .projects
        .iter()
        .find(|project| project.name == "直销3.8")
        .unwrap();
    assert_eq!(zhixiao.table_count, 670);
    println!(
        "直销3.8 的模块：{} 个，没分模块的表 {} 张",
        zhixiao.modules.len(),
        zhixiao.unassigned_count
    );

    let started = Instant::now();
    let rows = library
        .table_rows(&Scope::default(), ListOptions::default())
        .unwrap();
    println!(
        "全部项目的表清单 {} 行，{:?}（表和视图都算）",
        rows.len(),
        started.elapsed()
    );
    assert_eq!(rows.len(), 1748, "682 + 581 + 308 + 140 + 37");
    // 同名的表在两个项目里各算一行
    let orders: Vec<&str> = rows
        .iter()
        .filter(|row| row.item.key == "TUSER")
        .map(|row| row.project_name.as_str())
        .collect();
    println!("叫 TUSER 的表出现在：{orders:?}");
    // 按字段数倒着排
    let by_fields = ListOptions {
        sort: SortKey::FieldCount,
        descending: true,
        ..ListOptions::default()
    };
    let rows = library.table_rows(&Scope::default(), by_fields).unwrap();
    println!(
        "字段最多的表：{}（{}，{} 个字段）",
        rows[0].item.name, rows[0].project_name, rows[0].item.field_count
    );
    assert!(rows[0].item.field_count >= rows[1].item.field_count);
}

#[test]
#[ignore = "要用本机的 pdm 原件，见文件开头的说明"]
fn m1_搜索的速度和结果() {
    let dir = TempDir::new();
    import_all(dir.path());
    let library = Library::scan(dir.path());
    let all = Scope::default();
    let release = !cfg!(debug_assertions);

    for query in [
        "订单",
        "客户 编号",
        "金额",
        "TDICTIONARY",
        "tdict",
        "份额 金额 冻结",
    ] {
        let tables_took = fastest(3, || {
            library
                .search_tables(query, &all, ListOptions::default())
                .unwrap();
        });
        let fields_took = fastest(3, || {
            library.search_fields(query, &all, false, 0, 300).unwrap();
        });
        let tables = library
            .search_tables(query, &all, ListOptions::default())
            .unwrap();
        let fields = library.search_fields(query, &all, false, 0, 300).unwrap();
        println!(
            "搜“{query}”：表 {:4} 条，三次里最快的一次 {:>10.3?}；字段 {:5} 条（只取前 {}）{:>10.3?}",
            tables.len(),
            tables_took,
            fields.total,
            fields.rows.len(),
            fields_took
        );
        if release {
            // 发布版里应该是一敲完就出来。给一个很宽的上限，只防以后退化得太厉害
            assert!(
                tables_took < Duration::from_millis(500),
                "搜“{query}”的表用了 {tables_took:?}"
            );
            assert!(
                fields_took < Duration::from_millis(500),
                "搜“{query}”的字段用了 {fields_took:?}"
            );
        }
    }

    // 一个关键字时排在最前面的应该是名称前缀命中的
    let tables = library
        .search_tables("tdictionary", &all, ListOptions::default())
        .unwrap();
    assert_eq!(tables[0].item.row.name, "TDICTIONARY");
    assert_eq!(tables[0].item.score, 100);
    // 多个关键字都要命中：两个关键字的结果不会比只用其中一个的多
    let one = library
        .search_tables("字典", &all, ListOptions::default())
        .unwrap()
        .len();
    let both = library
        .search_tables("字典 词条", &all, ListOptions::default())
        .unwrap()
        .len();
    assert!(both <= one);
    println!("搜“字典”：{one} 条；搜“字典 词条”：{both} 条");
    // 搜字段：名字前缀命中的，字段名都一样
    let fields = library
        .search_fields("c_cust_type", &all, false, 0, 300)
        .unwrap();
    assert!(!fields.rows.is_empty());
    assert!(fields.rows.iter().all(|hit| hit.item.key == "C_CUST_TYPE"));

    // 只在一个项目里搜
    let trade = library
        .projects
        .iter()
        .find(|project| project.name == "TradeCenter1")
        .unwrap()
        .id
        .clone();
    let scope = Scope {
        project: Some(trade),
        ..Scope::default()
    };
    let tables = library
        .search_tables("订单", &scope, ListOptions::default())
        .unwrap();
    assert!(tables.iter().all(|hit| hit.project_name == "TradeCenter1"));
}

#[test]
#[ignore = "要用本机的 pdm 原件，见文件开头的说明"]
fn m1_详情备注和导出() {
    let dir = TempDir::new();
    import_all(dir.path());
    let library = Library::scan(dir.path());

    // 详情
    let zhixiao = library
        .projects
        .iter()
        .find(|project| project.name == "直销3.8")
        .unwrap()
        .id
        .clone();
    let detail = library
        .table_detail(&zhixiao, "tdictionary")
        .unwrap()
        .unwrap();
    assert_eq!(detail.name, "TDICTIONARY");
    assert_eq!(detail.project.target, "ORACLE Version 8i2 (8.1.6)");
    assert!(detail.note.is_none());
    let first = &detail.columns[0];
    println!(
        "TDICTIONARY 的第一个字段：{} {} 可空={} 主键={}",
        first.name,
        first.data_type.as_deref().unwrap_or("-"),
        first.nullable,
        first.is_pk
    );
    assert!(!first.name.is_empty());

    // 附录 A 里要在新工具里手工录进去的备注，录进去以后详情和搜索都能看到
    let notes = [
        (
            "TDICTIONARY",
            "",
            "词条键值为“!”的，中文描述表示词条的分类名称。\n修改标识：0：用户不可修改；1：用户可修改。",
        ),
        ("TSYSPARAMETER", "", "系统参数的定义"),
    ];
    let path = Path::new(&library.get(&zhixiao).unwrap().path);
    let conn = schema::open(path, true).unwrap();
    for (table, column, content) in notes {
        let note = project::set_note(&conn, path, table, column, content)
            .unwrap()
            .unwrap();
        assert_eq!(note.content, content);
    }
    drop(conn);
    let library = Library::scan(dir.path());
    let detail = library
        .table_detail(&zhixiao, "TDICTIONARY")
        .unwrap()
        .unwrap();
    assert_eq!(detail.note.as_ref().unwrap().content, notes[0].2);
    // 改了再删掉
    let path = Path::new(&library.get(&zhixiao).unwrap().path);
    let conn = schema::open(path, true).unwrap();
    assert!(
        project::set_note(&conn, path, "TSYSPARAMETER", "", "")
            .unwrap()
            .is_none()
    );
    drop(conn);
    let library = Library::scan(dir.path());
    assert!(
        library
            .table_detail(&zhixiao, "TSYSPARAMETER")
            .unwrap()
            .unwrap()
            .note
            .is_none()
    );

    // 导出整个项目
    let scope = ExportScope::Project {
        project_id: zhixiao.clone(),
    };
    let started = Instant::now();
    let tables = export::load(&library, &scope).unwrap();
    println!(
        "读出要导出的 {} 张表，{:?}，{}",
        tables.len(),
        started.elapsed(),
        export::title(&tables)
    );
    assert_eq!(tables.len(), 682);
    let html = export::html(&tables, &export::now());
    let html_path = dir.path().join("直销3.8 数据字典.html");
    std::fs::write(&html_path, &html).unwrap();
    println!("HTML：{:.2} MB", mb(&html_path));
    assert!(html.contains("<h2 id=\"t0\"><code>"));
    assert!(html.contains("词条键值为“!”的"));

    let started = Instant::now();
    let xlsx_path = dir.path().join("直销3.8 数据字典.xlsx");
    export::xlsx(&tables, &xlsx_path).unwrap();
    println!("Excel：{:.2} MB，{:?}", mb(&xlsx_path), started.elapsed());
    assert!(
        std::fs::read(&xlsx_path)
            .unwrap()
            .starts_with(b"PK\x03\x04")
    );

    // 只导出一张表
    let scope = ExportScope::Table {
        project_id: zhixiao.clone(),
        key: "TDICTIONARY".into(),
    };
    let tables = export::load(&library, &scope).unwrap();
    assert_eq!(export::file_name(&tables, "html"), "TDICTIONARY.html");
    assert_eq!(tables[0].columns.len(), detail.columns.len());
    // 清单里挑几张跨项目的表
    let rows = library
        .table_rows(&Scope::default(), ListOptions::default())
        .unwrap();
    let picked: Vec<_> = rows
        .iter()
        .take(3)
        .map(|row| export::TableRef {
            project_id: row.project_id.clone(),
            key: row.item.key.clone(),
        })
        .collect();
    let tables = export::load(&library, &ExportScope::List { tables: picked }).unwrap();
    assert_eq!(tables.len(), 3);
    assert_eq!(
        export::file_name(&tables, "xlsx"),
        format!("{}_等3个表.xlsx", tables[0].name)
    );
}
