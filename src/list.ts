/* 中间一栏：表清单，或者搜字段的结果。照原型的“表清单 / 字段结果”一段。 */

import { FIELD_CAP } from "./api";
import { D, S, keyOf, nameHtml, noProjectHint, scopeName, zhName } from "./state";
import type { Row } from "./state";
import type { ColumnRow, TableRow } from "./types";
import { esc, hi, icon, resizableColumns } from "./util";
import { updateGoneBtn } from "./tree";

const arrow = (key: string): string => (S.sort.key === key ? `<span class="arrow">${S.sort.dir > 0 ? "▲" : "▼"}</span>` : "");

export function emptyHtml(b: string, p: string): string {
  return `<div class="empty">${icon("search")}<b>${esc(b)}</b><p>${esc(p)}</p></div>`;
}

/** 清单里多出来的第四列写什么：范围是全部项目时写项目名，一个项目里有模块时写模块名 */
function extraColumn(): "" | "项目" | "模块" {
  if (S.scope.type === "all") return "项目";
  if (S.scope.type === "module") return "";
  return S.scope.d.modules.length || S.scope.d.unassignedCount ? "模块" : "";
}

const GONE = '<span class="mini-badge gone">库中不存在</span>';

/** 表名后面的角标：库中不存在、上次同步新增的、有变更的 */
function badges(t: TableRow): string {
  return (
    (t.gone ? GONE : "") +
    (t.mark?.kind === "new" ? '<span class="mini-badge new">新增</span>' : "") +
    (t.mark?.kind === "change" ? `<span class="mini-badge chg" title="${esc(t.mark.note)}">变更</span>` : "")
  );
}

export function renderList(): void {
  const grid = document.querySelector<HTMLElement>("#listGrid");
  const head = document.querySelector<HTMLElement>("#listHead");
  const body = document.querySelector<HTMLElement>("#listBody");
  if (!grid || !head || !body) return;
  const searching = S.terms.length > 0;
  let cols: string;
  let headHtml: string;
  let rowsHtml: string;
  let count: string;
  if (S.mode === "table") {
    const extra = extraColumn();
    cols = "minmax(120px,1.5fr) minmax(84px,1.1fr) 44px" + (extra ? " minmax(46px,.6fr)" : "");
    headHtml =
      `<div data-sort="name" data-col="name">表名${arrow("name")}</div><div data-sort="desc" data-col="desc">中文名${arrow("desc")}</div><div data-sort="fields" data-col="fields" class="num">字段${arrow("fields")}</div>` +
      (extra ? `<div data-col="extra">${extra}</div>` : "");
    rowsHtml = S.list.map(tableRow).join("");
    count = S.list.length + " 个表";
    if (!S.list.length) {
      rowsHtml = !D.projects.length
        ? emptyHtml("还没有项目", noProjectHint())
        : searching
          ? emptyHtml("没有匹配的表", "换一个关键字，或切到“搜字段”")
          : emptyHtml("这个范围下没有表", "");
    }
  } else {
    // 窄栏放不下四列：每条结果占两行（字段名 + 类型 / 中文名 + 所属表）
    cols = "minmax(120px,1.25fr) minmax(90px,.95fr)";
    headHtml = '<div data-col="name">字段名<span class="sub">中文名</span></div><div data-col="type">类型<span class="sub">所属表</span></div>';
    rowsHtml = S.list.map(fieldRow).join("");
    count = S.total > S.list.length ? `前 ${S.list.length} / ${S.total} 个字段` : S.list.length + " 个字段";
    if (!searching) rowsHtml = emptyHtml("输入关键字搜索字段", "支持字段名、中文名、注释和手工备注，例如：交易账号");
    else if (!S.list.length) rowsHtml = emptyHtml("没有匹配的字段", "换一个关键字，或在右上角把范围改成“全部项目”");
    else if (S.total > S.list.length) rowsHtml += `<div class="cap">只列出前 ${FIELD_CAP} 条，共 ${S.total} 条。缩小范围或关键字可以看全。</div>`;
  }
  grid.style.setProperty("--cols", cols);
  head.className = "cols" + (S.mode === "field" ? " two" : "");
  head.innerHTML = headHtml;
  body.innerHTML = rowsHtml;
  // 表头渲染完了才挂得上拖宽度的把手。清单的列一律收在栏里（栏窄了按比例收窄），不出横向滚动条
  resizableColumns(head, grid, "--cols", S.mode === "table" ? "list-t" : "list-f", true);
  const title = document.querySelector<HTMLElement>("#listTitle");
  if (title) title.textContent = searching ? "“" + S.q.trim() + "” 的结果" : scopeName();
  const listCount = document.querySelector<HTMLElement>("#listCount");
  if (listCount) listCount.textContent = count;
  S.listIdx = S.list.findIndex((r) => keyOf(r.d, r.t) === S.selKey);
  updateGoneBtn();
}

function tableRow(r: Row, i: number): string {
  const t = r.t;
  const tail = S.scope.type === "all" ? r.d.name : t.module || "";
  const selected = keyOf(r.d, r.t) === S.selKey ? " sel" : "";
  return (
    `<div class="row${t.gone ? " gone" : ""}${selected}" data-i="${i}">` +
    `<div class="name" title="${esc(t.name)}"><span>${hi(t.name, S.terms)}</span>${badges(t)}</div>` +
    `<div class="zh">${nameHtml(zhName(t.nameZh, t.nameZhManual), S.terms) || '<span class="none">—</span>'}</div>` +
    `<div class="num">${t.fieldCount}</div>` +
    (extraColumn() ? `<div class="mut">${esc(tail)}</div>` : "") +
    "</div>"
  );
}

function fieldRow(r: Row, i: number): string {
  const f = r.f;
  if (!f) return "";
  const tz = zhName(f.tableNameZh, f.tableNameZhManual);
  const selected = keyOf(r.d, r.t) === S.selKey ? " sel" : "";
  return (
    `<div class="row two${f.gone ? " gone" : ""}${selected}" data-i="${i}" title="${esc(f.tableName)}${tz ? " " + esc(tz.text) : ""}">` +
    `<div class="name"><span>${hi(f.name, S.terms)}</span>${f.isPk ? `<span class="pk" title="主键">${icon("key")}</span>` : ""}${f.gone ? GONE : ""}</div>` +
    `<div class="type">${esc(f.dataType || "—")}</div>` +
    `<div class="zh">${nameHtml(zhName(f.nameZh, f.nameZhManual), S.terms) || '<span class="none">—</span>'}</div>` +
    `<div class="tbl">${esc(f.tableName)}</div>` +
    "</div>"
  );
}

/** 字段表格的“筛选本表字段”：所有关键字都要命中字段名、中文名、注释或手工备注 */
export function matchField(f: ColumnRow, terms: string[]): boolean {
  const hay = [f.name, f.nameZh || "", f.comment || "", f.note?.content || ""].join("\n").toLowerCase();
  return terms.every((term) => hay.includes(term));
}
