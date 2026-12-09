//! pdm 解析。
//!
//! 读 PowerDesigner 另存的 XML，规则见设计方案第 6 节。只在新建项目时解析一次。
//! 用 `quick_xml` 流式解析；遇到不认识的节点跳过并记日志，缺少 Code 的对象跳过。
//! 文件开头有 `PDM_DATA-MODEL_BIN` 的是二进制格式，直接报错提示另存为 XML。
//!
//! 读 XML 的过程在 [`xml`]；这里放结果的结构、文字的清洗规则和对外唯一的入口 [`parse`]。

mod xml;

use std::path::Path;

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};
use thiserror::Error;

/// 二进制格式的 pdm 开头有这串字，前面还有几个字节的文件头
const BINARY_MAGIC: &[u8] = b"PDM_DATA-MODEL_BIN";

/// 解析一个 pdm 文件。
pub fn parse_file(path: &Path) -> Result<PdmModel, PdmError> {
    let bytes = std::fs::read(path).map_err(|source| PdmError::Io {
        path: path.display().to_string(),
        source,
    })?;
    parse(&bytes, &path.display().to_string())
}

/// 解析 pdm 文件的内容。`source` 只用在报错的时候说明是哪个文件。
pub fn parse(bytes: &[u8], source: &str) -> Result<PdmModel, PdmError> {
    if has_binary_magic(bytes) {
        return Err(PdmError::Binary);
    }
    let text = decode(bytes)?;
    xml::parse(&text, source)
}

fn has_binary_magic(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(64)];
    head.windows(BINARY_MAGIC.len())
        .any(|window| window == BINARY_MAGIC)
}

/// 按 XML 声明里的编码把文件转成文字（设计方案第 6 节）。
/// UTF-16 靠开头的字节认出来，其余的编码看声明，没声明按 XML 的规定当 UTF-8。
/// 统一转成 UTF-8 再交给解析器，后面只用认一种编码
fn decode(bytes: &[u8]) -> Result<String, PdmError> {
    // UTF-16 认字节序：带 BOM 的看 BOM，不带的看零在哪一边（和 XML 规范的探测表一致）。
    // UTF-32 的开头和 UTF-16 一样，只能单独排掉
    let (encoding, name): (&'static Encoding, String) = match bytes.get(..4) {
        Some([0xFF, 0xFE, 0, 0]) | Some([0, 0, 0xFE, 0xFF]) => {
            return Err(PdmError::UnknownEncoding("UTF-32".into()));
        }
        Some([0xFF, 0xFE, ..]) => (UTF_16LE, "UTF-16 LE".into()),
        Some([0xFE, 0xFF, ..]) => (UTF_16BE, "UTF-16 BE".into()),
        Some([0, b'<', ..]) => (UTF_16BE, "UTF-16 BE".into()),
        Some([b'<', 0, ..]) => (UTF_16LE, "UTF-16 LE".into()),
        // 其余的编码前 128 个字节都和 ASCII 一样，声明读得出来
        _ => match xml::declared_encoding(bytes) {
            Some(declared) => match Encoding::for_label(declared.as_bytes()) {
                Some(encoding) => (encoding, declared),
                None => return Err(PdmError::UnknownEncoding(declared)),
            },
            None => (UTF_8, "UTF-8".into()),
        },
    };
    let (text, _, had_errors) = encoding.decode(bytes);
    if had_errors {
        return Err(PdmError::BadEncoding(name));
    }
    Ok(text.into_owned())
}

/// 一个 pdm 里的全部内容。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PdmModel {
    /// 模型的 Name
    pub name: String,
    /// 模型的 Code
    pub code: String,
    /// 文件头里记的目标库，例如 `ORACLE Version 11g`
    pub target: String,
    /// 文件头里记的 PowerDesigner 的版本，例如 `16.5.0.3982`
    pub designer_version: String,
    /// 表和视图，按文件里的顺序
    pub tables: Vec<PdmTable>,
    /// 解析时遇到过的情况，给界面和日志看
    pub stats: PdmStats,
}

/// 表还是视图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdmKind {
    Table,
    View,
}

/// pdm 里的一张表或视图。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdmTable {
    /// 原样保存的 Code
    pub name: String,
    /// 匹配用的键：Code 去掉首尾空白后转成大写
    pub key: String,
    pub kind: PdmKind,
    /// pdm 里的 Name
    pub name_zh: Option<String>,
    /// pdm 里的 Comment
    pub comment: Option<String>,
    /// 所在的物理图的名称。哪张图里都没有就是 `None`
    pub module: Option<String>,
    pub position: u32,
    pub columns: Vec<PdmColumn>,
}

/// pdm 里的一个字段。视图的字段也是它，只是可空、默认值和主键都是空的。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdmColumn {
    /// 原样保存的 Code
    pub name: String,
    /// 匹配用的键：Code 去掉首尾空白后转成大写
    pub key: String,
    /// pdm 里的 Name
    pub name_zh: Option<String>,
    /// pdm 里的 Comment
    pub comment: Option<String>,
    /// pdm 里的 DataType 的第一行，例如 `VARCHAR2(32)`、`number(16,2)`
    pub data_type: Option<String>,
    /// pdm 里的 Length
    pub length: Option<i64>,
    /// 精度：类型括号里的第一个数。字符类的类型括号里是长度，不算精度
    pub precision: Option<i64>,
    /// 小数位：类型括号里逗号后面的数
    pub scale: Option<i64>,
    /// pdm 里有 Mandatory 才有值：1 是必填，0 是可空。没有就是 `None`
    pub mandatory: Option<bool>,
    pub default_value: Option<String>,
    pub is_pk: bool,
    /// 在表里的顺序，从 1 开始
    pub position: u32,
}

/// 解析时遇到过的情况。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PdmStats {
    /// 缺少 Code、被跳过的对象数。表、视图、字段都算
    pub skipped_without_code: usize,
    /// 名字和前面的对象重复、被跳过的数
    pub skipped_duplicates: usize,
    /// 类型写了不止一行、只取了第一行的字段数
    pub dirty_data_type: usize,
    /// 名字里有换行或连续空白、被压成一个空格的对象数
    pub dirty_name: usize,
    /// 主键和物理图里引用的对象找不到的次数
    pub unresolved_refs: usize,
}

#[derive(Debug, Error)]
pub enum PdmError {
    #[error(
        "这是二进制格式的 pdm，读不了。请在 PowerDesigner 里打开它，选“另存为”，把保存类型选成 XML 后再打开"
    )]
    Binary,
    #[error("这个文件不是 pdm，也不是 XML。pdm 要用 PowerDesigner 另存为 XML 格式才能读")]
    NotXml,
    #[error("pdm 文件声明的是 {0} 编码，不认识。请在 PowerDesigner 里另存为 XML，编码选 UTF-8")]
    UnknownEncoding(String),
    #[error(
        "pdm 文件按 {0} 读不通，里面有不符合这个编码的内容。请在 PowerDesigner 里重新另存一次，编码选 UTF-8"
    )]
    BadEncoding(String),
    #[error("pdm 文件不是合法的 XML：{0}")]
    Xml(String),
    #[error("pdm 文件里没有数据模型，读不到表。可能是空的，或者不是 pdm")]
    NoModel,
    #[error("这个 pdm 里没有读到表和视图。要是表都放在包（Package）里，现在的版本还读不了包里的表")]
    NoTables,
    #[error("读不了文件“{path}”：{source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

/// 匹配用的键：去掉首尾空白后转成大写。pdm 层、结构层、备注层靠它对齐。
pub fn match_key(name: &str) -> String {
    name.trim().to_uppercase()
}

/// 表名、字段名这类代码。有的 pdm 里名字带了换行或者连续的空白，压成一个空格。
/// 第二个值说明有没有动过，动过的要记日志。
pub(crate) fn clean_code(text: &str) -> (String, bool) {
    let cleaned = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let changed = cleaned != text.trim();
    (cleaned, changed)
}

/// Name、Comment、默认值这类文字：去掉首尾空白，空的就是没有。中间的换行留着。
pub(crate) fn clean_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// 字段类型。有的 pdm 里同一个类型重复了好几行，只取第一行。
/// 第二个值说明是不是只取了第一行。
pub(crate) fn clean_data_type(text: &str) -> (Option<String>, bool) {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let first = lines.next();
    (first.map(str::to_string), lines.next().is_some())
}

/// 把类型拆成类型名和括号里的数字：`number(16,2)` 是（`NUMBER`，[16, 2]），
/// `VARCHAR2(18 CHAR)` 是（`VARCHAR2`，[18]），`DATE` 是（`DATE`，[]）。
///
/// pdm 里的类型文字有几 种脏写法，都要能读：
/// 后面带着 `null` 或 `not null`、逗号前面多一个空格、少了右括号，比如
/// `NUMBER(16,2)  null`、`NUMBER(16 ,2)`、`NUMBER(10,4`。
pub fn split_type(data_type: &str) -> (String, Vec<i64>) {
    let Some(open) = data_type.find('(') else {
        return (data_type.trim().to_uppercase(), Vec::new());
    };
    let rest = data_type[open + 1..].trim();
    // 少了右括号的，取到末尾
    let inner = rest.rfind(')').map_or(rest, |end| &rest[..end]);
    let args = inner
        .split(',')
        .filter_map(|part| leading_number(part.trim()))
        .collect();
    (data_type[..open].trim().to_uppercase(), args)
}

/// `18 CHAR` 这样带着后缀的，只取开头的数字
pub(crate) fn leading_number(text: &str) -> Option<i64> {
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// 精度和小数位。数字类的类型括号里是精度和小数位；字符类的类型括号里是长度，不算。
pub fn numeric_parts(data_type: &str) -> (Option<i64>, Option<i64>) {
    let (base, args) = split_type(data_type);
    if args.is_empty() || is_character_type(&base) {
        return (None, None);
    }
    (Some(args[0]), args.get(1).copied())
}

/// 括号里写的是长度而不是精度和小数位的类型
pub(crate) fn is_character_type(base: &str) -> bool {
    matches!(
        base,
        "CHAR"
            | "CHARACTER"
            | "CHAR VARYING"
            | "CHARACTER VARYING"
            | "VARCHAR"
            | "VARCHAR2"
            | "NCHAR"
            | "NCHAR VARYING"
            | "NVARCHAR"
            | "NVARCHAR2"
            | "TEXT"
            | "TINYTEXT"
            | "MEDIUMTEXT"
            | "LONGTEXT"
            | "CLOB"
            | "NCLOB"
            | "BINARY"
            | "VARBINARY"
            | "RAW"
            | "LONG RAW"
            | "BLOB"
            | "BIT"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 类型拆成类型名和括号里的数字() {
        assert_eq!(
            split_type("number(16,2)"),
            ("NUMBER".to_string(), vec![16, 2])
        );
        assert_eq!(
            split_type("VARCHAR2(18 CHAR)"),
            ("VARCHAR2".to_string(), vec![18])
        );
        assert_eq!(split_type(" DATE "), ("DATE".to_string(), vec![]));
        assert_eq!(
            split_type("NUMERIC(16,2)"),
            ("NUMERIC".to_string(), vec![16, 2])
        );
    }

    #[test]
    fn 类型文字的脏写法也能读() {
        // 真实的 pdm 里出现过的几种：后面带着 null、逗号前多一个空格、少了右括号
        assert_eq!(
            split_type("NUMBER(16,2)  null"),
            ("NUMBER".to_string(), vec![16, 2])
        );
        assert_eq!(
            split_type("NUMBER(16,2) not null"),
            ("NUMBER".to_string(), vec![16, 2])
        );
        assert_eq!(
            split_type("NUMBER(16 ,2)"),
            ("NUMBER".to_string(), vec![16, 2])
        );
        assert_eq!(
            split_type("NUMBER(10,4"),
            ("NUMBER".to_string(), vec![10, 4])
        );
        assert_eq!(numeric_parts("number(16,4"), (Some(16), Some(4)));
        assert_eq!(numeric_parts("NUMBER(16,2)  null"), (Some(16), Some(2)));
    }

    #[test]
    fn 精度只算数字类的类型() {
        assert_eq!(numeric_parts("NUMBER(16,2)"), (Some(16), Some(2)));
        assert_eq!(numeric_parts("NUMBER(11)"), (Some(11), None));
        assert_eq!(numeric_parts("NUMBER"), (None, None));
        // 字符类的括号里是长度，不能当成精度
        assert_eq!(numeric_parts("VARCHAR2(32)"), (None, None));
        assert_eq!(numeric_parts("CHAR(1)"), (None, None));
    }

    #[test]
    fn 文字清洗的几种情况() {
        assert_eq!(clean_code("  VC_NAME  "), ("VC_NAME".to_string(), false));
        // 名字里的换行压成一个空格
        assert_eq!(
            clean_code("VC_\nNAME\t X"),
            ("VC_ NAME X".to_string(), true)
        );
        assert_eq!(
            clean_text("  说明\n第二行 "),
            Some("说明\n第二行".to_string())
        );
        assert_eq!(clean_text(" \n "), None);
        // 类型重复了三行，只取第一行
        let (data_type, dirty) = clean_data_type("VARCHAR2(6)\nVARCHAR2(6)\n\nVARCHAR2(6)\n");
        assert_eq!(data_type.as_deref(), Some("VARCHAR2(6)"));
        assert!(dirty);
        assert_eq!(clean_data_type("DATE"), (Some("DATE".to_string()), false));
    }

    #[test]
    fn 匹配键去空白并转大写() {
        assert_eq!(match_key("  tc_user "), "TC_USER");
        assert_eq!(match_key("TC_TUSER"), "TC_TUSER");
    }

    #[test]
    fn 从声明里取编码() {
        assert_eq!(
            xml::declared_encoding(b"<?xml version=\"1.0\" encoding=\"GBK\"?>").as_deref(),
            Some("GBK")
        );
        assert_eq!(
            xml::declared_encoding(b"  \n<?xml version=\"1.0\" encoding='utf-8'?>").as_deref(),
            Some("utf-8")
        );
        // 没有声明，或者声明里没写编码
        assert_eq!(xml::declared_encoding(b"<Model/>"), None);
        assert_eq!(xml::declared_encoding(b"<?xml version=\"1.0\"?>"), None);
        // 声明在注释里不算
        assert_eq!(
            xml::declared_encoding(b"<!-- <?xml encoding=\"GBK\"?> --><Model/>"),
            None
        );
    }

    #[test]
    fn 二进制和非xml的文件给出明确的提示() {
        let mut binary = vec![0x60, 0xF7, 0x5B, 0xD6, 0x0D];
        binary.extend_from_slice(BINARY_MAGIC);
        binary.extend_from_slice(&[0, 12, b'1', b'5']);
        assert!(matches!(parse(&binary, "x.pdm"), Err(PdmError::Binary)));

        assert!(matches!(
            parse(b"not xml at all", "x.pdm"),
            Err(PdmError::NotXml)
        ));
        // 开始和结束的标签对不上
        assert!(matches!(
            parse(b"<o:Model><a:Name>x</a:Code></o:Model>", "x.pdm"),
            Err(PdmError::Xml(_))
        ));
        // 合法的 XML，但里面没有数据模型
        assert!(matches!(parse(b"<a/>", "x.pdm"), Err(PdmError::NoModel)));
    }

    #[test]
    fn 带bom的utf16先转成utf8() {
        let utf16le: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain(
                "<o:Model></o:Model>"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes),
            )
            .collect();
        let model = parse(&utf16le, "x.pdm").expect("带 BOM 的 UTF-16 应该能读");
        assert!(model.tables.is_empty());
    }

    #[test]
    fn 按声明里的编码读() {
        // 声明成 GBK：用 GBK 把中文名编进去，读出来应该还是那几个字
        let (name, _, _) = encoding_rs::GBK.encode("客户信息表");
        let mut gbk = b"<?xml version=\"1.0\" encoding=\"GBK\"?><o:Model><a:Name>".to_vec();
        gbk.extend_from_slice(&name);
        gbk.extend_from_slice(b"</a:Name></o:Model>");
        let model = parse(&gbk, "x.pdm").expect("声明成 GBK 的应该按 GBK 读");
        assert_eq!(model.name, "客户信息表");

        // 没带 BOM 的 UTF-16：开头两个字节的零在哪一边就是哪种字节序
        let be: Vec<u8> = "<o:Model></o:Model>"
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();
        assert!(
            parse(&be, "x.pdm")
                .expect("不带 BOM 的 UTF-16 BE 应该能读")
                .tables
                .is_empty()
        );

        // 读不通的、不认识的，都要说清楚是哪种编码
        let broken = b"<?xml version=\"1.0\" encoding=\"GBK\"?><o:Model>\xFF\xFF</o:Model>";
        assert!(
            matches!(parse(broken, "x.pdm"), Err(PdmError::BadEncoding(name)) if name == "GBK")
        );
        let bad_utf8 = b"<o:Model>\xE4\xB8</o:Model>";
        assert!(
            matches!(parse(bad_utf8, "x.pdm"), Err(PdmError::BadEncoding(name)) if name == "UTF-8")
        );
        let odd = [0xFF, 0xFE, 0x3C, 0x00, 0x61];
        assert!(
            matches!(parse(&odd, "x.pdm"), Err(PdmError::BadEncoding(name)) if name == "UTF-16 LE")
        );
        let unknown = b"<?xml version=\"1.0\" encoding=\"no-such-charset\"?><o:Model/>";
        assert!(
            matches!(parse(unknown, "x.pdm"), Err(PdmError::UnknownEncoding(name)) if name == "no-such-charset")
        );
        assert!(
            matches!(parse(&[0, 0, 0xFE, 0xFF, 0, 0x3C], "x.pdm"), Err(PdmError::UnknownEncoding(name)) if name == "UTF-32")
        );
    }
}
