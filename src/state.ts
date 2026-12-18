/* 状态。照原型的“状态”和“项目 / 模块”两段。
 *
 * 和原型不一样的地方：原型的数据全在内存里，所有表和字段都拿得到；这里只有项目清单和当前的表清单，
 * 一张表的字段要点开它的时候才向后端要（S.detail）。
 * 每个项目一个数据文件。pdm 只在新建项目时读一次，当作没连库之前的兜底；之后只操作数据文件。 */

import type { AppInfo, FieldHit, Project, Settings, TableDetail, TableRow } from "./types";
import { hi, icon } from "./util";

/** 范围三选一：全部项目、一个项目、一个项目里的一个模块 */
export type ScopeSel = { type: "all" } | { type: "dict"; d: Project } | { type: "module"; d: Project; m: ModuleSel | null };

/** 左边列表上的一个模块。`unassigned` 的那个是“未分模块”，不是真的模块 */
export interface ModuleSel {
  name: string;
  count: number;
  unassigned: boolean;
}

/** 表清单里的一行。搜字段时 `f` 是命中的那个字段 */
export interface Row {
  d: Project;
  t: TableRow;
  f: FieldHit | null;
  score: number;
}

export const S = {
  mode: "table" as "table" | "field", // 'table' 搜表 | 'field' 搜字段
  q: "",
  terms: [] as string[],
  scope: { type: "all" } as ScopeSel,
  showGone: false, // 列表里是否显示“库中不存在”的表
  showGoneFields: false, // 字段表格里是否显示“库中不存在”的字段
  open: new Set<string>(), // 项目列表里展开的项目
  sort: { key: "name", dir: 1 } as { key: "name" | "desc" | "fields" | "score"; dir: 1 | -1 },
  list: [] as Row[],
  total: 0, // 搜字段时的命中总数（list 可能被截断）
  listIdx: -1,
  sel: null as Row | null, // 选中的那一行。换了范围它可能不在清单里，所以要单独记着
  highlight: null as string | null, // 从字段结果点进来时，要高亮的字段
  tab: "fields" as "fields" | "ddl",
  fieldFilter: "",
  fieldTerms: [] as string[],
  cols: { desc: true, dflt: true, memo: true },
  dfltAuto: true, // “默认值”列是否跟随窗口宽度自动显示
  ddl: { dialect: "" as "" | "oracle" | "mysql" | "sqlserver", drop: false, comments: true },
  treeFilter: "",
  /** 当前选中那张表的详情。还没读到、或者和选中的行对不上时是 null */
  detail: null as TableDetail | null,
  /** 字段表格里点选中的那个字段的键。有它的时候上下键走字段层（在字段之间移动），
   * Esc 或点清单里的表回到表层；换表就清掉 */
  fieldSelKey: null as string | null,
};

/** 选了“搜字段”但还没输入关键字时，仍可正常浏览表清单。 */
export const showingFields = (): boolean => S.mode === "field" && S.terms.length > 0;

/** 项目清单和程序自己的设置 */
export const D = {
  projects: [] as Project[],
  dataDir: "",
  settings: null as Settings | null,
  /** 这个版本能不能连库同步。Windows 能，Mac 第一版不能 */
  canSync: false,
  /** 数据目录是不是 exe 所在的目录（便携模式，exe 旁边有“便携模式.txt”） */
  portable: false,
  /** 版本号、内置 SQLite 的版本。“关于”要用，第一次点开时问后端，之后用记着的这份 */
  app: null as AppInfo | null,
};

/** 一个项目都没有时，空着的地方该怎么提示。能连库的版本多一条路：直接从数据库新建 */
export function noProjectHint(): string {
  return D.canSync
    ? "从菜单栏“文件 → 打开项目”选一个 pdm 文件新建项目（快捷键 Ctrl+O）；手头没有 pdm，用“数据库 → 连库同步”直接从数据库新建（F5）"
    : "从菜单栏“文件 → 打开项目”选一个 pdm 文件新建项目（快捷键 Ctrl+O）";
}

export const projectById = (id: string): Project | null => D.projects.find((d) => d.id === id) ?? null;

/** 一共几个项目、几个表、几个字段。库里已经不存在的表和字段不计 */
export function totals(): { dicts: number; tables: number; fields: number } {
  let tables = 0;
  let fields = 0;
  for (const d of D.projects) {
    tables += d.tableCount + d.viewCount;
    fields += d.columnCount;
  }
  return { dicts: D.projects.length, tables, fields };
}

/** 模块（pdm 里的物理图）。有表没分模块的，最后补一个“未分模块” */
export function modulesOf(d: Project): ModuleSel[] {
  const m: ModuleSel[] = d.modules.map((x) => ({ name: x.name, count: x.tableCount, unassigned: false }));
  if (m.length && d.unassignedCount) m.push({ name: "未分模块", count: d.unassignedCount, unassigned: true });
  return m;
}

/** 范围里库里已经不存在的表有几个。项目清单上记着每个项目的数，所以模块范围也只能按整个项目算 */
export function goneCount(): number {
  const s = S.scope;
  if (s.type === "all") return D.projects.reduce((n, d) => n + d.goneTableCount, 0);
  return s.d.goneTableCount;
}

export function scopeName(): string {
  const s = S.scope;
  if (s.type === "all") return "全部项目";
  if (s.type === "dict") return s.d.name;
  return s.d.name + " › " + (s.m ? s.m.name : "");
}

/** 转成后端要的范围。“未分模块”不是真的模块，用 unassigned 表示 */
export function apiScope(): { project: string | null; module: string | null; unassigned: boolean } {
  const s = S.scope;
  if (s.type === "all") return { project: null, module: null, unassigned: false };
  if (s.type === "dict") return { project: s.d.id, module: null, unassigned: false };
  return { project: s.d.id, module: s.m && !s.m.unassigned ? s.m.name : null, unassigned: !!s.m?.unassigned };
}

/** 范围下拉框的值：all | d:<项目 ID> | m:<项目 ID>:<模块名> */
export function scopeValue(): string {
  const s = S.scope;
  if (s.type === "all") return "all";
  if (s.type === "dict") return "d:" + s.d.id;
  return "m:" + s.d.id + ":" + (s.m ? s.m.name : "");
}

export function scopeFromValue(v: string): ScopeSel {
  if (v === "all") return { type: "all" };
  const at = v.indexOf(":");
  const kind = v.slice(0, at);
  const rest = v.slice(at + 1);
  const split = rest.indexOf(":");
  const id = split < 0 ? rest : rest.slice(0, split);
  const d = projectById(id);
  if (!d) return { type: "all" };
  if (kind === "d") return { type: "dict", d };
  const name = split < 0 ? "" : rest.slice(split + 1);
  return { type: "module", d, m: modulesOf(d).find((x) => x.name === name) ?? null };
}

/** 中文名，以及它是不是取自手工备注的第一行 */
export interface Zh {
  text: string;
  manual: boolean;
}

// 中文名：后端已经按规则算好了（pdm 的 Name → pdm 的注释 → 手工备注的第一行），这里只管显示
export const zhName = (nameZh: string | null, manual: boolean): Zh | null => (nameZh ? { text: nameZh, manual } : null);

export const nameText = (t: TableRow): string => t.nameZh || "";

/** 中文名的显示。取自手工备注的带一个铅笔标记 */
export function nameHtml(z: Zh | null, terms: string[]): string {
  if (!z) return "";
  return z.manual
    ? `<span class="manual" title="没有中文名，这里显示的是手工备注的第一行">${icon("edit", "sm")}<span>${hi(z.text, terms)}</span></span>`
    : hi(z.text, terms);
}
