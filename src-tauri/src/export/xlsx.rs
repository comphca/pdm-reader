//! Excel 导出（设计方案 5.9）：一张汇总表，每行一个字段。

use std::path::Path;

use rust_xlsxwriter::{Color, Format, Workbook};

use super::{ExportError, ExportTable, plain_text};

const HEADERS: [&str; 12] = [
    "项目",
    "表名",
    "表中文名",
    "字段名",
    "中文名",
    "类型",
    "长度",
    "可空",
    "默认值",
    "主键",
    "注释",
    "手工备注",
];

/// 每一列有多宽，按字符数
const WIDTHS: [f64; 12] = [
    12.0, 30.0, 24.0, 26.0, 24.0, 20.0, 8.0, 8.0, 18.0, 8.0, 50.0, 44.0,
];

/// 注释和手工备注里出现的控制字符 Excel 不收，去掉。换行、回车和制表符留着
fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        .collect()
}

/// 有内容才写，没有就空着
fn text(
    sheet: &mut rust_xlsxwriter::Worksheet,
    row: u32,
    col: u16,
    value: Option<&str>,
    format: &Format,
) -> Result<(), ExportError> {
    let value = clean(&plain_text(value.unwrap_or("")));
    if !value.is_empty() {
        sheet.write_string_with_format(row, col, value, format)?;
    }
    Ok(())
}

pub fn write(tables: &[ExportTable], path: &Path) -> Result<(), ExportError> {
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    sheet.set_name("数据字典")?;
    let header = Format::new()
        .set_bold()
        .set_background_color(Color::RGB(0xF3_F4_F6));
    let plain = Format::new();
    let wrapped = Format::new().set_text_wrap();
    sheet.write_row_with_format(0, 0, HEADERS, &header)?;

    let mut row = 1;
    for table in tables {
        for column in &table.columns {
            text(sheet, row, 0, Some(&table.project_name), &plain)?;
            text(sheet, row, 1, Some(&table.name), &plain)?;
            text(sheet, row, 2, table.name_zh.as_deref(), &plain)?;
            text(sheet, row, 3, Some(&column.name), &plain)?;
            text(sheet, row, 4, column.name_zh.as_deref(), &plain)?;
            text(sheet, row, 5, column.data_type.as_deref(), &plain)?;
            // 长度写成数字，在 Excel 里才能排序和筛选
            if let Some(length) = column.length {
                sheet.write_number(row, 6, length as f64)?;
            }
            if !column.nullable {
                sheet.write_string(row, 7, "是")?;
            }
            text(sheet, row, 8, column.default_value.as_deref(), &plain)?;
            if column.is_pk {
                sheet.write_string(row, 9, "是")?;
            }
            text(sheet, row, 10, column.comment.as_deref(), &wrapped)?;
            text(sheet, row, 11, column.note.as_deref(), &wrapped)?;
            row += 1;
        }
    }

    for (col, width) in WIDTHS.iter().enumerate() {
        sheet.set_column_width(col as u16, *width)?;
    }
    if row > 1 {
        sheet.autofilter(0, 0, row - 1, HEADERS.len() as u16 - 1)?;
    }
    // 表头固定住，往下翻的时候一直看得见
    sheet.set_freeze_panes(1, 0)?;

    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|source| ExportError::Io {
            path: dir.display().to_string(),
            source,
        })?;
    }
    workbook.save(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn 写出一个能打开的文件() {
        let dir = TempDir::new("xlsx");
        let path = dir.path().join("新目录").join("数据字典.xlsx");
        let table = ExportTable {
            project_name: "甲".into(),
            key: "TORDER".into(),
            name: "TORDER".into(),
            name_zh: Some("订单".into()),
            kind: "table".into(),
            comment: None,
            note: None,
            columns: vec![
                super::super::ExportColumn {
                    name: "C_ID".into(),
                    name_zh: Some("编号".into()),
                    data_type: Some("NUMBER(10)".into()),
                    length: Some(10),
                    nullable: false,
                    default_value: Some("\u{1}坏字符".into()),
                    is_pk: true,
                    comment: Some("<b>主键</b>\n第二行".into()),
                    note: None,
                },
                super::super::ExportColumn {
                    name: "EN_AMT".into(),
                    name_zh: None,
                    data_type: None,
                    length: None,
                    nullable: true,
                    default_value: None,
                    is_pk: false,
                    comment: None,
                    note: Some("金额".into()),
                },
            ],
        };
        write(&[table], &path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        // xlsx 是一个 zip 包
        assert!(bytes.starts_with(b"PK\x03\x04"));
        assert!(bytes.len() > 2000);
        // 一张表都没有也能写出只有表头的文件
        write(&[], &dir.path().join("空的.xlsx")).unwrap();
        assert!(
            std::fs::metadata(dir.path().join("空的.xlsx"))
                .unwrap()
                .len()
                > 1000
        );
    }
}
