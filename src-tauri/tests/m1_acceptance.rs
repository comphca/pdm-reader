//! M1 验收（设计方案第 9 节）：拿新程序的 pdm 解析结果和旧库的导出逐表逐字段对账。
//!
//! 要用本机的 pdm 原件和验收数据，两者都不进仓库，所以默认不跑：
//!
//! ```sh
//! cargo test --manifest-path src-tauri/Cargo.toml --test m1_acceptance -- --ignored --nocapture
//! ```
//!
//! pdm 原件默认在 `D:\Tools\pdm38\PdmReader\`（只读，不改），验收数据默认在
//! `D:\projects\personal\design\pdm-reader\验收数据\`。换机器时用环境变量 `PDMR_PDM_DIR`、
//! `PDMR_ACCEPT_DIR` 指定。读得快不快要看发布版，加上 `--release` 再跑一遍看时间。
//!
//! 对账时旧库和新程序有几种存法上的差别，都是已知且合理的，不算差异，单独计数：
//!
//! - 旧工具把表名、字段名、类型名都转成了大写；新程序原样保存，靠转大写后的键匹配（设计方案 4.2）。
//!   所以两边按键来对。
//! - 旧库把换行存成字面的 `\n` 两个字符，把制表符存成空格。
//! - 没有中文名也没有注释时，旧库把代码本身当中文名；新程序按设计方案第 6 节的规则显示为空。
//! - 旧工具解析类型文字时漏了几种写法（`NUMBER(16,2)  null`、`NUMBER(16 ,2)`、小写的 `numeric`），
//!   把精度和小数位记成了 0。新程序按类型文字读。
//! - 旧库里有同一张表的同一个字段存了两遍的行，只比第一遍。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use pdm_reader_lib::pdm::{
    PdmColumn, PdmError, PdmKind, PdmModel, PdmTable, numeric_parts, parse_file,
};

/// 附录 B：文件、表、字段（只算表的字段）、视图
const APPENDIX_B: [(&str, usize, usize, usize); 11] = [
    ("直销3.8.pdm", 670, 14087, 12),
    ("直销3.0.pdm", 569, 14592, 12),
    ("TradeCenter1.pdm", 294, 8166, 14),
    ("LiquidateCenter1.pdm", 136, 4387, 4),
    ("OperationsTerminal1.pdm", 37, 440, 0),
    ("TradeCenter.pdm", 294, 8166, 14),
    ("LiquidateCenter.pdm", 136, 4387, 4),
    ("OperationsTerminal.pdm", 37, 440, 0),
    ("TradeCenter2.pdm", 294, 8166, 14),
    ("Frame3.0.pdm", 26, 200, 0),
    ("Frame3.8.pdm", 23, 161, 0),
];

fn pdm_dir() -> PathBuf {
    std::env::var_os("PDMR_PDM_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\Tools\pdm38\PdmReader"))
}

fn accept_dir() -> PathBuf {
    std::env::var_os("PDMR_ACCEPT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\projects\personal\design\pdm-reader\验收数据"))
}

/// 解析时跳过了什么、改了什么脏数据，都记在警告里。打出来才看得到
fn init_logging() {
    let _ = tracing_subscriber::fmt()
        .with_test_writer()
        .with_max_level(tracing::Level::WARN)
        .try_init();
}

/// 旧库导出的一行
struct Row {
    cells: Vec<String>,
}

impl Row {
    fn get(&self, index: usize) -> &str {
        self.cells.get(index).map_or("", String::as_str)
    }
}

/// 读一个制表符分隔的导出文件，第一行是表头
fn read_tsv(name: &str) -> Vec<Row> {
    let path = accept_dir().join(name);
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("读不了 {}：{e}", path.display()));
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
    let header = lines[0].split('\t').count();
    lines[1..]
        .iter()
        .map(|line| {
            let cells: Vec<String> = line
                .split('\t')
                .map(|cell| cell.trim().to_string())
                .collect();
            assert_eq!(
                cells.len(),
                header,
                "{name} 里有一行的列数和表头不一样：{line:.60}"
            );
            Row { cells }
        })
        .collect()
}

/// 对账用的键，和新程序的匹配键一个算法：压掉多余的空白再转成大写
fn key_of(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase()
}

/// 一类差别的计数和样例
#[derive(Default)]
struct Diffs {
    count: usize,
    samples: Vec<String>,
}

impl Diffs {
    fn add(&mut self, text: String) {
        self.count += 1;
        if self.samples.len() < 60 {
            self.samples.push(text);
        }
    }
}

/// 差别的类别，声明的顺序就是打印的顺序
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    MissingTable,
    ExtraTable,
    TableNameCase,
    TableNameZh,
    TableComment,
    MissingField,
    ExtraField,
    FieldNameCase,
    FieldNameZh,
    FieldComment,
    FieldTypeCase,
    FieldType,
    FieldLength,
    FieldDefault,
    FieldOrder,
    FieldPk,
    /// 新程序记的精度、小数位和类型文字对不上。这一类必须是 0
    FieldPrecision,
    /// 旧库记的精度、小数位和类型文字对不上。旧工具漏掉的写法，只统计
    OldPrecision,
    /// 只是换行或制表符的写法不同
    Whitespace,
    /// 没有中文名也没有注释，旧库把代码本身当中文名
    DescIsCode,
    /// 旧库里同一张表的同一个字段存了两遍
    OldDuplicate,
}

const KINDS: [Kind; 21] = [
    Kind::MissingTable,
    Kind::ExtraTable,
    Kind::TableNameCase,
    Kind::TableNameZh,
    Kind::TableComment,
    Kind::MissingField,
    Kind::ExtraField,
    Kind::FieldNameCase,
    Kind::FieldNameZh,
    Kind::FieldComment,
    Kind::FieldTypeCase,
    Kind::FieldType,
    Kind::FieldLength,
    Kind::FieldDefault,
    Kind::FieldOrder,
    Kind::FieldPk,
    Kind::FieldPrecision,
    Kind::OldPrecision,
    Kind::Whitespace,
    Kind::DescIsCode,
    Kind::OldDuplicate,
];

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::MissingTable => "旧库有而 pdm 没有的表",
            Kind::ExtraTable => "pdm 有而旧库没有的表",
            Kind::TableNameCase => "表名只是大小写或空白不同",
            Kind::TableNameZh => "表中文名不同",
            Kind::TableComment => "表注释不同",
            Kind::MissingField => "旧库有而 pdm 没有的字段",
            Kind::ExtraField => "pdm 有而旧库没有的字段",
            Kind::FieldNameCase => "字段名只是大小写或空白不同",
            Kind::FieldNameZh => "字段中文名不同",
            Kind::FieldComment => "字段注释不同",
            Kind::FieldTypeCase => "类型只是大小写不同",
            Kind::FieldType => "类型不同",
            Kind::FieldLength => "长度不同",
            Kind::FieldDefault => "默认值不同",
            Kind::FieldOrder => "顺序不同",
            Kind::FieldPk => "主键不同",
            Kind::FieldPrecision => "新程序的精度和类型文字对不上",
            Kind::OldPrecision => "旧库的精度和类型文字对不上",
            Kind::Whitespace => "只是换行或制表符的写法不同",
            Kind::DescIsCode => "没有中文名时旧库把代码当中文名",
            Kind::OldDuplicate => "旧库里重复的字段行",
        }
    }
}

/// 旧库记的“可空”和 pdm 里 Mandatory 的几种写法各对上了多少次。下标 1 是旧库记成“可空”的。
/// 旧库那一列虽然叫 CAN_NULL，记的其实是“非空”：pdm 里 Mandatory=1 的它都记成 1
#[derive(Default)]
struct NullRule {
    mandatory_1: [usize; 2],
    mandatory_0: [usize; 2],
    mandatory_none: [usize; 2],
}

impl NullRule {
    fn add(&mut self, other: &NullRule) {
        for (mine, theirs) in [
            (self.mandatory_1.as_mut(), other.mandatory_1),
            (self.mandatory_0.as_mut(), other.mandatory_0),
            (self.mandatory_none.as_mut(), other.mandatory_none),
        ] {
            for i in 0..2 {
                mine[i] += theirs[i];
            }
        }
    }
}

#[derive(Default)]
struct Report {
    /// 每个类别一项，下标就是 [`Kind`] 的序号
    diffs: Vec<Diffs>,
    null_rule: NullRule,
}

impl Report {
    fn new() -> Self {
        Report {
            diffs: (0..KINDS.len()).map(|_| Diffs::default()).collect(),
            null_rule: NullRule::default(),
        }
    }

    fn diff(&mut self, kind: Kind) -> &mut Diffs {
        &mut self.diffs[kind as usize]
    }

    fn count(&self, kind: Kind) -> usize {
        self.diffs[kind as usize].count
    }

    /// 把几个项目的差别加在一起
    fn add(&mut self, other: Report) {
        for (mine, theirs) in self.diffs.iter_mut().zip(other.diffs) {
            mine.count += theirs.count;
            mine.samples.extend(theirs.samples);
        }
        self.null_rule.add(&other.null_rule);
    }
}

fn opt(text: &str) -> Option<&str> {
    (!text.is_empty()).then_some(text)
}

/// 中文名的显示规则（设计方案第 6 节）：Name 为空或者和 Code 相同时取 Comment。
/// “相同”是区分大小写的精确比较，旧工具就是这么做的
fn display_zh<'a>(
    code: &str,
    name_zh: Option<&'a str>,
    comment: Option<&'a str>,
) -> Option<&'a str> {
    name_zh
        .filter(|name| !name.is_empty() && *name != code)
        .or(comment)
}

/// 两段文字比下来的结果
enum TextDiff {
    Same,
    WhitespaceOnly,
    Different(String),
}

/// 比较旧库和新程序各存的一段文字。只是换行或制表符的写法不同不算差别；
/// 真的不同时，说明从第几个字符起不同，两边各给一小段
fn text_diff(old: Option<&str>, new: Option<&str>) -> TextDiff {
    let (Some(old), Some(new)) = (old, new) else {
        return match (old, new) {
            (None, None) => TextDiff::Same,
            (old, new) => TextDiff::Different(format!("一边是空的：旧库 {old:?}，pdm {new:?}")),
        };
    };
    if old == new {
        return TextDiff::Same;
    }
    // 旧库把换行存成字面的 `\n`、把制表符存成空格
    let old = old
        .replace("\\n", "\n")
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    if old == new.replace('\t', " ") {
        return TextDiff::WhitespaceOnly;
    }
    let at = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .count();
    let around = |text: &str| {
        text.chars()
            .skip(at.saturating_sub(6))
            .take(34)
            .collect::<String>()
    };
    TextDiff::Different(format!("旧库 {:?}，pdm {:?}", around(&old), around(new)))
}

/// 比一段文字并记到报告里。`what` 用在“只是空白写法不同”的样例里，说明是哪一项
fn compare_text(
    report: &mut Report,
    kind: Kind,
    what: &str,
    at: &str,
    old: &str,
    new: Option<&str>,
) {
    match text_diff(opt(old), new) {
        TextDiff::Same => {}
        TextDiff::WhitespaceOnly => report.diff(Kind::Whitespace).add(format!("{what} {at}")),
        TextDiff::Different(why) => report.diff(kind).add(format!("{at}：{why}")),
    }
}

/// 比中文名。新程序显示为空、旧库存的是代码本身时，是旧库的兜底写法，不算差异
fn compare_zh(
    report: &mut Report,
    kind: Kind,
    what: &str,
    at: &str,
    old: &str,
    code: &str,
    new: Option<&str>,
) {
    if new.is_none() && opt(old).is_some_and(|old| key_of(old) == key_of(code)) {
        report.diff(Kind::DescIsCode).add(at.to_string());
    } else {
        compare_text(report, kind, what, at, old, new);
    }
}

fn compare(
    pdm_id: &str,
    file: &str,
    model: &PdmModel,
    all_tables: &[Row],
    all_fields: &[Row],
) -> Report {
    let mut report = Report::new();
    let old_tables: Vec<&Row> = all_tables
        .iter()
        .filter(|row| row.get(0) == pdm_id)
        .collect();
    let old_fields: Vec<&Row> = all_fields
        .iter()
        .filter(|row| row.get(0) == pdm_id)
        .collect();

    // 旧工具不导入视图，所以只拿表去比
    let new_tables: HashMap<&str, &PdmTable> = model
        .tables
        .iter()
        .filter(|t| t.kind == PdmKind::Table)
        .map(|t| (t.key.as_str(), t))
        .collect();
    let old_table_of: HashMap<String, &Row> = old_tables
        .iter()
        .map(|row| (key_of(row.get(1)), *row))
        .collect();
    for (key, row) in &old_table_of {
        if !new_tables.contains_key(key.as_str()) {
            report
                .diff(Kind::MissingTable)
                .add(format!("{file} {}", row.get(1)));
        }
    }
    for table in new_tables.values() {
        if !old_table_of.contains_key(&table.key) {
            report
                .diff(Kind::ExtraTable)
                .add(format!("{file} {}", table.name));
        }
    }

    // 旧库的字段按所属表的键归堆。同一张表的同一个字段存了两遍的，只留第一遍
    let mut old_fields_of: HashMap<String, Vec<&Row>> = HashMap::new();
    let mut seen_fields: HashSet<(String, String)> = HashSet::new();
    for row in &old_fields {
        let key = (key_of(row.get(1)), key_of(row.get(2)));
        if !seen_fields.insert(key.clone()) {
            report
                .diff(Kind::OldDuplicate)
                .add(format!("{file} {}.{}", row.get(1), row.get(2)));
            continue;
        }
        old_fields_of.entry(key.0).or_default().push(row);
    }

    for table in new_tables.values() {
        let Some(old_table) = old_table_of.get(table.key.as_str()) else {
            continue;
        };
        let name = old_table.get(1);
        if name.trim() != table.name {
            report
                .diff(Kind::TableNameCase)
                .add(format!("{file} {name} → {}", table.name));
        }
        let at = format!("{file} {name}");
        compare_zh(
            &mut report,
            Kind::TableNameZh,
            "表中文名",
            &at,
            old_table.get(2),
            &table.name,
            display_zh(
                &table.name,
                table.name_zh.as_deref(),
                table.comment.as_deref(),
            ),
        );
        compare_text(
            &mut report,
            Kind::TableComment,
            "表注释",
            &at,
            old_table.get(3),
            table.comment.as_deref(),
        );

        let old: Vec<&Row> = old_fields_of.remove(table.key.as_str()).unwrap_or_default();
        let new_columns: HashMap<&str, &PdmColumn> =
            table.columns.iter().map(|c| (c.key.as_str(), c)).collect();
        let old_keys: Vec<String> = old.iter().map(|row| key_of(row.get(2))).collect();
        for (row, key) in old.iter().zip(&old_keys) {
            if !new_columns.contains_key(key.as_str()) {
                report
                    .diff(Kind::MissingField)
                    .add(format!("{file} {name}.{}", row.get(2)));
            }
        }
        for column in new_columns.values() {
            if !old_keys.iter().any(|key| key == &column.key) {
                report
                    .diff(Kind::ExtraField)
                    .add(format!("{file} {name}.{}", column.name));
            }
        }
        for (row, key) in old.iter().zip(&old_keys) {
            let Some(column) = new_columns.get(key.as_str()) else {
                continue;
            };
            let at = format!("{file} {name}.{}", row.get(2));
            if row.get(2).trim() != column.name {
                report
                    .diff(Kind::FieldNameCase)
                    .add(format!("{at} → {}", column.name));
            }
            compare_zh(
                &mut report,
                Kind::FieldNameZh,
                "字段中文名",
                &at,
                row.get(4),
                &column.name,
                display_zh(
                    &column.name,
                    column.name_zh.as_deref(),
                    column.comment.as_deref(),
                ),
            );
            compare_text(
                &mut report,
                Kind::FieldComment,
                "字段注释",
                &at,
                row.get(9),
                column.comment.as_deref(),
            );

            let old_type = row.get(5);
            let new_type = column.data_type.as_deref().unwrap_or("");
            if old_type != new_type {
                if old_type.eq_ignore_ascii_case(new_type) {
                    report
                        .diff(Kind::FieldTypeCase)
                        .add(format!("{at}：旧库 {old_type}，pdm {new_type}"));
                } else {
                    report
                        .diff(Kind::FieldType)
                        .add(format!("{at}：旧库 {old_type}，pdm {new_type}"));
                }
            }
            let old_length: Option<i64> = opt(row.get(6)).and_then(|v| v.parse().ok());
            if old_length != column.length {
                report.diff(Kind::FieldLength).add(format!(
                    "{at}：旧库 {:?}，pdm {:?}",
                    row.get(6),
                    column.length
                ));
            }
            compare_text(
                &mut report,
                Kind::FieldDefault,
                "默认值",
                &at,
                row.get(10),
                column.default_value.as_deref(),
            );
            let old_order: Option<u32> = opt(row.get(11)).and_then(|v| v.parse().ok());
            if old_order != Some(column.position) {
                report.diff(Kind::FieldOrder).add(format!(
                    "{at}：旧库 {:?}，pdm {}",
                    row.get(11),
                    column.position
                ));
            }
            if (row.get(3) == "1") != column.is_pk {
                report.diff(Kind::FieldPk).add(format!(
                    "{at}：旧库 {}，pdm {}",
                    row.get(3),
                    column.is_pk
                ));
            }
            // 新程序记的精度和小数位必须和类型文字一致
            let from_type = numeric_parts(new_type);
            if (column.precision, column.scale) != from_type {
                report.diff(Kind::FieldPrecision).add(format!(
                    "{at}：类型 {new_type}，记成了 {:?}",
                    (column.precision, column.scale)
                ));
            }
            // 旧库只有在精度和小数位都有的时候才记
            let recorded = row.get(12) != "0" || row.get(13) != "0";
            let old_parts = (row.get(12).parse().ok(), row.get(13).parse().ok());
            // 记了的和类型文字比；没记的，类型文字里明明写了小数位的也算它漏了
            let old_missed = if recorded {
                old_parts != from_type
            } else {
                from_type.1.is_some()
            };
            if old_missed {
                report
                    .diff(Kind::OldPrecision)
                    .add(format!("{at}：类型 {new_type}，旧库记成 {old_parts:?}"));
            }
            let can_null = usize::from(row.get(7) == "1");
            match column.mandatory {
                Some(true) => report.null_rule.mandatory_1[can_null] += 1,
                Some(false) => report.null_rule.mandatory_0[can_null] += 1,
                None => report.null_rule.mandatory_none[can_null] += 1,
            }
        }
    }
    report
}

fn print_report(report: &Report, samples: bool) {
    let n = &report.null_rule;
    println!(
        "    表：旧库有而 pdm 没有 {}，pdm 有而旧库没有 {}；表名只是大小写不同 {}；中文名不同 {}，注释不同 {}",
        report.count(Kind::MissingTable),
        report.count(Kind::ExtraTable),
        report.count(Kind::TableNameCase),
        report.count(Kind::TableNameZh),
        report.count(Kind::TableComment)
    );
    println!(
        "    字段：旧库有而 pdm 没有 {}，pdm 有而旧库没有 {}；字段名只是大小写不同 {}；中文名不同 {}，注释不同 {}",
        report.count(Kind::MissingField),
        report.count(Kind::ExtraField),
        report.count(Kind::FieldNameCase),
        report.count(Kind::FieldNameZh),
        report.count(Kind::FieldComment)
    );
    println!(
        "    类型只是大小写不同 {}，类型不同 {}，长度不同 {}，默认值不同 {}，顺序不同 {}，主键不同 {}；新程序的精度不对 {}，旧库的精度不对 {}",
        report.count(Kind::FieldTypeCase),
        report.count(Kind::FieldType),
        report.count(Kind::FieldLength),
        report.count(Kind::FieldDefault),
        report.count(Kind::FieldOrder),
        report.count(Kind::FieldPk),
        report.count(Kind::FieldPrecision),
        report.count(Kind::OldPrecision)
    );
    println!(
        "    存法上的差别：只是换行或制表符写法不同 {}，旧库把代码当中文名 {}，旧库里重复的字段行 {}",
        report.count(Kind::Whitespace),
        report.count(Kind::DescIsCode),
        report.count(Kind::OldDuplicate)
    );
    println!(
        "    可空的对应关系（括号里是旧库记成 1 的次数）：Mandatory=1 共 {}（{}），Mandatory=0 共 {}（{}），没有 Mandatory 共 {}（{}）",
        n.mandatory_1[0] + n.mandatory_1[1],
        n.mandatory_1[1],
        n.mandatory_0[0] + n.mandatory_0[1],
        n.mandatory_0[1],
        n.mandatory_none[0] + n.mandatory_none[1],
        n.mandatory_none[1]
    );
    if samples {
        for kind in KINDS {
            let diffs = &report.diffs[kind as usize];
            if diffs.count == 0 {
                continue;
            }
            println!("  ── {}：{} 处", kind.label(), diffs.count);
            for sample in &diffs.samples {
                println!("     {sample}");
            }
        }
    }
}

#[test]
#[ignore = "要用本机的 pdm 原件和验收数据，见文件开头的说明"]
fn m1_对账_旧库导入过的五个pdm() {
    init_logging();
    let info = read_tsv("PDM_INFO.tsv");
    let all_tables = read_tsv("TABLE_INFO.tsv");
    let all_fields = read_tsv("TABLE_FIELDS.tsv");
    let mut total = Report::new();
    for old in &info {
        let pdm_id = old.get(0);
        let file = old.get(1);
        let path = pdm_dir().join(file);
        let started = Instant::now();
        let model =
            parse_file(&path).unwrap_or_else(|e| panic!("{} 解析失败：{e}", path.display()));
        println!(
            "\n[{pdm_id}] {file}：{} 个表、{} 个视图、{} 个字段，解析 {:?}；目标库 {}",
            model
                .tables
                .iter()
                .filter(|t| t.kind == PdmKind::Table)
                .count(),
            model
                .tables
                .iter()
                .filter(|t| t.kind == PdmKind::View)
                .count(),
            model.tables.iter().map(|t| t.columns.len()).sum::<usize>(),
            started.elapsed(),
            model.target
        );
        let report = compare(pdm_id, file, &model, &all_tables, &all_fields);
        print_report(&report, false);
        total.add(report);
    }
    println!("\n===== 五个项目合计 =====");
    print_report(&total, true);

    // ---- 该是 0 的：少表、多表、中文名、长度、默认值、顺序、主键、精度
    for kind in [
        Kind::MissingTable,
        Kind::ExtraTable,
        Kind::TableNameZh,
        Kind::FieldNameZh,
        Kind::FieldLength,
        Kind::FieldDefault,
        Kind::FieldOrder,
        Kind::FieldPk,
        Kind::FieldPrecision,
    ] {
        assert_eq!(total.count(kind), 0, "{} 不该有", kind.label());
    }
    // ---- 已知的固定数目
    // 一个字段名里有换行：旧库原样存着，新程序压成一个空格
    assert_eq!(
        (
            total.count(Kind::MissingField),
            total.count(Kind::ExtraField)
        ),
        (1, 1),
        "少掉或多出来的字段不该是这两个以外的情况"
    );
    // 一个字段类型写了三行，新程序只取第一行（两个项目各一处）
    assert_eq!(
        total.count(Kind::FieldType),
        2,
        "类型不同只该是类型重复三行的那个字段"
    );
    // 表注释：TDICTIONARY、TSYSPARAMETER 在两个项目里各一处，都是旧工具里手工写的（附录 A）
    assert_eq!(
        total.count(Kind::TableComment),
        4,
        "表注释不同只该是附录 A 里手工写的那几条"
    );
    // 字段注释：交易中心三个手工写的（附录 A 第 3 到 5 行），
    // 加上 pdm 里有、旧库没有的四处（直销 3.0 三处、直销 3.8 一处）
    assert_eq!(
        total.count(Kind::FieldComment),
        7,
        "字段注释不同只该是附录 A 和 pdm 里多出来的那几条"
    );
    // 可空：pdm 里 Mandatory=1 的旧库全记成 1，其余的旧库都记成 0，没有 Mandatory=0 的写法
    let n = &total.null_rule;
    assert_eq!(n.mandatory_1[0], 0, "有 Mandatory=1 却被旧库记成 0 的");
    assert_eq!(
        n.mandatory_0,
        [0, 0],
        "pdm 里不该出现 Mandatory=0 的写法，出现了要对一下旧库怎么记的"
    );
    assert_eq!(n.mandatory_none[1], 0, "没有 Mandatory 却被旧库记成 1 的");
}

#[test]
#[ignore = "要用本机的 pdm 原件，见文件开头的说明"]
fn m1_其余xml文件的表和字段数() {
    init_logging();
    for (file, tables, fields, views) in APPENDIX_B {
        let path = pdm_dir().join(file);
        let started = Instant::now();
        let model =
            parse_file(&path).unwrap_or_else(|e| panic!("{} 解析失败：{e}", path.display()));
        let elapsed = started.elapsed();
        let real_tables = model
            .tables
            .iter()
            .filter(|t| t.kind == PdmKind::Table)
            .count();
        let real_views = model
            .tables
            .iter()
            .filter(|t| t.kind == PdmKind::View)
            .count();
        let real_fields: usize = model
            .tables
            .iter()
            .filter(|t| t.kind == PdmKind::Table)
            .map(|t| t.columns.len())
            .sum();
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        println!(
            "{file:<28} {:.1} MB  表 {real_tables}（应为 {tables}） 字段 {real_fields}（应为 {fields}） 视图 {real_views}（应为 {views}）  {:?}  PowerDesigner {}",
            size as f64 / 1048576.0,
            elapsed,
            model.designer_version
        );
        assert_eq!(
            (real_tables, real_fields, real_views),
            (tables, fields, views),
            "{file} 的数量和附录 B 不一样"
        );
        assert_eq!(
            model.stats.skipped_without_code, 0,
            "{file} 里有缺 Code 的对象被跳过"
        );
        // 交易中心那三个 pdm 内容相同：视图 TC_VACCOREQUESTDETAIL 里有 4 个列名各写了两遍，
        // 键唯一，只能留第一个。别的文件没有重名
        let expected_duplicates = if file.starts_with("TradeCenter") {
            4
        } else {
            0
        };
        assert_eq!(
            model.stats.skipped_duplicates, expected_duplicates,
            "{file} 里被跳过的重名对象数不对"
        );
    }
}

/// 最大的那个文件 1 秒内读完（设计方案第 6 节）。调试版不做这个要求
#[test]
#[ignore = "要用本机的 pdm 原件，见文件开头的说明"]
fn m1_最大的文件一秒内读完() {
    let path = pdm_dir().join("直销3.0.pdm");
    // 读三遍取最快的。这台机器上单次计时抖动很大（同样的活儿有时会慢十几倍），慢的那一遍不是程序的问题
    let mut took = Vec::new();
    let mut tables = 0;
    for _ in 0..3 {
        let started = Instant::now();
        let model =
            parse_file(&path).unwrap_or_else(|e| panic!("{} 解析失败：{e}", path.display()));
        took.push(started.elapsed());
        tables = model.tables.len();
    }
    let elapsed = took.iter().min().copied().unwrap();
    println!(
        "直销3.0.pdm（19 MB）解析用时，三遍里最快的一遍 {elapsed:?}（三遍是 {took:?}），{tables} 个对象"
    );
    if cfg!(debug_assertions) {
        println!("这是调试版的时间。发布版请用 --release 再跑一遍");
    } else {
        assert!(
            elapsed < Duration::from_secs(1),
            "19 MB 的文件解析用了 {elapsed:?}，超过 1 秒"
        );
    }
}

#[test]
#[ignore = "要用本机的 pdm 原件，见文件开头的说明"]
fn m1_二进制的pdm给出明确提示() {
    let path = pdm_dir().join("TradeCenter3.pdm");
    match parse_file(&path) {
        Err(PdmError::Binary) => println!("TradeCenter3.pdm：{}", PdmError::Binary),
        Err(e) => panic!("应该提示是二进制格式，实际报的是 {e:?}"),
        Ok(_) => panic!("二进制的 pdm 不应该解析成功"),
    }
}
