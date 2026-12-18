/* 中间一栏：表清单，或者搜字段的结果。照原型的“表清单 / 字段结果”一段。 */

import { FIELD_CAP } from "./api";
import { ListViewport } from "./listViewport";
import { D, S, nameHtml, noProjectHint, scopeName, showingFields, zhName } from "./state";
import type { Row } from "./state";
import type { ColumnRow, TableRow } from "./types";
import { esc, hi, icon, resizableColumns } from "./util";
import { updateGoneBtn } from "./tree";

const arrow = (key: string): string => (S.sort.key === key ? `<span class="arrow">${S.sort.dir > 0 ? "▲" : "▼"}</span>` : "");

export function emptyHtml(b: string, p: string): string {
  return `<div class="empty">${icon("search")}<b>${esc(b)}</b><p>${esc(p)}</p></div>`;
}

/** 清单里多出来的第四列写什么：范围是全部项目时写项目名，一个项目里有模块时写模块名 */
function extraColumn(width: number): "" | "项目" | "模块" {
  if (S.scope.type === "all") return "项目";
  if (S.scope.type === "module" || width < 390) return "";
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

let viewport: ListViewport | undefined;

export function markListSelection(i: number, scroll: boolean): void {
  viewport?.select(i, scroll);
}

export function renderList(keepScroll = false): void {
  const grid = document.querySelector<HTMLElement>("#listGrid");
  const head = document.querySelector<HTMLElement>("#listHead");
  const body = document.querySelector<HTMLElement>("#listBody");
  if (!grid || !head || !body) return;
  if (!viewport) {
    viewport = new ListViewport(body);
    // 拖分隔条也会改变清单宽度。只在模块列需要显隐时重画表头。
    new ResizeObserver(() => {
      if (!showingFields() && S.scope.type === "dict" && head.querySelector("[data-sort]")
        && !!head.querySelector("[data-col=extra]") !== !!extraColumn(grid.clientWidth)) renderList(true);
    }).observe(grid);
  }
  const { list, terms } = S;
  const searching = terms.length > 0;
  const fields = showingFields();
  // 虚拟列表使用固定行高。跨项目或有注释命中时给所有结果留出第三行。
  const expanded = fields && (S.scope.type === "all" || list.some((r) => r.f?.matchExcerpt));
  let cols: string;
  let headHtml: string;
  let tail = "";
  let row: (i: number) => string;
  let count: string;
  if (!fields) {
    const extra = extraColumn(grid.clientWidth);
    cols = extra ? "minmax(120px,1.5fr) minmax(84px,1.1fr) 44px minmax(46px,.6fr)"
      : "minmax(120px,1.8fr) minmax(72px,1fr) 36px";
    headHtml =
      `<div data-sort="name" data-col="name">表名${arrow("name")}</div><div data-sort="desc" data-col="desc">中文名${arrow("desc")}</div><div data-sort="fields" data-col="fields" class="num">字段${arrow("fields")}</div>` +
      (extra ? `<div data-col="extra">${extra}</div>` : "");
    row = (i) => tableRow(list[i], i, extra, terms);
    count = S.list.length + " 个表";
    if (!S.list.length) {
      tail = !D.projects.length
        ? emptyHtml("还没有项目", noProjectHint())
        : searching
          ? emptyHtml("没有匹配的表", "换一个关键字，或切到“搜字段”")
          : emptyHtml("这个范围下没有表", "");
    }
  } else {
    // 名称和类型可以拖列宽，项目与匹配片段用整行。
    cols = "minmax(120px,1.25fr) minmax(90px,.95fr)";
    headHtml = '<div data-col="name">字段名</div><div data-col="type">类型</div>';
    row = (i) => fieldRow(list[i], i, terms, expanded);
    count = S.total > S.list.length ? `前 ${S.list.length} / ${S.total} 个字段` : S.list.length + " 个字段";
    if (!S.list.length) tail = emptyHtml("没有匹配的字段", "换一个关键字，或在右上角把范围改成“全部项目”");
    else if (S.total > S.list.length) tail = `<div class="cap">只列出前 ${FIELD_CAP} 条，共 ${S.total} 条。缩小范围或关键字可以看全。</div>`;
  }
  grid.style.setProperty("--cols", cols);
  head.className = "cols" + (fields ? " two" : "");
  head.innerHTML = headHtml;
  viewport.reset(list.length, fields ? (expanded ? 64 : 46) : 32, row, tail, keepScroll);
  // 表头渲染完了才挂得上拖宽度的把手。清单的列一律收在栏里（栏窄了按比例收窄），不出横向滚动条
  resizableColumns(head, grid, "--cols", fields ? "list-f" : "list-t", true);
  const title = document.querySelector<HTMLElement>("#listTitle");
  if (title) title.textContent = searching ? (fields ? "字段结果" : "表搜索结果") : scopeName();
  const listCount = document.querySelector<HTMLElement>("#listCount");
  if (listCount) listCount.textContent = count;
  updateGoneBtn();
}

function tableRow(r: Row, i: number, extra: string, terms: string[]): string {
  const t = r.t;
  const tail = extra === "项目" ? r.d.name : t.module || "";
  const selected = i === S.listIdx ? " sel" : "";
  return (
    `<div class="row${t.gone ? " gone" : ""}${selected}" data-i="${i}">` +
    `<div class="name" title="${esc(!extra && tail ? t.name + " · " + tail : t.name)}"><span>${hi(t.name, terms)}</span>${badges(t)}</div>` +
    `<div class="zh">${nameHtml(zhName(t.nameZh, t.nameZhManual), terms) || '<span class="none">—</span>'}</div>` +
    `<div class="num">${t.fieldCount}</div>` +
    (extra ? `<div class="mut" title="${esc(tail)}">${esc(tail)}</div>` : "") +
    "</div>"
  );
}

function fieldRow(r: Row, i: number, terms: string[], expanded: boolean): string {
  const f = r.f;
  if (!f) return "";
  const cross = S.scope.type === "all";
  const excerpt = f.matchExcerpt?.replace(/\s+/g, " ").trim();
  const location = (cross ? r.d.name + " / " : "") + f.tableName;
  const tip = [location, f.tableNameZh, f.name, f.nameZh, f.dataType, excerpt].filter(Boolean).join(" · ");
  const zh = nameHtml(zhName(f.nameZh, f.nameZhManual), terms) || '<span class="none">—</span>';
  const context = excerpt ? `<span class="excerpt">${hi(excerpt, terms)}</span>` : "";
  return (
    `<div class="row two${expanded ? " expanded" : ""}${f.gone ? " gone" : ""}${i === S.listIdx ? " sel" : ""}" data-i="${i}" title="${esc(tip)}">` +
    `<div class="name"><span>${hi(f.name, terms)}</span>${f.isPk ? `<span class="pk" title="主键">${icon("key")}</span>` : ""}${f.gone ? GONE : ""}</div>` +
    `<div class="type">${esc(f.dataType || "—")}</div>` +
    (expanded
      ? `<div class="field-context"><span class="zh">${zh}</span>${context}</div><div class="location">${esc(location)}</div>`
      : `<div class="zh">${zh}</div><div class="tbl">${esc(f.tableName)}</div>`) +
    "</div>"
  );
}

/** 字段表格的“筛选本表字段”：所有关键字都要命中字段名、中文名、注释或手工备注 */
export function matchField(f: ColumnRow, terms: string[]): boolean {
  const hay = [f.name, f.nameZh || "", f.comment || "", f.note?.content || ""].join("\n").toLowerCase();
  return terms.every((term) => hay.includes(term));
}
