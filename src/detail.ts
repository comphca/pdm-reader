/* 右边一栏：表详情（字段表格、DDL 预览、导出）和状态栏。照原型的“表详情”一段。 */

import { defaultDialect, genDDL } from "./ddl";
import { emptyHtml, matchField } from "./list";
import { D, S, nameHtml, noProjectHint, totals, zhName } from "./state";
import type { ExportScope, Project, TableDetail } from "./types";
import { connLabel } from "./tree";
import { $, esc, hi, icon, plain, resizableColumns, timeText } from "./util";
import type { ColumnRow } from "./types";

const GONE = '<span class="mini-badge gone">库中不存在</span>';

/** 当前选中那张表的详情。还没读到、或者和选中的行对不上时是 null */
export function currentDetail(): TableDetail | null {
  const sel = S.sel;
  const cur = S.detail;
  return sel && cur && cur.key === sel.t.key && cur.project.id === sel.d.id ? cur : null;
}

/** 上次连的是哪个库：范围@服务名，例如 TC@ORCL。这些记在数据文件里，数据源以后改了名或者被删了也还能说清 */
function dbLabel(d: Project): string {
  return "连库 " + connLabel(d);
}

// “默认值”列在窄窗口里自动让位；用户手动勾选后以用户的选择为准
function effCols() {
  const wide = ($("#detail")?.clientWidth ?? 0) >= 770;
  return { desc: S.cols.desc, dflt: S.cols.dflt && (!S.dfltAuto || wide), memo: S.cols.memo };
}

function fieldCols(eff: { desc: boolean; dflt: boolean; memo: boolean }): string {
  return [
    "34px",
    "26px",
    "minmax(140px,1.25fr)",
    eff.desc && "minmax(110px,1.1fr)",
    "minmax(104px,.9fr)",
    "46px",
    eff.dflt && "minmax(84px,.85fr)",
    eff.memo && "minmax(136px,2fr)",
  ]
    .filter(Boolean)
    .join(" ");
}

function fieldRow(f: ColumnRow, eff: { desc: boolean; dflt: boolean; memo: boolean }): string {
  const terms = S.fieldTerms;
  const note = f.note;
  return (
    `<div class="frow${S.fieldSelKey === f.key ? " fsel" : ""}${S.highlight === f.key ? " hl" : ""}${note ? " has-note" : ""}${f.gone ? " gone" : ""}" data-f="${esc(f.key)}">` +
    `<div class="idx">${f.position}</div>` +
    `<div class="pk">${f.isPk ? `<span title="主键">${icon("key")}</span>` : ""}</div>` +
    `<div class="name"><span>${hi(f.name, terms)}</span>${f.gone ? GONE : ""}` +
    `<button class="cp" data-copy-field="${esc(f.name)}" title="复制字段名">${icon("copy", "sm")}</button>` +
    `<button class="cp np${note ? " on" : ""}" data-note-field="${esc(f.key)}" title="${note ? "编辑手工备注" : "添加手工备注"}">${icon("edit", "sm")}</button></div>` +
    (eff.desc ? `<div class="zh">${nameHtml(zhName(f.nameZh, f.nameZhManual), terms) || '<span class="none">—</span>'}</div>` : "") +
    `<div class="type">${esc(f.dataType || "—")}</div>` +
    `<div class="nn">${f.nullable ? "" : "非空"}</div>` +
    (eff.dflt ? `<div class="dflt" title="${esc(f.defaultValue)}">${esc(f.defaultValue)}</div>` : "") +
    (eff.memo
      ? note
        ? `<div class="memo two"><div class="fnote" data-note-field="${esc(f.key)}" title="手工备注，点击编辑">${icon("edit")}<span>${hi(note.content, terms)}</span></div>${
            f.comment ? `<div class="cmt" title="${esc(plain(f.comment))}">${hi(plain(f.comment), terms)}</div>` : ""
          }</div>`
        : `<div class="memo" title="${esc(plain(f.comment))}">${hi(plain(f.comment), terms)}</div>`
      : "") +
    "</div>"
  );
}

function fieldsGrid(t: TableDetail, eff: { desc: boolean; dflt: boolean; memo: boolean }): string {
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
    `<div class="cols"><div data-col="idx"></div><div data-col="pk"></div><div data-col="name">字段名</div>${eff.desc ? '<div data-col="desc">中文名</div>' : ""}<div data-col="type">类型</div><div data-col="nn">非空</div>${eff.dflt ? '<div data-col="dflt">默认值</div>' : ""}${eff.memo ? '<div data-col="memo">备注</div>' : ""}</div>` +
    `<div class="frows" id="frows">${rows.join("") || `<div class="empty">${esc(empty)}</div>`}</div></div>`
  );
}

function fieldCount(t: TableDetail): string {
  const n = S.fieldTerms.length ? t.columns.filter((f) => matchField(f, S.fieldTerms)).length : t.columns.length;
  const pk = t.columns.filter((f) => f.isPk).length;
  return (S.fieldTerms.length ? "匹配 " + n + " / " : "") + t.columns.length + " 个字段" + (pk ? " · 主键 " + pk + " 列" : "");
}

/** 字段表格上方“筛选本表字段”的内容变了：只重画表格和数量，别处不动 */
export function refreshFieldGrid(): void {
  const pane = $("#detail");
  const t = currentDetail();
  const grid = pane?.querySelector<HTMLElement>(".fgrid");
  if (!pane || !t || !grid) return;
  grid.outerHTML = fieldsGrid(t, effCols());
  const cnt = pane.querySelector<HTMLElement>(".fbar .cnt");
  if (cnt) cnt.textContent = fieldCount(t);
  attachColumnResizers();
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
}

/** 导出的范围。当前表、当前列表里的表、整个项目（设计方案 5.9） */
export function exportScope(mode: "table" | "list" | "dict"): ExportScope | null {
  const sel = S.sel;
  if (!sel) return null;
  if (mode === "table") return { kind: "table", projectId: sel.d.id, key: sel.t.key };
  if (mode === "list") return { kind: "list", tables: S.list.map((r) => ({ projectId: r.d.id, key: r.t.key })) };
  return { kind: "project", projectId: sel.d.id };
}

/** 导出页上选了哪个范围 */
export function pickedExportMode(): "table" | "list" | "dict" {
  const picked = document.querySelector<HTMLInputElement>(".export input[name=exscope]:checked");
  return picked && (picked.value === "list" || picked.value === "dict") ? picked.value : "table";
}

export function renderDetail(): void {
  const pane = $("#detail");
  if (!pane) return;
  const sel = S.sel;
  const t = currentDetail();
  if (!sel) {
    pane.innerHTML = D.projects.length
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
  const pk = t.columns.filter((f) => f.isPk).length;
  const tnote = t.note;
  const tz = zhName(t.nameZh, t.nameZhManual);
  const gone = t.columns.filter((f) => f.gone).length;
  const isDb = !!d.syncedAt;
  // 从 pdm 新建的项目带着 pdm 的文件名；直接从数据库新建的项目没有 pdm，只说它是哪种库
  const src =
    (d.sourceFile
      ? `<span class="badge pdm" title="新建项目时从 pdm 读入，之后不再读 pdm">${icon("file")}初始自 ${esc(d.sourceFile)}</span>`
      : "") +
    (isDb ? `<span class="badge db">${icon("db")}${esc(dbLabel(d))}</span>` : "") +
    `<span class="badge">${esc(d.target || (d.dbKind === "mysql" ? "MySQL" : d.dbKind === "oracle" ? "Oracle" : "未知"))}</span>`;
  const tabBtn = (id: "fields" | "ddl" | "export", label: string, ic: string): string =>
    `<button data-tab="${id}" class="${S.tab === id ? "on" : ""}">${icon(ic)}${label}</button>`;

  let body: string;
  if (S.tab === "fields") {
    const eff = effCols();
    body =
      `<div class="fbar">` +
      `<div class="mini">${icon("search")}<input id="fieldFilter" placeholder="筛选本表字段" value="${esc(S.fieldFilter)}"></div>` +
      `<label class="check"><input type="checkbox" data-col="desc"${eff.desc ? " checked" : ""}>中文名</label>` +
      `<label class="check"><input type="checkbox" data-col="dflt"${eff.dflt ? " checked" : ""}>默认值</label>` +
      `<label class="check"><input type="checkbox" data-col="memo"${eff.memo ? " checked" : ""}>备注</label>` +
      (gone ? `<label class="check gone"><input type="checkbox" id="showGoneF"${S.showGoneFields ? " checked" : ""}>库中不存在 ${gone}</label><button class="btn sm" data-act="purge" title="从字典里删掉库里已经不存在的字段">清理</button>` : "") +
      `<span class="cnt">${fieldCount(t)}</span></div>` +
      fieldsGrid(t, eff);
  } else if (S.tab === "ddl") {
    // 直接从数据库新建的项目没有 pdm 的目标库，按实际连的是哪种库来定
    const dialect = S.ddl.dialect || defaultDialect(d.target || d.dbKind || "");
    body =
      `<div class="fbar">` +
      `<label class="sel">方言 <select id="ddlDialect">${["oracle", "mysql", "sqlserver"].map((x) => `<option value="${x}"${x === dialect ? " selected" : ""}>${x.toUpperCase()}</option>`).join("")}</select></label>` +
      `<label class="check"><input type="checkbox" id="ddlDrop"${S.ddl.drop ? " checked" : ""}> DROP TABLE</label>` +
      `<label class="check"><input type="checkbox" id="ddlCmt"${S.ddl.comments ? " checked" : ""}> 注释</label>` +
      `<span class="cnt">由字典生成，仅用于预览和复制</span></div>` +
      `<div class="code-wrap"><pre>${esc(genDDL(t, dialect, S.ddl))}</pre></div>`;
  } else {
    body =
      `<div class="export"><h3>导出范围</h3>` +
      `<div class="scope-row">` +
      `<label class="check"><input type="radio" name="exscope" value="table" checked> 当前表（${esc(t.name)}）</label>` +
      `<label class="check"><input type="radio" name="exscope" value="list"> 当前列表里的表（${S.list.length}）</label>` +
      `<label class="check"><input type="radio" name="exscope" value="dict"> 整个项目（${d.tableCount + d.viewCount}）</label></div>` +
      `<h3>格式</h3><div class="cards">` +
      `<div class="card"><div class="ct">${icon("table")}Excel</div><p>.xlsx，一张汇总表，每行一个字段，带上中文名、注释和手工备注，便于筛选和比对。</p><div class="ca"><button class="btn sm" data-act="xlsx">${icon("download")}导出 .xlsx</button></div></div>` +
      `<div class="card"><div class="ct">${icon("eye")}HTML</div><p>单个网页文件，可以归档或直接发给同事看。</p><div class="ca"><button class="btn sm" data-act="html">预览</button><button class="btn sm" data-act="html-dl">下载 .html</button></div></div>` +
      `</div></div>`;
  }

  // 这张表本身在库里已经不存在：详情顶部给一条提示和删除入口
  const banner = t.gone
    ? `<div class="banner">${icon("warn")}<div><b>这张表在库里已经不存在。</b>默认隐藏；pdm 里的信息还留着，确认不要了可以删掉。</div><button class="btn sm danger" data-act="purge">从字典删除</button></div>`
    : "";

  // 第一行：表名和操作按钮；第二行：来源、字段数等标签单独占一行，不会被按钮挤成很多行
  pane.innerHTML =
    banner +
    `<div class="dhead"><div class="dh-row"><div class="dh-main">` +
    `<div class="dh-name"><span class="t">${hi(t.name, S.terms)}</span>${
      tz
        ? tz.manual
          ? `<span class="zh manual" title="没有中文名，这里显示的是手工备注的第一行">${icon("edit", "sm")}<span>${esc(tz.text)}</span></span>`
          : `<span class="zh">${hi(tz.text, S.terms)}</span>`
        : '<span class="none">无中文名</span>'
    }</div></div>` +
    `<div class="dh-actions">` +
    `<button class="btn sm${tnote ? " on" : ""}" data-act="note-table" title="手工备注单独保存：连库同步不会改它">${icon("edit")}${tnote ? "编辑备注" : "添加备注"}</button>` +
    `<button class="btn sm" data-act="copy-name">${icon("copy")}复制表名</button>` +
    `<button class="btn sm" data-act="copy-ddl">${icon("code")}复制建表 SQL</button>` +
    `<button class="btn sm" data-act="html">${icon("eye")}导出 HTML</button>` +
    `</div></div>` +
    `<div class="badges">${src}<span class="badge">${t.columns.length - gone} 个字段</span>${
      pk ? `<span class="badge">${icon("key")}主键 ${pk} 列</span>` : '<span class="badge">无主键</span>'
    }${t.module ? `<span class="badge">${icon("module")}${esc(t.module)}</span>` : ""}${
      t.gone ? '<span class="badge chg">库中不存在</span>' : ""
    }${tnote ? `<span class="badge note">${icon("edit")}有手工备注</span>` : ""}${
      t.mark?.kind === "new" ? '<span class="badge new">本次同步新增</span>' : ""
    }${t.mark?.kind === "change" ? `<span class="badge chg">${icon("warn")}${esc(t.mark.note)}</span>` : ""}${
      isDb
        ? `<span>${icon("clock", "sm")} 同步于 ${esc(timeText(d.syncedAt))}</span>`
        : `<span>${icon("clock", "sm")} pdm 文件时间 ${esc(d.sourceFileMtime || "—")}</span>`
    }</div>` +
    (t.comment
      ? `<p class="dh-comment" data-act="toggle-comment" title="点击展开或收起"><span class="lb">注释</span>${esc(plain(t.comment))}</p>`
      : "") +
    (tnote
      ? `<div class="dh-note">${icon("edit")}<div class="body"><div class="meta">手工备注 · ${esc(tnote.author)} · ${esc(timeText(tnote.updatedAt))}</div>${esc(tnote.content)}</div><button class="iconbtn" data-act="note-del-table" title="删除这条备注">${icon("trash")}</button></div>`
      : "") +
    `<div class="tabs">${tabBtn("fields", "字段", "table")}${tabBtn("ddl", "DDL 预览", "code")}${tabBtn("export", "导出", "download")}</div>` +
    `</div><div class="dbody">${body}</div>`;

  if (S.highlight && S.tab === "fields") {
    const r = pane.querySelector<HTMLElement>(`.frow[data-f="${CSS.escape(S.highlight)}"]`);
    if (r) {
      r.classList.add("hl");
      r.scrollIntoView({ block: "center" });
    }
  }
  attachColumnResizers();
  renderStatus();
}

export function renderStatus(): void {
  const t = totals();
  const el = $("#stTotals");
  if (el) el.textContent = `${t.dicts} 个项目 · ${t.tables} 个表 · ${t.fields} 个字段`;
  const p = $("#stPath");
  if (p) {
    p.textContent = S.sel ? "数据文件：" + S.sel.d.path : "数据目录：" + D.dataDir;
    p.title = "每个项目一个数据文件（内置 SQLite）。pdm 只在新建项目时读一次，之后只操作数据文件。";
  }
}
