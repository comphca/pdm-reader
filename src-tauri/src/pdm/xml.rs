//! 用 quick-xml 流式读 pdm 的 XML。
//!
//! 文件里绝大多数节点用不上（图形样式、选项文本、SQL 语句），所以按层级只认要读的那几种，
//! 其余整段跳过、不占内存。对象靠 Id 标识，主键和物理图里用 Ref 引用它们；
//! 物理图在文件里排在表的前面，所以先原样收齐，读完了再对上号。

use std::collections::{HashMap, HashSet};

use quick_xml::Reader;
use quick_xml::events::{BytesRef, BytesStart, Event};

use super::{
    PdmColumn, PdmError, PdmKind, PdmModel, PdmStats, PdmTable, clean_code, clean_data_type,
    clean_text, leading_number, match_key, numeric_parts, split_type,
};

const MODEL: &str = "o:Model";

pub(super) fn parse(text: &str, source: &str) -> Result<PdmModel, PdmError> {
    if !text.trim_start().starts_with('<') {
        return Err(PdmError::NotXml);
    }
    let mut reader = Reader::from_reader(text.as_bytes());
    // 首尾的空白留着自己去：quick-xml 的自动修剪会把实体引用两边的空格修掉，比如“A &amp; B”
    reader.config_mut().trim_text(false);
    let mut state = State::default();
    loop {
        let event = reader.read_event().map_err(|e| {
            // quick-xml 只给出错处的字节偏移，换算成第几行，好找
            PdmError::Xml(format!(
                "{e}（大约在第 {} 行）",
                line_number(text, reader.error_position())
            ))
        })?;
        match event {
            Event::Eof => break,
            Event::Start(e) => state.start(e),
            Event::Empty(e) => state.empty(&e),
            Event::End(_) => state.end(),
            Event::Text(t) => state.push_text(&t.xml10_content()),
            Event::CData(c) => state.push_text(&c.xml10_content()),
            Event::GeneralRef(reference) => state.push_text(&resolve_reference(&reference)?),
            // 编码在转成文字的时候已经按声明处理过了（见 mod 里的 decode），这里不用再看
            Event::Decl(_) => {}
            Event::PI(pi) => {
                // 文件头第二行记着目标库和 PowerDesigner 的版本
                if pi.target() == "PowerDesigner" {
                    state.read_header(pi.content());
                }
            }
            Event::Comment(_) | Event::DocType(_) => {}
        }
    }
    state.finish(source)
}

/// 从文件开头的 `<?xml … encoding="…"?>` 里取出编码的名字。没有声明，或者声明里没写编码，返回 `None`。
/// 调用之前文件还没有转成文字，所以直接读字节
pub(super) fn declared_encoding(bytes: &[u8]) -> Option<String> {
    // 声明在文件最前面，只看开头这一小段就够了
    let head = &bytes[..bytes.len().min(200)];
    let mut reader = Reader::from_reader(head);
    reader.config_mut().trim_text(false);
    loop {
        match reader.read_event() {
            // 声明前面允许有空白
            Ok(Event::Text(t)) if t.xml10_content().trim().is_empty() => continue,
            Ok(Event::Decl(decl)) => {
                return decl.encoding()?.ok().map(|name| name.into_owned());
            }
            _ => return None,
        }
    }
}

/// 字节偏移换算成第几行，从 1 开始。偏移落在多字节字符中间或者越界了也不会出错
fn line_number(text: &str, offset: u64) -> usize {
    let offset = (offset as usize).min(text.len());
    let offset = if text.is_char_boundary(offset) {
        offset
    } else {
        0
    };
    text[..offset].matches('\n').count() + 1
}

/// 文本里的实体引用：`&#39;` 这样的字符引用和 `&amp;` 这样的预定义实体。
/// 别的实体 XML 里没有定义，原样留着。
fn resolve_reference(reference: &BytesRef) -> Result<String, PdmError> {
    match reference.resolve_char_ref() {
        Ok(Some(ch)) => Ok(ch.to_string()),
        Ok(None) => Ok(match reference.as_ref() {
            "amp" => "&".into(),
            "lt" => "<".into(),
            "gt" => ">".into(),
            "quot" => "\"".into(),
            "apos" => "'".into(),
            other => {
                tracing::warn!(reference = other, "pdm 里有不认识的实体引用，原样保留");
                format!("&{other};")
            }
        }),
        Err(e) => Err(PdmError::Xml(e.to_string())),
    }
}

/// 从 `<?PowerDesigner ...?>` 的内容里取一个字段。字段之间用空格分开，值在双引号里
fn pi_field(content: &str, key: &str) -> String {
    let pattern = format!("{key}=\"");
    let mut from = 0;
    while let Some(at) = content[from..].find(&pattern) {
        let start = from + at;
        // 字段名前面必须是空格，免得“Target=”匹配到别的以 Target 结尾的字段
        if start == 0 || content.as_bytes()[start - 1] == b' ' {
            let value_start = start + pattern.len();
            let end = content[value_start..]
                .find('"')
                .map_or(content.len(), |i| value_start + i);
            return content[value_start..end].to_string();
        }
        from = start + pattern.len();
    }
    String::new()
}

/// 取元素上的一个属性，比如 Id 或 Ref
fn attribute<'e, 'i>(e: &'e BytesStart<'i>, name: &str) -> Option<String> {
    e.attributes()
        .with_checks(false)
        .flatten()
        .find(|a| a.key.as_ref() == name)
        .map(|a| a.value.to_string())
}

/// 要读的属性。读完了写回上一层的对象。
#[derive(Clone, Copy)]
enum Attr {
    Code,
    Name,
    Comment,
    DataType,
    Length,
    Mandatory,
    DefaultValue,
}

/// 要读的集合。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Coll {
    Tables,
    Views,
    Diagrams,
    Symbols,
    /// 物理图里图形符号指向的对象
    SymbolObject,
    Columns,
    ViewColumns,
    Keys,
    KeyColumns,
    PrimaryKey,
}

/// 解析到某一刻所在的层级。栈顶就是当前所在的节点。
enum Frame {
    Model,
    Attr(Attr),
    Coll(Coll),
    Table(RawTable),
    Column(RawColumn),
    Key(RawKey),
    Diagram(RawDiagram),
    TableSymbol,
    /// 不读的节点。记着它下面开了几层，走到自己的结束标签再出来
    Skip(usize),
}

struct RawTable {
    id: String,
    kind: PdmKind,
    code: Option<String>,
    name: Option<String>,
    comment: Option<String>,
    columns: Vec<RawColumn>,
    keys: Vec<RawKey>,
    /// 主键那个 Key 的 Id
    primary: Option<String>,
}

impl RawTable {
    fn new(e: &BytesStart, kind: PdmKind) -> Self {
        RawTable {
            id: attribute(e, "Id").unwrap_or_default(),
            kind,
            code: None,
            name: None,
            comment: None,
            columns: Vec::new(),
            keys: Vec::new(),
            primary: None,
        }
    }
}

#[derive(Default)]
struct RawColumn {
    id: String,
    code: Option<String>,
    name: Option<String>,
    comment: Option<String>,
    data_type: Option<String>,
    length: Option<String>,
    mandatory: Option<String>,
    default_value: Option<String>,
}

struct RawKey {
    id: String,
    column_refs: Vec<String>,
}

struct RawDiagram {
    name: Option<String>,
    code: Option<String>,
    table_refs: Vec<String>,
}

#[derive(Default)]
struct State {
    stack: Vec<Frame>,
    /// 正在读的属性的文字
    text: String,
    saw_model: bool,
    model_name: String,
    model_code: String,
    target: String,
    designer_version: String,
    tables: Vec<RawTable>,
    diagrams: Vec<RawDiagram>,
    /// 跳过的节点的名字，读完记一条日志
    skipped_tags: HashSet<String>,
}

impl State {
    fn start(&mut self, e: BytesStart) {
        let name = e.name();
        let name = name.as_ref();
        // 引用别的对象的空节点（比如 <o:Column Ref="o1110"/>）：内容就是 Ref，不用往下读
        if self.record_reference(name, &e) {
            self.stack.push(Frame::Skip(0));
            return;
        }
        if let Some(Frame::Skip(depth)) = self.stack.last_mut() {
            // 数据模型包在根对象里，根对象本身不读，所以模型可能开在一个跳过的节点下面
            if name == MODEL && !self.saw_model {
                self.saw_model = true;
                self.stack.push(Frame::Model);
            } else {
                *depth += 1;
            }
            return;
        }
        let (frame, skipped) = self.next_frame(name, &e);
        if matches!(frame, Frame::Model) {
            self.saw_model = true;
        }
        self.stack.push(frame);
        if skipped {
            self.skipped_tags.insert(name.to_string());
        }
    }

    fn empty(&mut self, e: &BytesStart) {
        let name = e.name();
        self.record_reference(name.as_ref(), e);
    }

    fn end(&mut self) {
        match self.stack.pop() {
            Some(Frame::Skip(0)) => {}
            Some(Frame::Skip(depth)) => self.stack.push(Frame::Skip(depth - 1)),
            Some(Frame::Attr(attr)) => {
                let text = std::mem::take(&mut self.text);
                self.assign(attr, text);
            }
            Some(Frame::Column(column)) => {
                if let Some(table) = self.table_owner() {
                    table.columns.push(column);
                }
            }
            Some(Frame::Key(key)) => {
                if let Some(table) = self.table_owner() {
                    table.keys.push(key);
                }
            }
            Some(Frame::Table(table)) => self.tables.push(table),
            Some(Frame::Diagram(diagram)) => self.diagrams.push(diagram),
            Some(Frame::Model | Frame::Coll(_) | Frame::TableSymbol) | None => {}
        }
    }

    /// 字段和 Key 读完了要挂到表上。它们的上一层是放它们的集合，再上一层才是表。
    fn table_owner(&mut self) -> Option<&mut RawTable> {
        let at = self.stack.len().checked_sub(2)?;
        match self.stack.get_mut(at)? {
            Frame::Table(table) => Some(table),
            _ => None,
        }
    }

    fn push_text(&mut self, text: &str) {
        if matches!(self.stack.last(), Some(Frame::Attr(_))) {
            self.text.push_str(text);
        }
    }

    /// 现在所在的集合
    fn inside(&self, coll: Coll) -> bool {
        matches!(self.stack.last(), Some(Frame::Coll(current)) if *current == coll)
    }

    /// 往下数第 index 层的对象（1 就是栈顶）
    fn owner(&mut self, index: usize) -> Option<&mut Frame> {
        let at = self.stack.len().checked_sub(index)?;
        self.stack.get_mut(at)
    }

    /// 引用别的对象的节点：记下引用，返回 true。不是这种节点返回 false。
    fn record_reference(&mut self, name: &str, e: &BytesStart) -> bool {
        let in_key_columns = self.inside(Coll::KeyColumns);
        let in_primary_key = self.inside(Coll::PrimaryKey);
        let in_symbol_object = self.inside(Coll::SymbolObject);
        if in_key_columns && name == "o:Column" {
            if let Some(reference) = attribute(e, "Ref")
                && let Some(Frame::Key(key)) = self.owner(2)
            {
                key.column_refs.push(reference);
            }
            true
        } else if in_primary_key && name == "o:Key" {
            if let Some(Frame::Table(table)) = self.owner(2) {
                table.primary = attribute(e, "Ref");
            }
            true
        } else if in_symbol_object && name == "o:Table" {
            // 从上往下：这个引用、c:Object、o:TableSymbol、c:Symbols，第 4 层才是物理图
            if let Some(reference) = attribute(e, "Ref")
                && let Some(Frame::Diagram(diagram)) = self.owner(4)
            {
                diagram.table_refs.push(reference);
            }
            true
        } else {
            false
        }
    }

    /// 现在的节点下面开了 `name` 这个节点，该进到哪一层。第二个值说明这个节点是不是不读、整段跳过的。
    fn next_frame(&self, name: &str, e: &BytesStart) -> (Frame, bool) {
        let skip = (Frame::Skip(0), true);
        match self.stack.last() {
            None => {
                if name == MODEL {
                    (Frame::Model, false)
                } else {
                    skip
                }
            }
            Some(Frame::Model) => match name {
                "a:Name" => (Frame::Attr(Attr::Name), false),
                "a:Code" => (Frame::Attr(Attr::Code), false),
                "c:Tables" => (Frame::Coll(Coll::Tables), false),
                "c:Views" => (Frame::Coll(Coll::Views), false),
                "c:PhysicalDiagrams" => (Frame::Coll(Coll::Diagrams), false),
                _ => skip,
            },
            // 属性下面只有文字。真有别的节点，那是没见过的写法，不读
            Some(Frame::Attr(_)) => (Frame::Skip(0), false),
            Some(Frame::Coll(coll)) => match (*coll, name) {
                (Coll::Tables, "o:Table") => {
                    (Frame::Table(RawTable::new(e, PdmKind::Table)), false)
                }
                (Coll::Views, "o:View") => (Frame::Table(RawTable::new(e, PdmKind::View)), false),
                (Coll::Diagrams, "o:PhysicalDiagram") => (
                    Frame::Diagram(RawDiagram {
                        name: None,
                        code: None,
                        table_refs: Vec::new(),
                    }),
                    false,
                ),
                (Coll::Columns, "o:Column") | (Coll::ViewColumns, "o:ViewColumn") => (
                    Frame::Column(RawColumn {
                        id: attribute(e, "Id").unwrap_or_default(),
                        ..RawColumn::default()
                    }),
                    false,
                ),
                (Coll::Keys, "o:Key") => (
                    Frame::Key(RawKey {
                        id: attribute(e, "Id").unwrap_or_default(),
                        column_refs: Vec::new(),
                    }),
                    false,
                ),
                (Coll::Symbols, "o:TableSymbol") => (Frame::TableSymbol, false),
                _ => skip,
            },
            Some(Frame::Table(table)) => match name {
                "a:Code" => (Frame::Attr(Attr::Code), false),
                "a:Name" => (Frame::Attr(Attr::Name), false),
                "a:Comment" => (Frame::Attr(Attr::Comment), false),
                "c:Columns" => {
                    if table.kind == PdmKind::Table {
                        (Frame::Coll(Coll::Columns), false)
                    } else {
                        (Frame::Coll(Coll::ViewColumns), false)
                    }
                }
                "c:Keys" => (Frame::Coll(Coll::Keys), false),
                "c:PrimaryKey" => (Frame::Coll(Coll::PrimaryKey), false),
                _ => skip,
            },
            Some(Frame::Column(_)) => match name {
                "a:Code" => (Frame::Attr(Attr::Code), false),
                "a:Name" => (Frame::Attr(Attr::Name), false),
                "a:Comment" => (Frame::Attr(Attr::Comment), false),
                "a:DataType" => (Frame::Attr(Attr::DataType), false),
                "a:Length" => (Frame::Attr(Attr::Length), false),
                "a:Mandatory" => (Frame::Attr(Attr::Mandatory), false),
                "a:DefaultValue" => (Frame::Attr(Attr::DefaultValue), false),
                _ => skip,
            },
            Some(Frame::Key(_)) => match name {
                "c:Key.Columns" => (Frame::Coll(Coll::KeyColumns), false),
                _ => skip,
            },
            Some(Frame::Diagram(_)) => match name {
                "a:Name" => (Frame::Attr(Attr::Name), false),
                "a:Code" => (Frame::Attr(Attr::Code), false),
                "c:Symbols" => (Frame::Coll(Coll::Symbols), false),
                _ => skip,
            },
            Some(Frame::TableSymbol) => match name {
                "c:Object" => (Frame::Coll(Coll::SymbolObject), false),
                _ => skip,
            },
            Some(Frame::Skip(_)) => unreachable!("跳过的节点在上面已经处理了"),
        }
    }

    fn assign(&mut self, attr: Attr, text: String) {
        match self.stack.last_mut() {
            Some(Frame::Model) => match attr {
                Attr::Name => self.model_name = text.trim().to_string(),
                Attr::Code => self.model_code = text.trim().to_string(),
                _ => {}
            },
            Some(Frame::Table(table)) => match attr {
                Attr::Code => table.code = Some(text),
                Attr::Name => table.name = Some(text),
                Attr::Comment => table.comment = Some(text),
                _ => {}
            },
            Some(Frame::Column(column)) => match attr {
                Attr::Code => column.code = Some(text),
                Attr::Name => column.name = Some(text),
                Attr::Comment => column.comment = Some(text),
                Attr::DataType => column.data_type = Some(text),
                Attr::Length => column.length = Some(text),
                Attr::Mandatory => column.mandatory = Some(text.trim().to_string()),
                Attr::DefaultValue => column.default_value = Some(text),
            },
            Some(Frame::Diagram(diagram)) => match attr {
                Attr::Name => diagram.name = Some(text),
                Attr::Code => diagram.code = Some(text),
                _ => {}
            },
            _ => {}
        }
    }

    fn read_header(&mut self, content: &str) {
        self.target = pi_field(content, "Target");
        self.designer_version = pi_field(content, "version");
    }

    fn finish(self, source: &str) -> Result<PdmModel, PdmError> {
        let State {
            saw_model,
            model_name,
            model_code,
            target,
            designer_version,
            tables,
            diagrams,
            skipped_tags,
            ..
        } = self;
        if !saw_model {
            return Err(PdmError::NoModel);
        }
        let mut stats = PdmStats::default();

        // 物理图：图的 Id → 图的名称，表的 Id → 第一张放着它的图
        let mut modules: HashMap<&str, &str> = HashMap::new();
        for diagram in &diagrams {
            // 图没有 Name 就用 Code，两个都没有就跳过
            let Some(diagram_name) = diagram.name.as_deref().or(diagram.code.as_deref()) else {
                continue;
            };
            // 图里放着表以外的东西（视图、快捷方式）是正常的，只记表
            for table_ref in &diagram.table_refs {
                if !tables.iter().any(|table| table.id == *table_ref) {
                    continue;
                }
                if let Some(first) = modules.get(table_ref.as_str())
                    && *first != diagram_name
                {
                    tracing::warn!(table = %table_ref, first = %first, also = %diagram_name, "这张表出现在不止一张物理图里，模块按第一张算");
                }
                modules.entry(table_ref).or_insert(diagram_name);
            }
        }

        let mut seen: HashSet<String> = HashSet::new();
        let mut out: Vec<PdmTable> = Vec::with_capacity(tables.len());
        for table in tables {
            let kind = kind_name(table.kind);
            let Some(code) = table.code.as_deref() else {
                stats.skipped_without_code += 1;
                tracing::warn!(id = %table.id, "pdm 里有一个{kind}没有 Code，跳过");
                continue;
            };
            let (name, renamed) = clean_code(code);
            if name.is_empty() {
                stats.skipped_without_code += 1;
                tracing::warn!(id = %table.id, "pdm 里有一个{kind}的 Code 是空的，跳过");
                continue;
            }
            if renamed {
                stats.dirty_name += 1;
                tracing::warn!(table = %name, "{kind}名里有换行或多余的空白，已经压成一个空格");
            }
            if !seen.insert(match_key(&name)) {
                stats.skipped_duplicates += 1;
                tracing::warn!(table = %name, "pdm 里有重名的{kind}，只留第一个");
                continue;
            }

            let mut columns: Vec<PdmColumn> = Vec::with_capacity(table.columns.len());
            // 字段的 Id，和 columns 一一对应，主键靠它找字段
            let mut column_ids: Vec<&str> = Vec::with_capacity(table.columns.len());
            let mut seen_columns: HashSet<String> = HashSet::new();
            for column in &table.columns {
                let Some(code) = column.code.as_deref() else {
                    stats.skipped_without_code += 1;
                    tracing::warn!(table = %name, id = %column.id, "有一个字段没有 Code，跳过");
                    continue;
                };
                let (column_name, renamed) = clean_code(code);
                if column_name.is_empty() {
                    stats.skipped_without_code += 1;
                    tracing::warn!(table = %name, id = %column.id, "有一个字段的 Code 是空的，跳过");
                    continue;
                }
                if renamed {
                    stats.dirty_name += 1;
                    tracing::warn!(table = %name, column = %column_name, "字段名里有换行或多余的空白，已经压成一个空格");
                }
                if !seen_columns.insert(match_key(&column_name)) {
                    stats.skipped_duplicates += 1;
                    tracing::warn!(table = %name, column = %column_name, "pdm 里有重名的字段，只留第一个");
                    continue;
                }
                let (data_type, dirty) = clean_data_type(column.data_type.as_deref().unwrap_or(""));
                if dirty {
                    stats.dirty_data_type += 1;
                    tracing::warn!(table = %name, column = %column_name, "字段类型写了不止一行，只取第一行");
                }
                let data_type = data_type.unwrap_or_default();
                let (_, args) = split_type(&data_type);
                let (precision, scale) = numeric_parts(&data_type);
                // Length 节点没有、或者不是数字的时候，退回类型括号里的数
                let length = column
                    .length
                    .as_deref()
                    .and_then(|text| leading_number(text.trim()))
                    .or_else(|| args.first().copied());
                columns.push(PdmColumn {
                    key: match_key(&column_name),
                    name: column_name,
                    name_zh: clean_text(column.name.as_deref().unwrap_or("")),
                    comment: clean_text(column.comment.as_deref().unwrap_or("")),
                    data_type: Some(data_type).filter(|t| !t.is_empty()),
                    length,
                    precision,
                    scale,
                    mandatory: match column.mandatory.as_deref() {
                        Some("1") => Some(true),
                        Some("0") => Some(false),
                        _ => None,
                    },
                    default_value: clean_text(column.default_value.as_deref().unwrap_or("")),
                    is_pk: false,
                    position: columns.len() as u32 + 1,
                });
                column_ids.push(column.id.as_str());
            }

            // 主键：表里记着是哪个 Key，Key 里记着是哪几个 Column，都对到字段上
            if let Some(primary) = table.primary.as_deref() {
                match table.keys.iter().find(|key| key.id == primary) {
                    Some(key) => {
                        for column_ref in &key.column_refs {
                            match column_ids.iter().position(|id| *id == column_ref) {
                                Some(index) => columns[index].is_pk = true,
                                None => {
                                    stats.unresolved_refs += 1;
                                    tracing::warn!(table = %name, column = %column_ref, "主键引用的字段在这张表里找不到");
                                }
                            }
                        }
                    }
                    None => {
                        stats.unresolved_refs += 1;
                        tracing::warn!(table = %name, key = %primary, "主键引用的 Key 找不到");
                    }
                }
            }

            out.push(PdmTable {
                module: modules
                    .get(table.id.as_str())
                    .map(|module| module.to_string()),
                key: match_key(&name),
                name,
                kind: table.kind,
                name_zh: clean_text(table.name.as_deref().unwrap_or("")),
                comment: clean_text(table.comment.as_deref().unwrap_or("")),
                position: out.len() as u32 + 1,
                columns,
            });
        }

        let views = out
            .iter()
            .filter(|table| table.kind == PdmKind::View)
            .count();
        let columns: usize = out.iter().map(|table| table.columns.len()).sum();
        tracing::info!(
            source,
            tables = out.len() - views,
            views,
            columns,
            skipped_without_code = stats.skipped_without_code,
            skipped_duplicates = stats.skipped_duplicates,
            dirty = stats.dirty_data_type + stats.dirty_name,
            unresolved = stats.unresolved_refs,
            "pdm 解析完成"
        );
        if !skipped_tags.is_empty() {
            tracing::debug!(tags = ?skipped_tags, "pdm 里跳过的节点");
        }

        Ok(PdmModel {
            name: model_name,
            code: model_code,
            target,
            designer_version,
            tables: out,
            stats,
        })
    }
}

fn kind_name(kind: PdmKind) -> &'static str {
    match kind {
        PdmKind::Table => "表",
        PdmKind::View => "视图",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一个缩小的 pdm，把要读的节点和几种脏数据都放进去
    const SAMPLE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<?PowerDesigner AppLocale="UTF16" ID="{F86DF145}" Label="" Name="Demo" Objects="9" Target="ORACLE Version 11g" signature="P" version="15.1.0.2850"?>
<!-- do not edit this file -->
<Model xmlns:a="attribute" xmlns:c="collection" xmlns:o="object">
<o:RootObject Id="o1">
<c:Children>
<o:Model Id="o2">
<a:ObjectID>F86DF145</a:ObjectID>
<a:Name>演示模型</a:Name>
<a:Code>Demo</a:Code>
<a:PackageOptionsText>[FolderOptions]

[FolderOptions\Physical Objects]
GenTrgrStdMsg=Yes &lt;here&gt;
</a:PackageOptionsText>
<c:PhysicalDiagrams>
<o:PhysicalDiagram Id="o3">
<a:Name>sale</a:Name>
<a:Code>sale</a:Code>
<a:DisplayPreferences>[DisplayPreferences]
Show Icon=No
</a:DisplayPreferences>
<c:Symbols>
<o:TableSymbol Id="o4">
<a:Rect>((-60059,14042), (-49143,21240))</a:Rect>
<c:Object>
<o:Table Ref="o10"/>
</c:Object>
</o:TableSymbol>
<o:TableSymbol Id="o5">
<c:Object>
<o:Table Ref="o-missing"/>
</c:Object>
</o:TableSymbol>
<o:ViewSymbol Id="o6">
<c:Object>
<o:View Ref="o20"/>
</c:Object>
</o:ViewSymbol>
</c:Symbols>
</o:PhysicalDiagram>
</c:PhysicalDiagrams>
<c:Tables>
<o:Table Id="o10">
<a:ObjectID>A</a:ObjectID>
<a:Name>用户</a:Name>
<a:Code>TUSER</a:Code>
<a:Comment>用户表 &#39;x&#39; &amp; y &lt;z&gt;</a:Comment>
<a:TotalSavingCurrency/>
<c:Columns>
<o:Column Id="o11">
<a:Name>编号</a:Name>
<a:Code>C_ID</a:Code>
<a:Comment><![CDATA[主键 <编号>]]></a:Comment>
<a:DataType>NUMBER(10)</a:DataType>
<a:Length>10</a:Length>
<a:Mandatory>1</a:Mandatory></o:Column>
<o:Column Id="o12">
<a:Name>金额</a:Name>
<a:Code>EN_AMT
 X</a:Code>
<a:DataType>VARCHAR2(6)
VARCHAR2(6)

VARCHAR2(6)
</a:DataType>
<a:DefaultValue>&#39;0&#39;</a:DefaultValue>
<a:Length>6</a:Length>
</o:Column>
<o:Column Id="o13">
<a:Name>没有代码</a:Name>
<a:Comment>跳过我</a:Comment>
</o:Column>
<o:Column Id="o14">
<a:Code>c_id</a:Code>
<a:Name>重名的字段</a:Name>
</o:Column>
</c:Columns>
<c:Keys>
<o:Key Id="o15">
<a:Code>Key_1</a:Code>
<c:Key.Columns>
<o:Column Ref="o11"/>
<o:Column Ref="o-nowhere"/>
</c:Key.Columns>
</o:Key>
</c:Keys>
<c:PrimaryKey>
<o:Key Ref="o15"/>
</c:PrimaryKey>
<c:Indexes>
<o:Index Id="o16">
<a:Code>ix</a:Code>
<c:Index.Columns><o:Column Ref="o11"/></c:Index.Columns>
</o:Index>
</c:Indexes>
</o:Table>
<o:Table Id="o17">
<a:Code> </a:Code>
</o:Table>
<o:Table Id="o18">
<a:Code>tuser</a:Code>
<a:Name>重名的表</a:Name>
</o:Table>
</c:Tables>
<c:Views>
<o:View Id="o20">
<a:Name>用户视图</a:Name>
<a:Code>VUSER</a:Code>
<a:Comment><![CDATA[视图 <说明>]]></a:Comment>
<a:View.SQLQuery>SELECT
	*
FROM
	TUSER</a:View.SQLQuery>
<c:Columns>
<o:ViewColumn Id="o21">
<a:Name>编号</a:Name>
<a:Code>C_ID</a:Code>
<a:DataType>NUMBER(10)</a:DataType>
<a:Length>10</a:Length>
<c:ViewColumn.Columns>
<o:Column Ref="o11"/>
</c:ViewColumn.Columns>
</o:ViewColumn>
</c:Columns>
</o:View>
</c:Views>
</o:Model>
</c:Children>
</o:RootObject>
</Model>"#;

    #[test]
    fn 表视图字段主键和物理图都读到() {
        let model = parse(SAMPLE, "示例.pdm").expect("示例应该能解析");
        assert_eq!(model.name, "演示模型");
        assert_eq!(model.code, "Demo");
        assert_eq!(model.target, "ORACLE Version 11g");
        assert_eq!(model.designer_version, "15.1.0.2850");
        let names: Vec<&str> = model.tables.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["TUSER", "VUSER"]);

        let table = &model.tables[0];
        assert_eq!(table.kind, PdmKind::Table);
        assert_eq!(table.key, "TUSER");
        assert_eq!(table.position, 1);
        assert_eq!(table.name_zh.as_deref(), Some("用户"));
        // 实体引用都还原了
        assert_eq!(table.comment.as_deref(), Some("用户表 'x' & y <z>"));
        assert_eq!(table.module.as_deref(), Some("sale"));

        let names: Vec<&str> = table.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["C_ID", "EN_AMT X"]);

        let id = &table.columns[0];
        assert!(id.is_pk);
        assert_eq!(id.position, 1);
        assert_eq!(id.data_type.as_deref(), Some("NUMBER(10)"));
        assert_eq!(id.length, Some(10));
        assert_eq!((id.precision, id.scale), (Some(10), None));
        assert_eq!(id.mandatory, Some(true));
        // CDATA 里的尖括号原样保留
        assert_eq!(id.comment.as_deref(), Some("主键 <编号>"));

        let amount = &table.columns[1];
        assert!(!amount.is_pk);
        assert_eq!(amount.key, "EN_AMT X");
        assert_eq!(amount.data_type.as_deref(), Some("VARCHAR2(6)"));
        assert_eq!(amount.length, Some(6));
        assert_eq!((amount.precision, amount.scale), (None, None));
        assert_eq!(amount.mandatory, None);
        assert_eq!(amount.default_value.as_deref(), Some("'0'"));

        let view = &model.tables[1];
        assert_eq!(view.kind, PdmKind::View);
        assert_eq!(view.position, 2);
        assert_eq!(view.comment.as_deref(), Some("视图 <说明>"));
        // 视图不在物理图里，因为没有 TableSymbol 指向它
        assert_eq!(view.module, None);
        assert_eq!(view.columns.len(), 1);
        assert_eq!(view.columns[0].name, "C_ID");
        assert!(!view.columns[0].is_pk);
    }

    #[test]
    fn 脏数据和缺代码的对象按规则处理() {
        let model = parse(SAMPLE, "示例.pdm").expect("示例应该能解析");
        let stats = &model.stats;
        // 一个没有 Code 的字段、一个 Code 是空的表
        assert_eq!(stats.skipped_without_code, 2);
        // 重名的表 tuser、重名的字段 c_id
        assert_eq!(stats.skipped_duplicates, 2);
        assert_eq!(stats.dirty_data_type, 1);
        assert_eq!(stats.dirty_name, 1);
        // 主键引用了一个找不到的字段
        assert_eq!(stats.unresolved_refs, 1);
    }

    #[test]
    fn 从文件头取字段() {
        let header = "AppLocale=\"UTF16\" ID=\"{F86DF145}\" LastModificationDate=\"1627885409\" Name=\"OperationsTerminal\" Objects=\"522\" Target=\"ORACLE Version 11g\" Type=\"{CDE44E21}\" version=\"15.1.0.2850\"";
        assert_eq!(pi_field(header, "Target"), "ORACLE Version 11g");
        assert_eq!(pi_field(header, "version"), "15.1.0.2850");
        // 字段名要整个对上，Name= 不能匹配到 LastModificationDate 之类
        assert_eq!(pi_field(header, "Name"), "OperationsTerminal");
        assert_eq!(pi_field(header, "Date"), "");
        assert_eq!(pi_field("Target=\"X\"", "Target"), "X");
    }
}
