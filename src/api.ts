/* 调后端的命令。界面只通过这里拿数据。
 * 命令出错时后端返回的是给人看的一句话，这里把它包成带这句话的 Error。 */

import { invoke } from "@tauri-apps/api/core";

import type {
  AppInfo,
  Cleaned,
  Connected,
  Exported,
  ExportScope,
  FieldSearch,
  GoneObjects,
  ImportPlan,
  Imported,
  BootData,
  ListOptions,
  Note,
  NoteKey,
  Project,
  Scope,
  SchemaCount,
  Settings,
  Source,
  TableDetail,
  TableHit,
} from "./types";

/** “搜字段”一次最多取多少条，和原型一致 */
export const FIELD_CAP = 300;

/** 把后端返回的错误变成一句话 */
export function message(err: unknown): string {
  if (err instanceof Error) return err.message;
  return String(err);
}

async function call<T>(command: string, args: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (err) {
    throw new Error(message(err));
  }
}

/** 后端为了省地方，一个数据源都没有、一项比对项都没勾的时候，这两项就不输出了。
 * 界面上到处把它们当数组用，这里补成空数组 */
function withLists(settings: Settings): Settings {
  return { ...settings, sources: settings.sources ?? [], compare: settings.compare ?? [] };
}

export const api = {
  listProjects: () => call<Project[]>("list_projects", {}),

  /** 打开一个 pdm 新建项目 */
  openPdm: (path: string) => call<Project>("open_pdm", { path }),

  getSettings: async (): Promise<Settings> => withLists(await call<Settings>("get_settings", {})),

  /** 启动时界面要的一切，一次给齐：设置、数据目录、能不能连库、项目清单 */
  bootData: () => call<BootData>("boot_data", {}),
  setLastProject: (projectId: string | null) => call<void>("set_last_project", { projectId }),
  locations: () => call<{ dataDir: string }>("locations", {}),

  /** 一个范围里的表清单 */
  tableRows: (scope: Scope, options: ListOptions) => call<TableHit[]>("table_rows", { scope, options }),

  /** 搜表。没有关键字时就是表清单 */
  searchTables: (query: string, scope: Scope, options: ListOptions) =>
    call<TableHit[]>("search_tables", { query, scope, options }),

  /** 搜字段。只要第 offset 条开始的 limit 条 */
  searchFields: (query: string, scope: Scope, showGone: boolean, offset: number, limit: number) =>
    call<FieldSearch>("search_fields", { query, scope, showGone, offset, limit }),

  /** 一张表的详情。项目里没有这张表时是 null */
  tableDetail: (projectId: string, key: string) => call<TableDetail | null>("table_detail", { projectId, key }),

  /** 写一条手工备注，内容是空的就删掉 */
  setNote: (projectId: string, tableKey: string, columnKey: string | null, content: string) =>
    call<Note | null>("set_note", { projectId, tableKey, columnKey, content }),

  /** 导出。path 不给时 HTML 返回内容用来预览，Excel 只返回该用的文件名 */
  export: (scope: ExportScope, format: "html" | "xlsx", path: string | null) =>
    call<Exported>("export", { scope, format, path }),

  appInfo: () => call<AppInfo>("app_info", {}),

  /** 删掉一个数据源，连它在钥匙串里的密码一起 */
  deleteSource: (sourceId: string) => call<Source[]>("delete_source", { sourceId }),

  /** 记下勾了哪些比对项 */
  setCompare: async (ids: string[]) => withLists(await call<Settings>("set_compare", { ids })),

  /** 连一下：确认能登录，列出这个库里所有的用户（库）和各自的表数。只有用户点了“连接”才调。
   * 新数据源和填了的密码在连上以后才保存 */
  connectSource: (source: Source, password: string | null) => call<Connected>("connect_source", { source, password }),

  /** 数各个用户（库）各有几张表。Oracle 的大库这一步慢，别让用户等它 */
  countTables: (sourceId: string) => call<SchemaCount[]>("count_tables", { sourceId }),

  /** 开始同步。马上返回，活儿在后台干，进度和结果用事件报。
   * `projectId` 和 `newProject` 给一个：同步到已有的项目，或者新建一个项目再同步进去 */
  startSync: (sourceId: string, projectId: string | null, newProject: string | null, schemas: string[]) =>
    call<void>("start_sync", { sourceId, projectId, newProject, schemas }),

  /** 请正在进行的同步停下来 */
  cancelSync: () => call<boolean>("cancel_sync", {}),

  /** 列出库里已经不存在的表和字段。给了 tableKey 就只看这一张表 */
  goneObjects: (projectId: string, tableKey: string | null) => call<GoneObjects>("gone_objects", { projectId, tableKey }),

  /** 清理“库中不存在”的表和字段。先备份 */
  cleanupGone: (projectId: string, targets: GoneObjects) => call<Cleaned>("cleanup_gone", { projectId, targets }),

  /** 看看导入一个数据文件会怎么处理：本机没有这个项目就是新增，有的话合并。只看不改 */
  planImport: (path: string) => call<ImportPlan>("plan_import", { path }),

  /** 导入一个数据文件。takeTheirs 是两边都写了、内容不一样的备注里用同事那边的那些 */
  runImport: (path: string, takeTheirs: NoteKey[]) => call<Imported>("run_import", { path, takeTheirs }),

  /** 删除一个项目：数据文件和备份一起放进回收站。返回跟着删掉的备份份数 */
  deleteProject: (projectId: string) => call<number>("delete_project", { projectId }),
};
