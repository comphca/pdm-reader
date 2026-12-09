//! 比对项（设计方案 5.3）。
//!
//! 比对的结果只用来给表打“新增”“变更”的角标，以及同步完成后的汇总数字。
//! 每个比对项是一个独立的检查。现在只有“字段长度”一项，类型、精度和小数位、可空、默认值、主键
//! 都预留着：以后要加哪一项，就实现那个检查并加进 [`ITEMS`]，不影响其他部分。
//!
//! 第一版不比对类型名：类型名写法不同不算变更，比如 pdm 里的 `VARCHAR(18)` 和库里的 `VARCHAR2`。

use std::collections::BTreeMap;

use crate::dictionary::Column;

/// 一个比对项。`settings.json` 的 `compare` 里记的是它的编号
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareItem {
    /// 字段长度
    Length,
}

/// 界面上列出来的一项
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemInfo {
    /// `settings.json` 里的编号
    pub id: &'static str,
    pub label: &'static str,
    /// 现在能不能用。不能用的在界面上是灰的，标着“已经预留”
    pub available: bool,
}

/// 界面上的那一组勾选框，顺序就是显示的顺序
pub const ITEMS: &[ItemInfo] = &[
    ItemInfo {
        id: "length",
        label: "字段长度",
        available: true,
    },
    ItemInfo {
        id: "type",
        label: "类型",
        available: false,
    },
    ItemInfo {
        id: "precision",
        label: "精度和小数位",
        available: false,
    },
    ItemInfo {
        id: "nullable",
        label: "可空",
        available: false,
    },
    ItemInfo {
        id: "default",
        label: "默认值",
        available: false,
    },
    ItemInfo {
        id: "pk",
        label: "主键",
        available: false,
    },
];

impl CompareItem {
    /// 从 `settings.json` 里的编号找比对项。不认识的、还没做的都不算
    pub fn from_id(id: &str) -> Option<Self> {
        (id == "length").then_some(Self::Length)
    }
}

/// 把 `settings.json` 里的编号变成比对项
pub fn parse(ids: &[String]) -> Vec<CompareItem> {
    ids.iter()
        .filter_map(|id| CompareItem::from_id(id))
        .collect()
}

/// 要比的种类。只有字符和数值两种要比；整数、日期时间、大对象都不比
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Category {
    Char,
    Numeric,
}

/// 比长度时要看的几个数。pdm 层和结构层的字段存法不一样，都先变成这个再比
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    category: Option<Category>,
    /// 字符类型的长度，也就是类型后面括号里的数字
    length: Option<i64>,
    precision: Option<i64>,
    scale: Option<i64>,
}

impl Shape {
    /// pdm 层的字段：类型是写好的文字（`VARCHAR2(18)`），长度是括号里的第一个数字
    pub fn pdm(
        data_type: Option<&str>,
        length: Option<i64>,
        precision: Option<i64>,
        scale: Option<i64>,
    ) -> Self {
        let category = data_type
            .and_then(|text| text.split('(').next())
            .map(category)
            .unwrap_or(None);
        Shape {
            category,
            length,
            precision,
            scale,
        }
    }

    /// 结构层的字段和这次从库里读到的字段：类型名和几个数是分开存的
    pub fn db(
        data_type: &str,
        char_length: Option<i64>,
        precision: Option<i64>,
        scale: Option<i64>,
    ) -> Self {
        Shape {
            category: category(data_type),
            length: char_length,
            precision,
            scale,
        }
    }
}

fn category(base: &str) -> Option<Category> {
    match base.trim().to_ascii_uppercase().as_str() {
        // 不看 CHAR、BYTE 这些后缀，它们在括号里面，到不了这里
        "VARCHAR2" | "VARCHAR" | "NVARCHAR2" | "NVARCHAR" | "CHAR" | "NCHAR" | "CHARACTER" => {
            Some(Category::Char)
        }
        "NUMBER" | "DECIMAL" | "NUMERIC" | "DEC" => Some(Category::Numeric),
        _ => None,
    }
}

/// 一个字段的长度是不是变了。两边有一边没法比（不是字符或数值类型、没写长度）就不算变
pub fn length_changed(old: Shape, new: Shape) -> bool {
    // 类型换了种类（比如字符变成数值）是类型的事，类型不比对，所以不算长度变更
    let Some(kind) = old.category else {
        return false;
    };
    if new.category != Some(kind) {
        return false;
    }
    let differs = |a: Option<i64>, b: Option<i64>| matches!((a, b), (Some(a), Some(b)) if a != b);
    match kind {
        // 只比括号里的数字。没写数字的那一边不比
        Category::Char => differs(old.length, new.length),
        // 比精度和小数位。哪一边没写，那一位就不比
        Category::Numeric => differs(old.precision, new.precision) || differs(old.scale, new.scale),
    }
}

/// 一张表原来的样子：每个字段的长度信息，按键排好
pub type TableShape = BTreeMap<String, Shape>;

/// 一张表和原来比的结果。新增、删除的字段每次都会标记，不依赖比对项
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableChange {
    /// 上次没有、这次多出来的字段数
    pub added: usize,
    /// 上次有、这次没了的字段数。它们会被标成“库中不存在”
    pub removed: usize,
    /// 比对出来的变更数，按打开的比对项数
    pub changed: usize,
}

impl TableChange {
    pub fn is_changed(&self) -> bool {
        self.added > 0 || self.removed > 0 || self.changed > 0
    }

    /// 角标和汇总上显示的说明，例如“新增 2 个字段、删除 1 个字段、1 个字段长度变更”。
    /// 没有变化时是空串
    pub fn note(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.added > 0 {
            parts.push(format!("新增 {} 个字段", self.added));
        }
        if self.removed > 0 {
            parts.push(format!("删除 {} 个字段", self.removed));
        }
        if self.changed > 0 {
            parts.push(format!("{} 个字段长度变更", self.changed));
        }
        parts.join("、")
    }
}

/// 比一张表：这次读到的字段和原来的比。
/// `old` 是原来的字段（上次保存的结构层，或者第一次同步时的 pdm 层），没有这张表时是 `None`
pub fn compare_table(
    old: Option<&TableShape>,
    table: &[Column],
    compare: &[CompareItem],
) -> TableChange {
    let mut change = TableChange::default();
    let Some(old) = old else {
        return change;
    };
    let check_length = compare.contains(&CompareItem::Length);
    let mut new_keys = std::collections::HashSet::with_capacity(table.len());
    for column in table {
        let key = crate::pdm::match_key(&column.name);
        new_keys.insert(key.clone());
        match old.get(&key) {
            None => change.added += 1,
            Some(old_shape) if check_length => {
                let new = Shape::db(
                    &column.data_type,
                    column.char_length,
                    column.numeric_precision,
                    column.numeric_scale,
                );
                if length_changed(*old_shape, new) {
                    change.changed += 1;
                }
            }
            Some(_) => {}
        }
    }
    change.removed = old.keys().filter(|key| !new_keys.contains(*key)).count();
    change
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 字符类型只比括号里的数字() {
        let same = |old: Shape, new: Shape| !length_changed(old, new);
        // VARCHAR2(18)、VARCHAR2(18 CHAR)、VARCHAR2(18 BYTE)、VARCHAR(18) 和库里的 VARCHAR2 都是一样的
        for text in [
            "VARCHAR2(18)",
            "VARCHAR2(18 CHAR)",
            "VARCHAR2(18 BYTE)",
            "VARCHAR(18)",
        ] {
            assert!(
                same(
                    Shape::pdm(Some(text), Some(18), None, None),
                    Shape::db("VARCHAR2", Some(18), None, None)
                ),
                "{text}"
            );
        }
        assert!(length_changed(
            Shape::pdm(Some("VARCHAR2(18)"), Some(18), None, None),
            Shape::db("VARCHAR2", Some(32), None, None)
        ));
        // 没写长度的不比
        assert!(same(
            Shape::pdm(Some("VARCHAR2"), None, None, None),
            Shape::db("VARCHAR2", Some(32), None, None)
        ));
        assert!(same(
            Shape::pdm(Some("VARCHAR2(18)"), Some(18), None, None),
            Shape::db("VARCHAR2", None, None, None)
        ));
    }

    #[test]
    fn 数值类型比精度和小数位() {
        // NUMBER(10,2)、DECIMAL(10,2)、NUMERIC(10,2) 看成同一种类型
        for (text, precision, scale) in [
            ("NUMBER(10,2)", 10, 2),
            ("DECIMAL(10,2)", 10, 2),
            ("NUMERIC(10,2)", 10, 2),
        ] {
            assert!(!length_changed(
                Shape::pdm(Some(text), Some(10), Some(precision), Some(scale)),
                Shape::db("decimal", None, Some(10), Some(2))
            ));
        }
        assert!(length_changed(
            Shape::pdm(Some("NUMBER(10,2)"), Some(10), Some(10), Some(2)),
            Shape::db("NUMBER", None, Some(12), Some(2))
        ));
        assert!(length_changed(
            Shape::pdm(Some("NUMBER(10,2)"), Some(10), Some(10), Some(2)),
            Shape::db("NUMBER", None, Some(10), Some(4))
        ));
        // 有一边没写精度和小数位的，那一位就不比
        assert!(!length_changed(
            Shape::pdm(Some("NUMBER"), None, None, None),
            Shape::db("NUMBER", None, Some(38), Some(0))
        ));
        // 只写了精度没写小数位：比精度，不比小数位
        assert!(!length_changed(
            Shape::pdm(Some("DECIMAL(16)"), Some(16), Some(16), None),
            Shape::db("decimal", None, Some(16), Some(0))
        ));
        assert!(length_changed(
            Shape::pdm(Some("DECIMAL(16)"), Some(16), Some(16), None),
            Shape::db("decimal", None, Some(18), Some(0))
        ));
    }

    #[test]
    fn 整数日期时间大对象和换了种类的不比() {
        let no = |old: Shape, new: Shape| !length_changed(old, new);
        // INT、INTEGER 不比长度
        assert!(no(
            Shape::pdm(Some("INT"), None, None, None),
            Shape::db("int", None, Some(10), Some(0))
        ));
        assert!(no(
            Shape::pdm(Some("INTEGER"), Some(10), Some(10), Some(0)),
            Shape::db("bigint", None, Some(20), Some(0))
        ));
        // 日期、时间、大对象不比
        assert!(no(
            Shape::pdm(Some("DATETIME"), None, None, None),
            Shape::db("date", None, None, None)
        ));
        assert!(no(
            Shape::pdm(Some("TEXT"), Some(10), None, None),
            Shape::db("text", Some(65535), None, None)
        ));
        // 字符变成了数值：类型不比对，也不算长度变更
        assert!(no(
            Shape::pdm(Some("VARCHAR2(18)"), Some(18), None, None),
            Shape::db("NUMBER", None, Some(18), None)
        ));
        // 类型没写出来的也没法比
        assert!(no(
            Shape::pdm(None, Some(18), None, None),
            Shape::db("VARCHAR2", Some(18), None, None)
        ));
    }

    fn column(name: &str, data_type: &str, char_length: Option<i64>) -> Column {
        Column {
            name: name.into(),
            data_type: data_type.into(),
            char_length,
            byte_length: None,
            numeric_precision: None,
            numeric_scale: None,
            nullable: true,
            default_value: None,
            is_pk: false,
            comment: None,
            position: 1,
        }
    }

    fn old_shape(data_type: &str, length: Option<i64>) -> Shape {
        Shape::db(data_type, length, None, None)
    }

    #[test]
    fn 比一张表_新增删除和长度变更() {
        let old: TableShape = BTreeMap::from([
            ("C_ID".to_string(), old_shape("NUMBER", None)),
            ("C_NAME".to_string(), old_shape("VARCHAR2", Some(18))),
            ("C_OLD".to_string(), old_shape("DATE", None)),
        ]);
        let table = [
            column("c_id", "NUMBER", None),
            column("C_NAME", "VARCHAR2", Some(32)),
            column("C_NEW", "VARCHAR2", Some(10)),
        ];
        let change = compare_table(Some(&old), &table, &[CompareItem::Length]);
        assert_eq!(
            change,
            TableChange {
                added: 1,
                removed: 1,
                changed: 1
            }
        );
        assert!(change.is_changed());
        assert_eq!(
            change.note(),
            "新增 1 个字段、删除 1 个字段、1 个字段长度变更"
        );

        // 关掉比对项就只剩新增和删除
        let change = compare_table(Some(&old), &table, &[]);
        assert_eq!(change.changed, 0);
        assert_eq!(change.note(), "新增 1 个字段、删除 1 个字段");

        // 完全一样
        let same = [
            column("C_ID", "NUMBER", None),
            column("C_NAME", "VARCHAR2", Some(18)),
            column("C_OLD", "DATE", None),
        ];
        let change = compare_table(Some(&old), &same, &[CompareItem::Length]);
        assert!(!change.is_changed());
        assert_eq!(change.note(), "");

        // 上次没有这张表：不算变更，它算“新增”
        assert!(!compare_table(None, &table, &[CompareItem::Length]).is_changed());
    }

    #[test]
    fn 设置里的编号变成比对项() {
        assert_eq!(
            parse(&["length".to_string(), "type".to_string(), "别的".to_string()]),
            [CompareItem::Length]
        );
        assert_eq!(parse(&[]), []);
        assert_eq!(ITEMS.iter().filter(|item| item.available).count(), 1);
    }
}
