/* 把各部分接起来的动作：换范围、搜索、选中一行、读详情。
 * 对应原型里的 setScope、search、selectRow、computeList。
 *
 * 和原型不一样：取数据是异步的。所以每次取之前记一个序号，回来晚了的结果（用户已经又改了条件）直接丢掉。 */

import { api, FIELD_CAP, message } from "./api";
import { renderDetail } from "./detail";
import { markListSelection, renderList } from "./list";
import { D, S, apiScope, projectById, showingFields } from "./state";
import type { Row, ScopeSel } from "./state";
import type { ListOptions, TableRow } from "./types";
import { $$, $, lc, toast } from "./util";
import { renderScopeOptions, renderTree } from "./tree";

let listSeq = 0;
let loadingList = false;
let detailSeq = 0;
let savedProjectId: string | null | undefined;
let lastProjectWrite = Promise.resolve();

/** 项目清单换了新的对象以后，范围里记着的那个项目也换成新的，它的名字、数量才是最新的 */
function refreshScopeProject(): void {
  const s = S.scope;
  // 范围里没有项目对象（还没选好，或选的项目刚被删了）就没有可刷新的
  if (s.type === "all" || !s.d) return;
  const d = projectById(s.d.id);
  if (d && d !== s.d) S.scope = s.type === "dict" ? { type: "dict", d } : { type: "module", d, m: s.m };
}

/** 重新读项目清单。新建了项目、导入、同步以后要调 */
export async function loadProjects(): Promise<void> {
  try {
    D.projects = await api.listProjects();
  } catch (e) {
    toast("读取项目清单失败：" + message(e), true);
    return;
  }
  refreshScopeProject();
}

/** 清单的排法。搜表时后端按分数排，`sort` 不起作用。
 * 关键字清掉以后 `sort` 还停在“分数”上（原型也是这样），这时按名称正序排 */
function listOptions(): ListOptions {
  const sort = S.sort.key === "desc" ? "nameZh" : S.sort.key === "fields" ? "fieldCount" : "name";
  return { showGone: S.showGone, sort, descending: S.sort.key !== "score" && S.sort.dir < 0 };
}

/** 搜表还是搜字段。清单的样子和搜索框的提示跟着变 */
export function setMode(mode: "table" | "field"): void {
  S.mode = mode;
  for (const b of $$<HTMLButtonElement>("#modeSeg button")) {
    b.classList.toggle("on", b.dataset.mode === mode);
    b.setAttribute("aria-pressed", String(b.dataset.mode === mode));
  }
  const q = $<HTMLInputElement>("#q");
  if (q) q.placeholder = mode === "table" ? "搜索表名、中文名、注释或手工备注" : "搜索字段名、中文名、注释或手工备注";
}

/** 换了关键字。界面会等用户停下 150 毫秒再调它（设计方案 5.8） */
function setQuery(q: string): void {
  S.q = q;
  S.terms = q.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (S.terms.length) S.sort = { key: "score", dir: -1 };
  const clear = document.querySelector<HTMLElement>("#qClear");
  if (clear) clear.hidden = !S.q;
}

export function search(q: string): void {
  setQuery(q);
  void computeList();
}

function toRow(hit: Awaited<ReturnType<typeof api.searchTables>>[number]): Row | null {
  const d = projectById(hit.projectId);
  if (!d) return null;
  const t: TableRow = {
    key: hit.key,
    name: hit.name,
    nameZh: hit.nameZh,
    nameZhManual: hit.nameZhManual,
    kind: hit.kind,
    fieldCount: hit.fieldCount,
    module: hit.module,
    gone: hit.gone,
    mark: hit.mark,
  };
  return { d, t, f: null, score: hit.score };
}

/** 搜字段的结果里带上所属的表，这样选中一行以后能去要那张表的详情 */
function fieldRow(hit: Awaited<ReturnType<typeof api.searchFields>>["rows"][number]): Row | null {
  const d = projectById(hit.projectId);
  if (!d) return null;
  return {
    d,
    t: {
      key: hit.tableKey,
      name: hit.tableName,
      nameZh: hit.tableNameZh,
      nameZhManual: hit.tableNameZhManual,
      kind: "table",
      fieldCount: 0,
      module: null,
      gone: false,
      mark: null,
    },
    f: hit,
    score: hit.score,
  };
}

/** 表清单已完整加载。按列重排时沿用后端的次序规则，跨项目同名表按项目顺序区分。 */
function sortTables(rows: Row[]): void {
  const { key, dir } = S.sort;
  if (key === "score") return;
  const name = (r: Row): string => lc(r.t.name);
  const val = key === "fields" ? (r: Row) => r.t.fieldCount : key === "desc" ? (r: Row) => lc(r.t.nameZh || "") : name;
  const order = new Map(D.projects.map((d, i) => [d.id, i]));
  rows.sort((a, b) => {
    const x = val(a);
    const y = val(b);
    if (x !== y) return (x < y ? -1 : 1) * dir;
    const left = name(a), right = name(b);
    if (left !== right) return (left < right ? -1 : 1) * dir;
    return ((order.get(a.d.id) ?? 0) - (order.get(b.d.id) ?? 0)) * dir;
  });
}

export function sortList(key: "name" | "desc" | "fields"): void {
  if (showingFields()) return;
  S.sort = { key, dir: S.sort.key === key && S.sort.dir === 1 ? -1 : 1 };
  // 换范围的请求还在路上时，等新清单回来再按最新的列排。
  if (loadingList) return;
  sortTables(S.list);
  S.listIdx = S.sel ? S.list.indexOf(S.sel) : -1;
  renderList();
}

type PickRow = (rows: Row[]) => number;

/** 按现在的范围、关键字、排法去后端取清单，然后画出来 */
export async function computeList(pick?: PickRow): Promise<void> {
  const my = ++listSeq;
  loadingList = true;
  const requestedSort = S.sort;
  const scope = apiScope();
  const options = listOptions();
  let rows: (Row | null)[] = [];
  let total = 0;
  try {
    if (!showingFields()) {
      if (S.terms.length) rows = (await api.searchTables(S.q, scope, options)).map(toRow);
      else rows = (await api.tableRows(scope, options)).map(toRow);
    } else {
      const found = await api.searchFields(S.q, scope, S.showGone, 0, FIELD_CAP);
      total = found.total;
      rows = found.rows.map(fieldRow);
    }
  } catch (e) {
    if (my !== listSeq) return;
    toast(!showingFields() ? "读取表清单失败：" + message(e) : "搜索失败：" + message(e), true);
    return;
  } finally {
    if (my === listSeq) loadingList = false;
  }
  // 回来晚了：用户已经又改了条件，这份结果不要了
  if (my !== listSeq) return;
  S.list = rows.filter((r): r is Row => r !== null);
  if (!showingFields()) {
    if (S.terms.length) total = S.list.length;
    if (S.terms.length || requestedSort !== S.sort) sortTables(S.list);
  }
  S.total = total;
  const prev = S.sel;
  // 同一张表可以命中多个字段。重查时只保留原来那一条的选中状态。
  const previous = prev ? S.list.findIndex((r) =>
    r.d.id === prev.d.id && r.t.key === prev.t.key && r.f?.key === prev.f?.key) : -1;
  const chosen = pick?.(S.list) ?? previous;
  S.listIdx = chosen;
  renderList();
  if (chosen >= 0 && chosen === previous && !pick) {
    S.sel = S.list[chosen];
    markListSelection(chosen, true);
    await loadDetail();
  } else {
    // 跨项目搜索时可能有同名表。清空关键字后，优先回到同一项目里的那一张。
    let same = -1;
    if (prev && !showingFields()) {
      same = S.list.findIndex((r) => r.d.id === prev.d.id && r.t.key === prev.t.key);
      if (same < 0) same = S.list.findIndex((r) => r.t.name === prev.t.name);
    }
    await selectRow(chosen >= 0 ? chosen : Math.max(0, same), true);
  }
}

/** 选中清单里的第 i 行 */
export async function selectRow(i: number, scroll: boolean): Promise<void> {
  const r = S.list[i];
  if (!r) {
    // 清单空了：把选中的东西清掉
    S.listIdx = -1;
    S.sel = null;
    ++detailSeq;
    S.fieldSelKey = null;
    S.highlight = null;
    S.detail = null;
    S.fieldFilter = "";
    S.fieldTerms = [];
    renderDetail();
    return;
  }
  // “筛选本表字段”是跟着表走的临时视图：换了一张表就清掉，
  // 不然新表只按上一张的条件剩几个字段，甚至一个都剩不下，像表没字段一样。
  // 重复点同一张表不清（无谓的重置）
  const sameTable = S.sel?.d.id === r.d.id && S.sel?.t.key === r.t.key;
  if (!sameTable && S.fieldFilter) {
    S.fieldFilter = "";
    S.fieldTerms = [];
  }
  S.listIdx = i;
  S.sel = r;
  // 换了表，字段层的选中就作废了
  S.fieldSelKey = null;
  if (r.f) {
    // 从字段结果点进来：定位并高亮那个字段
    S.highlight = r.f.key;
    S.tab = "fields";
    S.fieldFilter = "";
    S.fieldTerms = [];
  } else {
    S.highlight = null;
  }
  markListSelection(i, scroll);
  await loadDetail();
}

/** 要选中那张表的详情。手上已经有它的详情就不用再要 */
export async function loadDetail(): Promise<void> {
  const my = ++detailSeq;
  const sel = S.sel;
  // 先画一遍：有详情就直接显示，没有就先显示“正在读取”
  renderDetail();
  if (!sel) return;
  const have = S.detail;
  if (have && have.key === sel.t.key && have.project.id === sel.d.id) return;
  let detail = null;
  try {
    detail = await api.tableDetail(sel.d.id, sel.t.key);
  } catch (e) {
    toast("读取表详情失败：" + message(e), true);
  }
  if (my !== detailSeq) return;
  S.detail = detail;
  // 详情里带着最新的项目信息，换上去。备注改了以后项目清单上的数字可能跟着变
  if (detail) D.projects = D.projects.map((d) => (d.id === detail.project.id ? detail.project : d));
  refreshScopeProject();
  renderDetail();
}

/** 清单加载和记住项目彼此独立。等前一次写完，再取此刻的范围，免得旧值覆盖新值。 */
function rememberProject(): void {
  lastProjectWrite = lastProjectWrite
    .then(async () => {
      if (savedProjectId === undefined) savedProjectId = D.settings?.lastProject ?? null;
      const last = S.scope.type === "all" ? null : S.scope.d.id;
      if (savedProjectId === last) return;
      await api.setLastProject(last);
      savedProjectId = last;
      if (D.settings) D.settings.lastProject = last;
    })
    .catch((e: unknown) => console.warn("记不下上次打开的项目：", e));
}

/** 换范围。原来选中的表不在新范围里就选同名的，再不行选第一行 */
export async function setScope(scope: ScopeSel, pick?: PickRow): Promise<void> {
  // 没带项目对象的范围无效，回退到“全部项目”
  if (scope.type !== "all" && !scope.d) scope = { type: "all" };
  S.scope = scope;
  if (scope.type !== "all") S.open.add(scope.d.id);
  renderTree();
  renderScopeOptions();
  rememberProject();
  await computeList(pick);
}

/** 备注改了：清单上的中文名、详情里的备注都要跟着变，重新取一遍 */
export async function refreshList(): Promise<void> {
  S.detail = null;
  await computeList();
}

/** 连库同步做完了（照原型的 applySync）：清掉遗留的搜索，回到搜表，跳到同步的那个项目，
 * 优先选中有变更的表，好让人一眼看到这次变了什么 */
export async function afterSync(projectId: string): Promise<void> {
  await loadProjects();
  const d = projectById(projectId);
  if (!d) return;
  setMode("table");
  const q = $<HTMLInputElement>("#q");
  if (q) q.value = "";
  setQuery("");
  S.sort = { key: "name", dir: 1 };
  S.showGone = false;
  S.showGoneFields = false;
  S.detail = null;
  await setScope({ type: "dict", d }, (rows) => Math.max(0, rows.findIndex((r) => r.t.mark?.kind === "change")));
}

/** 清理完“库中不存在”（照原型 openPurge 的收尾）：项目清单重新读一遍，回到那个项目，
 * 选中原来位置附近的那张表。`at` 是清理前选中的是清单里的第几行 */
export async function afterCleanup(projectId: string, at: number): Promise<void> {
  await loadProjects();
  const d = projectById(projectId);
  S.showGone = false;
  S.showGoneFields = false;
  // 留着的那张表少了几个字段，缓存的详情已经不对了
  S.detail = null;
  await setScope(d ? { type: "dict", d } : { type: "all" }, (rows) => Math.max(0, Math.min(at, rows.length - 1)));
}

/** 导入了数据文件以后：做的和清理完一样，项目清单重新读一遍，回到那个项目 */
export async function openImported(projectId: string): Promise<void> {
  await afterCleanup(projectId, Math.max(0, S.listIdx));
}

/** 项目删掉了：项目清单重新读一遍；范围还停在删掉的那个项目上（或它的模块上）就切回“全部项目” */
export async function afterProjectDeleted(projectId: string): Promise<void> {
  await loadProjects();
  S.detail = null;
  S.sel = null;
  S.listIdx = -1;
  const gone = S.scope.type !== "all" && S.scope.d.id === projectId;
  await setScope(gone ? { type: "all" } : S.scope);
}

export function move(delta: number): void {
  if (!S.list.length) return;
  const i = Math.max(0, Math.min(S.list.length - 1, S.listIdx < 0 ? (delta > 0 ? 0 : S.list.length - 1) : S.listIdx + delta));
  if (i !== S.listIdx) void selectRow(i, true);
}
