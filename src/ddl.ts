/* 生成建表语句的预览。照原型的 genDDL。由字典生成，仅用于预览和复制。 */

import type { ColumnRow, TableDetail } from "./types";

export type Dialect = "oracle" | "mysql" | "sqlserver";

export interface DdlOptions {
  drop: boolean;
  comments: boolean;
}

/** pdm 的目标库是什么，默认就用什么方言 */
export function defaultDialect(target: string): Dialect {
  if (/MYSQL/i.test(target)) return "mysql";
  if (/SQL\s*SERVER/i.test(target)) return "sqlserver";
  return "oracle";
}

const sq = (s: unknown): string => "'" + String(s ?? "").replace(/'/g, "''") + "'";

const typeOf = (f: ColumnRow): string => f.dataType || "";

export function genDDL(t: TableDetail, dialect: Dialect, o: DdlOptions): string {
  const L: string[] = [];
  const name = t.name;
  const fields: ColumnRow[] = t.columns;
  if (t.kind === "view") {
    // 视图没有建表语句，库里存的是查询。这里只把它返回的字段列出来
    L.push(`-- ${name} 是视图，没有建表语句。它返回的字段：`);
    for (const f of fields) L.push(`--   ${f.name.padEnd(32)} ${typeOf(f)}${f.isPk ? "  -- 主键" : ""}`);
    return L.join("\n") + "\n";
  }
  const pk = fields.filter((f) => f.isPk).map((f) => f.name);
  if (o.drop) L.push(dialect === "mysql" ? `DROP TABLE IF EXISTS ${name};` : `DROP TABLE ${name} CASCADE CONSTRAINTS;`, "");
  const w = Math.max(4, ...fields.map((f) => f.name.length)) + 2;
  const rows = fields.map((f) => "  " + f.name.padEnd(w) + typeOf(f) + (!f.nullable ? "  NOT NULL" : ""));
  if (pk.length) rows.push("  " + (dialect === "mysql" ? "PRIMARY KEY" : "CONSTRAINT PK_" + name + " PRIMARY KEY") + " (" + pk.join(", ") + ")");
  L.push(`CREATE TABLE ${name} (`, rows.join(",\n"), ");");
  if (o.comments) {
    const tc = t.comment || "";
    L.push("");
    if (dialect === "mysql") {
      if (tc) L.push(`ALTER TABLE ${name} COMMENT = ${sq(tc)};`);
      for (const f of fields) if (f.comment) L.push(`ALTER TABLE ${name} MODIFY ${f.name} ${typeOf(f)} COMMENT ${sq(f.comment)};`);
    } else if (dialect === "sqlserver") {
      if (tc) L.push(`execute sp_addextendedproperty 'MS_Description', ${sq(tc)}, 'user', '', 'table', '${name}'`);
      for (const f of fields)
        if (f.comment)
          L.push(`execute sp_addextendedproperty 'MS_Description', ${sq(f.comment)}, 'user', '', 'table', '${name}', 'column', '${f.name}'`);
    } else {
      if (tc) L.push(`COMMENT ON TABLE ${name} IS ${sq(tc)};`);
      for (const f of fields) if (f.comment) L.push(`COMMENT ON COLUMN ${name}.${f.name} IS ${sq(f.comment)};`);
    }
  }
  return L.join("\n") + "\n";
}
