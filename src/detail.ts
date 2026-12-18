/* 右边一栏：表详情（字段表格、DDL 预览）和状态栏。照原型的“表详情”一段。 */

import { defaultDialect, genDDL } from "./ddl";
import { emptyHtml, matchField } from "./list";
import { D, S, nameHtml, noProjectHint, totals, zhName } from "./state";
import type { ColumnRow, TableDetail } from "./types";
import { openModal } from "./modal";
import { connLabel } from "./tree";
import { $, esc, hi, icon, plain, resizableColumns, timeText } from "./util";

const GONE = '<span class="mini-badge gone">库中不存在</span>';

/** 当前选中那张表的详情。还没读到、或者和选中的行对不上时是 null */
export function currentDetail(): TableDetail | null {
  const sel = S.sel;
  const cur = S.detail;
  return sel && cur && cur.key === sel.t.key && cur.project.id === sel.d.id ? cur : null;
}

// “默认值”列在窄窗口里自动让位；用户手动勾选后以用户的选择为准
function effCols() {
  const width = $("#detail")?.clientWidth ?? 0;
  return { desc: S.cols.desc, dflt: S.cols.dflt && (!S.dfltAuto || width >= 770), memo: S.cols.memo, compact: width < 640 };
}

function fieldCols(eff: ReturnType<typeof effCols>): string {
  const small = eff.compact;
  return [
    "28px",
    small ? "minmax(130px,1.55fr)" : "minmax(144px,1.55fr)",
    eff.desc && (small ? "minmax(70px,1fr)" : "minmax(84px,1fr)"),
    small ? "minmax(94px,1fr)" : "minmax(100px,1.05fr)",
    "32px",
    eff.dflt && "minmax(76px,.8fr)",
    eff.memo && (small ? "minmax(95px,1.35fr)" : "minmax(118px,1.65fr)"),
    "44px",
  ]
    .filter(Boolean)
    .join(" ");
}

function fieldRow(f: ColumnRow, eff: { desc: boolean; dflt: boolean; memo: boolean }): string {
  const terms = S.fieldTerms.length ? S.fieldTerms : S.highlight === f.key ? S.terms : [];
  const note = f.note;
  return (
    `<div class="frow${S.fieldSelKey === f.key ? " fsel" : ""}${S.highlight === f.key ? " hl" : ""}${note ? " has-note" : ""}${f.gone ? " gone" : ""}" data-f="${esc(f.key)}">` +
    `<div class="idx">${f.isPk ? `<span class="pk" title="主键 · 第 ${f.position} 列" aria-label="主键">${icon("key")}</span>` : f.position}</div>` +
    `<div class="name"><span title="${esc(f.name)}">${hi(f.name, terms)}</span>${f.gone ? GONE : ""}</div>` +
    (eff.desc ? `<div class="zh">${nameHtml(zhName(f.nameZh, f.nameZhManual), terms) || '<span class="none">—</span>'}</div>` : "") +
    `<div class="type" title="${esc(f.dataType)}">${esc(f.dataType || "—")}</div>` +
    `<div class="nn">${f.nullable ? "" : `<span aria-label="非空" title="非空">${icon("check", "sm")}</span>`}</div>` +
    (eff.dflt ? `<div class="dflt" title="${esc(f.defaultValue)}">${esc(f.defaultValue)}</div>` : "") +
    (eff.memo
      ? note
        ? `<div class="memo two"><div class="fnote" data-note-field="${esc(f.key)}" title="手工备注，点击编辑">${icon("edit")}<span>${hi(note.content, terms)}</span></div>${
            f.comment ? `<div class="cmt" title="${esc(plain(f.comment))}">${hi(plain(f.comment), terms)}</div>` : ""
          }</div>`
        : `<div class="memo" title="${esc(plain(f.comment))}">${hi(plain(f.comment), terms)}</div>`
      : "") +
    `<div class="field-actions">` +
    `<button class="cp" data-copy-field="${esc(f.name)}" title="复制字段名">${icon("copy", "sm")}</button>` +
    `<button class="cp np${note ? " on" : ""}" data-note-field="${esc(f.key)}" title="${note ? "编辑手工备注" : "添加手工备注"}">${icon("edit", "sm")}</button></div>` +
    "</div>"
  );
}

function fieldsGrid(t: TableDetail, eff: ReturnType<typeof effCols>): string {
  const terms = S.fieldTerms;
  const rows: string[] = [];
  for (const f of t.columns) {
    // 库里已经不存在的字段默认不显示
    if (f.gone && !S.showGoneFields) continue;
    if (!terms.length || matchField(f, terms)) rows.push(fieldRow(f, eff));
  }
  const empty = !t.columns.length
    ? "这张表没有字段信息"
    : t.columns.every((f) => f.gone) && !S.showGoneFields
      ? "这张表剩下的字段都是“库中不存在”"
      : "没有匹配的字段";
  return (
    `<div class="fgrid" style="--fcols:${fieldCols(eff)}">` +
    `<div class="cols"><div data-col="idx"></div><div data-col="name">字段名</div>${eff.desc ? '<div data-col="desc">中文名</div>' : ""}<div data-col="type">类型</div><div data-col="nn">非空</div>${eff.dflt ? '<div data-col="dflt">默认值</div>' : ""}${eff.memo ? '<div data-col="memo">备注</div>' : ""}<div></div></div>` +
    `<div class="frows" id="frows">${rows.join("") || `<div class="empty">${esc(empty)}</div>`}</div></div>`
  );
}

function fieldCount(t: TableDetail): string {
  const visible = S.showGoneFields ? t.columns : t.columns.filter((f) => !f.gone);
  if (!S.fieldTerms.length) return String(visible.length);
  return `${visible.filter((f) => matchField(f, S.fieldTerms)).length} / ${visible.length}`;
}

// 切换显示列时菜单保持打开，滚动位置不变。输入本表筛选词时从第一行看起。
export function refreshFieldGrid(keepScroll = false): void {
  const t = currentDetail();
  const grid = $("#detail .fgrid");
  if (!t || !grid) return;
  const { scrollTop, scrollLeft } = $("#frows")!;
  grid.outerHTML = fieldsGrid(t, effCols());
  const cnt = $("#fieldCount");
  if (cnt) cnt.textContent = fieldCount(t);
  attachColumnResizers();
  const next = $("#frows");
  if (next && keepScroll) {
    next.scrollLeft = scrollLeft;
    next.scrollTop = scrollTop;
  }
  if (S.fieldSelKey && !$(".frow.fsel")) clearFieldSelection();
}

/** 给详情的字段表格挂上拖列宽的把手。表头每次重画都要重新挂 */
function attachColumnResizers(): void {
  const pane = $("#detail");
  const grid = pane?.querySelector<HTMLElement>(".fgrid");
  const cols = grid?.querySelector<HTMLElement>(".cols");
  if (grid && cols) resizableColumns(cols, grid, "--fcols", "detail");
}

/** 字段层的选中：把 fsel 高亮挪到键为 `key` 的字段行，滚到可见 */
function markFieldSelection(key: string): void {
  const pane = $("#detail");
  pane?.querySelector(".frow.fsel")?.classList.remove("fsel");
  const row = pane?.querySelector<HTMLElement>(`.frow[data-f="${CSS.escape(key)}"]`);
  if (row) {
    row.classList.add("fsel");
    row.scrollIntoView({ block: "nearest" });
  }
}

/** 字段层的上下：在“现在看得见”的字段之间移动（筛选和库中不存在的开关都在算）。
 * 没有选中或到了边界就不动。返回有没有动 */
export function moveFieldSelection(delta: number): boolean {
  const t = currentDetail();
  if (!t) return false;
  const rows = t.columns.filter(
    (f) => (!f.gone || S.showGoneFields) && (!S.fieldTerms.length || matchField(f, S.fieldTerms)),
  );
  if (!rows.length) return false;
  const at = rows.findIndex((f) => f.key === S.fieldSelKey);
  // 还没选过：往下就从第一个开始，往上从最后一个开始
  const next = at < 0 ? (delta > 0 ? 0 : rows.length - 1) : at + delta;
  if (next < 0 || next >= rows.length) return false;
  S.fieldSelKey = rows[next].key;
  markFieldSelection(S.fieldSelKey);
  return true;
}

/** 退出字段层：上下键恢复换表 */
export function clearFieldSelection(): void {
  if (!S.fieldSelKey) return;
  S.fieldSelKey = null;
  $("#detail")?.querySelector(".frow.fsel")?.classList.remove("fsel");
  renderNavHint();
}

export function renderNavHint(): void {
  const hint = $("#navHint");
  if (!hint) return;
  const inFields = S.fieldSelKey && S.tab === "fields" && document.activeElement?.id !== "q";
  const action = inFields ? "切换字段　<kbd>Esc</kbd> 返回表清单" : S.sel?.f ? "切换结果" : "切换表";
  hint.innerHTML = `<kbd>↑</kbd><kbd>↓</kbd> ${action}`;
}

export function openTableInfo(t: TableDetail): void {
  const d = t.project;
  const item = (label: string, value?: string | null) =>
    value ? `<dt>${label}</dt><dd>${esc(value)}</dd>` : "";
  const columns = t.columns.filter(f => !f.gone);
  const m = openModal({
    title: "表信息",
    narrow: true,
    body: `<dl class="table-info">
      ${item("表名", t.name)}${item("项目", d.name)}${item("模块", t.module)}
      ${item("字段", `${columns.length} 个 · 主键 ${columns.filter(f => f.isPk).length} 列`)}
      ${item("初始文件", d.sourceFile)}${item("文件时间", d.sourceFileMtime)}
      ${item("目标库", d.target || (d.dbKind === "mysql" ? "MySQL" : d.dbKind === "oracle" ? "Oracle" : ""))}
      ${d.syncedAt ? item("上次连库", connLabel(d)) + item("同步时间", timeText(d.syncedAt)) : ""}
      ${item("数据文件", d.path)}
    </dl>`,
    foot: '<button class="btn" data-close>关闭</button>',
  });
  $(".modal-foot button", m)?.focus();
}

function fieldTools(): string {
  const eff = effCols();
  const toggle = (name: "desc" | "dflt" | "memo", label: string) =>
    `<label class="check"><input type="checkbox" data-col="${name}"${eff[name] ? " checked" : ""}>${label}</label>`;
  return `
    <div class="mini">${icon("search")}<input type="search" id="fieldFilter" aria-label="筛选本表字段" placeholder="筛选本表字段" value="${esc(S.fieldFilter)}"></div>
    <details class="column-picker">
      <summary class="btn sm ghost" title="显示或隐藏列">${icon("columns")}列</summary>
      <div class="column-options">
        ${toggle("desc", "中文名")}${toggle("dflt", "默认值")}${toggle("memo", "备注")}
      </div>
    </details>`;
}

export function renderDetail(): void {
  const pane = $("#detail");
  if (!pane) return;
  const sel = S.sel;
  const t = currentDetail();
  if (!sel) {
    pane.innerHTML = S.terms.length && D.projects.length
      ? ""
      : D.projects.length
      ? emptyHtml("选择一张表查看字段", "在左侧选一个项目，点击表清单里的表；或直接在顶部搜索")
      : emptyHtml("还没有项目", noProjectHint());
    renderStatus();
    return;
  }
  if (!t) {
    pane.innerHTML = `<div class="empty">${icon("file")}<b>${esc("正在读取 " + sel.t.name)}</b></div>`;
    renderStatus();
    return;
  }
  const d = t.project;
  const tnote = t.note;
  const tz = zhName(t.nameZh, t.nameZhManual);
  const gone = t.columns.filter((f) => f.gone).length;
  const isFields = S.tab === "fields";
  const dialect = S.ddl.dialect || defaultDialect(d.target || d.dbKind || "");
  const place = [d.name, t.module].filter(Boolean).join(" / ");
  const goneTools = gone ? `
    <div class="gone-tools">
      <label class="check gone"><input type="checkbox" id="showGoneF"${S.showGoneFields ? " checked" : ""}>库中不存在 ${gone}</label>
      <button class="btn sm" data-act="purge">清理</button>
    </div>` : "";
  const body = isFields ? goneTools + fieldsGrid(t, effCols()) : `
    <div class="fbar">
      <label class="sel">方言 <select id="ddlDialect">${["oracle", "mysql", "sqlserver"].map((x) => `<option value="${x}"${x === dialect ? " selected" : ""}>${x.toUpperCase()}</option>`).join("")}</select></label>
      <label class="check"><input type="checkbox" id="ddlDrop"${S.ddl.drop ? " checked" : ""}>包含 DROP TABLE</label>
      <label class="check"><input type="checkbox" id="ddlCmt"${S.ddl.comments ? " checked" : ""}>注释</label>
    </div>
    <div class="code-wrap"><pre>${esc(genDDL(t, dialect, S.ddl))}</pre></div>`;

  // 这张表本身在库里已经不存在：详情顶部给一条提示和删除入口
  const banner = t.gone
    ? `<div class="banner">${icon("warn")}<div><b>这张表在库里已经不存在。</b>默认隐藏；pdm 里的信息还留着，确认不要了可以删掉。</div><button class="btn sm danger" data-act="purge">从字典删除</button></div>`
    : "";

  pane.innerHTML =
    banner +
    `<div class="dhead"><div class="dh-row"><div class="dh-main">` +
    `<div class="dh-name"><span class="table-code"><span class="t">${hi(t.name, S.terms)}</span><button class="btn sm ghost" data-act="copy-name" title="复制表名" aria-label="复制表名">${icon("copy", "sm")}</button></span>${
      tz
        ? tz.manual
          ? `<span class="zh manual" title="没有中文名，这里显示的是手工备注的第一行">${icon("edit", "sm")}<span>${esc(tz.text)}</span></span>`
          : `<span class="zh">${hi(tz.text, S.terms)}</span>`
        : '<span class="none">无中文名</span>'
    }</div></div>` +
    `<div class="dh-actions">
      <button class="btn sm ghost${tnote ? " on" : ""}" data-act="note-table" title="${tnote ? "编辑" : "添加"}表备注">${icon("edit")}备注</button>
      <button class="btn sm" data-act="export">${icon("download")}导出</button>
    </div></div>` +
    `<div class="dh-context">
      <button data-act="info" title="${esc(place)} · 查看表信息">${icon("info", "sm")}<span>${esc(place)}</span></button>
      ${t.comment ? `<button class="dh-comment" data-act="toggle-comment" title="点击展开或收起注释">${esc(plain(t.comment))}</button>` : ""}
    </div>` +
    (t.mark ? `<div class="table-mark ${t.mark.kind}">${t.mark.kind === "new" ? "本次同步新增" : `${icon("warn", "sm")} ${esc(t.mark.note)}`}</div>` : "") +
    (tnote
      ? `<div class="dh-note">${icon("edit")}<div class="body"><div class="meta">手工备注 · ${esc(tnote.author)} · ${esc(timeText(tnote.updatedAt))}</div>${esc(tnote.content)}</div><button class="iconbtn" data-act="note-del-table" title="删除这条备注">${icon("trash")}</button></div>`
      : "") +
    `<div class="detail-tools">
      <div class="tabs">
        <button data-tab="fields" class="${isFields ? "on" : ""}">字段 <span id="fieldCount">${fieldCount(t)}</span></button>
        <button data-tab="ddl" class="${isFields ? "" : "on"}">DDL 预览</button>
      </div>
      ${isFields ? fieldTools() : `<button class="btn sm" data-act="copy-ddl">${icon("copy", "sm")}复制 SQL</button>`}
    </div>` +
    `</div><div class="dbody">${body}</div>`;

  if (isFields && (S.fieldSelKey || S.highlight)) {
    const row = pane.querySelector(S.fieldSelKey ? ".frow.fsel" : ".frow.hl");
    row?.scrollIntoView({ block: "center" });
  }
  attachColumnResizers();
  renderStatus();
}

export function renderStatus(): void {
  renderNavHint();
  const t = totals();
  const el = $("#stTotals");
  if (el) el.textContent = `${t.dicts} 个项目 · ${t.tables} 个表 · ${t.fields} 个字段`;
  const p = $("#stPath");
  if (p) {
    const path = S.sel?.d.path || D.dataDir;
    p.textContent = S.sel ? path.split(/[\\/]/).pop() || path : D.portable ? "本文件夹" : path;
    p.title = (S.sel ? "数据文件：" : "数据目录：") + path;
  }
}
