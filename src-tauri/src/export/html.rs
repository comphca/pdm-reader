//! HTML 导出：单个网页文件，可以直接发给同事看。版式照原型。

use std::collections::HashSet;

use super::{ExportColumn, ExportTable, plain_text};

/// 和原型用同一套字体
const SANS: &str = "-apple-system, \"Segoe UI\", \"PingFang SC\", \"Microsoft YaHei\", \"Helvetica Neue\", Arial, sans-serif";
const MONO: &str = "\"Cascadia Mono\", \"JetBrains Mono\", Consolas, \"SF Mono\", Menlo, monospace";

const CSS: &str =
    "body{margin:32px auto;max-width:1100px;padding:0 20px;font:14px/1.6 SANS;color:#111827}
h1{font-size:20px;margin:0 0 4px}
h2{margin-top:40px;border-bottom:2px solid #2563eb;padding-bottom:4px}
h2 code{font-size:17px}
table{border-collapse:collapse;width:100%;font-size:13px}
th,td{border:1px solid #e5e7eb;padding:4px 8px;text-align:left;vertical-align:top}
th{background:#f3f4f6}
td{white-space:pre-line}
code{font-family:MONO;font-size:12.5px}
.pk{color:#d97706}
.mut{color:#6b7280}
.tag{font-size:12px;font-weight:400;color:#6b7280;margin-left:8px}
.nav{word-break:break-all}
.nav a{margin-right:10px;font-size:12px}
.note{color:#1d4ed8;margin-top:2px}
";

/// 页面的标题：都在一个项目里就是“项目名 数据字典”，跨了项目就说有几个项目
pub fn title(tables: &[ExportTable]) -> String {
    let projects: HashSet<&str> = tables
        .iter()
        .map(|table| table.project_name.as_str())
        .collect();
    match (projects.len(), tables.first()) {
        (1, Some(table)) => format!("{} 数据字典", table.project_name),
        (count, _) => format!("PDM Reader 数据字典（{count} 个项目）"),
    }
}

/// 文字放进 HTML 之前先转义
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// 注释、默认值这类文字：有就转义，没有就空着
fn text(value: Option<&str>) -> String {
    value.map(escape).unwrap_or_default()
}

pub fn render(tables: &[ExportTable], exported_at: &str) -> String {
    let title = title(tables);
    let several_projects = tables
        .iter()
        .map(|table| &table.project_name)
        .collect::<HashSet<_>>()
        .len()
        > 1;
    // 表多的时候页首放一排链接，点一下跳到那张表
    let nav = if tables.len() > 1 {
        let links: Vec<String> = tables
            .iter()
            .enumerate()
            .map(|(index, table)| format!("<a href=\"#t{index}\">{}</a>", escape(&table.name)))
            .collect();
        format!("<p class=\"nav\">{}</p>", links.join(" "))
    } else {
        String::new()
    };
    let body: String = tables
        .iter()
        .enumerate()
        .map(|(index, table)| section(index, table, several_projects))
        .collect();
    format!(
        "<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><title>{}</title><style>{}</style>\
         </head><body><h1>{}</h1><p class=\"mut\">{} 个表 · 由 PDM Reader 导出 · {}</p>{}{}</body></html>",
        escape(&title),
        CSS.replace("SANS", SANS).replace("MONO", MONO),
        escape(&title),
        tables.len(),
        escape(exported_at),
        nav,
        body
    )
}

/// 一张表的一节
fn section(index: usize, table: &ExportTable, several_projects: bool) -> String {
    let mut head = format!("<h2 id=\"t{index}\"><code>{}</code>", escape(&table.name));
    if let Some(name_zh) = &table.name_zh {
        head.push(' ');
        head.push_str(&escape(name_zh));
    }
    if table.kind == "view" {
        head.push_str("<span class=\"tag\">视图</span>");
    }
    if several_projects {
        head.push_str(&format!(
            "<span class=\"tag\">{}</span>",
            escape(&table.project_name)
        ));
    }
    head.push_str("</h2>");
    let comment = text(
        table
            .comment
            .as_deref()
            .map(plain_text)
            .filter(|comment| !comment.is_empty())
            .as_deref(),
    );
    let intro = [
        (!comment.is_empty()).then(|| format!("<p class=\"mut\">{comment}</p>")),
        table
            .note
            .as_deref()
            .map(plain_text)
            .filter(|note| !note.is_empty())
            .map(|note| format!("<p class=\"note\">{}</p>", escape(&note))),
    ]
    .into_iter()
    .flatten()
    .collect::<String>();
    let rows: String = table
        .columns
        .iter()
        .enumerate()
        .map(|(index, column)| row(index, column))
        .collect();
    let body = if table.columns.is_empty() {
        "没有字段信息".to_string()
    } else {
        rows
    };
    format!(
        "{head}{intro}<table><thead><tr><th>#</th><th>字段名</th><th>中文名</th><th>类型</th><th>非空</th><th>默认值</th><th>备注</th></tr></thead>\
         <tbody>{body}</tbody></table>"
    )
}

/// 字段表格里的一行
fn row(index: usize, column: &ExportColumn) -> String {
    let note = column
        .note
        .as_deref()
        .map(plain_text)
        .filter(|note| !note.is_empty());
    let comment = plain_text(column.comment.as_deref().unwrap_or(""));
    format!(
        "<tr><td>{}</td><td><code>{}{}</code></td><td>{}</td><td><code>{}</code></td><td>{}</td><td><code>{}</code></td><td>{}{}</td></tr>",
        index + 1,
        // 主键列的后面跟着一个 PK 标记
        if column.is_pk {
            "<span class=\"pk\" title=\"主键\">PK </span>"
        } else {
            ""
        },
        escape(&column.name),
        text(column.name_zh.as_deref()),
        text(column.data_type.as_deref()),
        if column.nullable { "" } else { "是" },
        text(column.default_value.as_deref()),
        text(Some(&comment)),
        note.map(|note| format!("<div class=\"note\">{}</div>", escape(&note)))
            .unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str) -> ExportColumn {
        ExportColumn {
            name: name.into(),
            name_zh: None,
            data_type: Some("VARCHAR2(10)".into()),
            length: Some(10),
            nullable: true,
            default_value: None,
            is_pk: false,
            comment: None,
            note: None,
        }
    }

    fn table(project: &str, name: &str, kind: &str) -> ExportTable {
        ExportTable {
            project_name: project.into(),
            key: name.to_uppercase(),
            name: name.into(),
            name_zh: None,
            kind: kind.into(),
            comment: None,
            note: None,
            columns: Vec::new(),
        }
    }

    #[test]
    fn 标题按项目数来() {
        assert_eq!(title(&[]), "PDM Reader 数据字典（0 个项目）");
        assert_eq!(title(&[table("甲", "A", "table")]), "甲 数据字典");
        assert_eq!(
            title(&[table("甲", "A", "table"), table("甲", "B", "table")]),
            "甲 数据字典"
        );
        assert_eq!(
            title(&[table("甲", "A", "table"), table("乙", "B", "table")]),
            "PDM Reader 数据字典（2 个项目）"
        );
    }

    #[test]
    fn 一张表的页面() {
        let mut t = table("甲", "TORDER", "table");
        t.name_zh = Some("订单 <主表>".into());
        t.comment = Some("<P align=left>交易订单   主表<BR></P>".into());
        t.note = Some("表级备注".into());
        let mut id = column("C_ID");
        id.is_pk = true;
        id.nullable = false;
        id.name_zh = Some("编号".into());
        id.comment = Some("主键\n第二行".into());
        id.note = Some("0-未支付\n1-已支付".into());
        let mut amount = column("EN_AMT");
        amount.default_value = Some("'0'".into());
        t.columns = vec![id, amount];
        let html = render(std::slice::from_ref(&t), "2026-11-26 10:00");

        assert!(html.starts_with("<!doctype html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><title>甲 数据字典</title>"));
        assert!(html.contains("1 个表 · 由 PDM Reader 导出 · 2026-11-26 10:00"));
        // 一张表的时候没有页首的链接
        assert!(!html.contains("class=\"nav\""));
        // 注释按纯文本显示并转义；中文名里的尖括号转义
        assert!(html.contains("<h2 id=\"t0\"><code>TORDER</code> 订单 &lt;主表&gt;</h2>"));
        assert!(html.contains("<p class=\"mut\">交易订单 主表</p>"));
        assert!(html.contains("<p class=\"note\">表级备注</p>"));
        assert!(html.contains("<td>1</td><td><code><span class=\"pk\" title=\"主键\">PK </span>C_ID</code></td><td>编号</td><td><code>VARCHAR2(10)</code></td><td>是</td><td><code></code></td><td>主键\n第二行<div class=\"note\">0-未支付\n1-已支付</div></td>"));
        // 默认值里的单引号也转义
        assert!(html.contains("<tr><td>2</td><td><code>EN_AMT</code></td><td></td><td><code>VARCHAR2(10)</code></td><td></td><td><code>&#39;0&#39;</code></td><td></td></tr>"));
        assert!(!html.contains("<P align"));
    }

    #[test]
    fn 多张表跨项目的时候() {
        let tables = [table("甲", "TORDER", "table"), table("乙", "VLOG", "view")];
        let html = render(&tables, "2026-11-26 10:00");
        assert!(html.contains("<title>PDM Reader 数据字典（2 个项目）</title>"));
        assert!(
            html.contains(
                "<p class=\"nav\"><a href=\"#t0\">TORDER</a> <a href=\"#t1\">VLOG</a></p>"
            )
        );
        assert!(
            html.contains("<h2 id=\"t0\"><code>TORDER</code><span class=\"tag\">甲</span></h2>")
        );
        assert!(html.contains("<h2 id=\"t1\"><code>VLOG</code><span class=\"tag\">视图</span><span class=\"tag\">乙</span></h2>"));
        // 一个字段都没有的视图，表格里写明没有字段信息
        assert!(html.contains("<tbody>没有字段信息</tbody>"));
    }

    #[test]
    fn 转义() {
        assert_eq!(
            escape("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
    }
}
