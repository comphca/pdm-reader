/* 后端返回的数据结构。字段名是后端按驼峰转过来的，和 Rust 里的结构一一对应。 */

export interface Module {
  name: string;
  tableCount: number;
}

/** 项目清单里的一项（storage/project.rs 的 Project） */
export interface Project {
  id: string;
  name: string;
  /** 数据文件在哪 */
  path: string;
  /** 新建项目时读的 pdm 文件名 */
  sourceFile: string | null;
  /** pdm 文件的修改时间 */
  sourceFileMtime: string | null;
  /** pdm 文件头里记的目标库，例如 `ORACLE Version 11g` */
  target: string;
  /** 上次连库同步的时间。没连过库是 null */
  syncedAt: string | null;
  /** 上次连的数据源的 ID。没连过库是 null */
  dbSourceId: string | null;
  /** 上次同步的范围，几个用逗号分开 */
  dbSchema: string | null;
  /** 上次连的数据源的名字 */
  dbSourceName: string | null;
  /** 上次连的是哪种库：oracle 或 mysql */
  dbKind: string | null;
  /** 上次连的 Oracle 服务名或 MySQL 的库名 */
  dbServer: string | null;
  /** 库里已经不存在的表数 */
  goneTableCount: number;
  tableCount: number;
  viewCount: number;
  columnCount: number;
  modules: Module[];
  unassignedCount: number;
}

export interface Note {
  content: string;
  author: string;
  /** 带时区的 ISO 时间 */
  updatedAt: string;
}

/** 上次同步比出来的角标 */
export interface Mark {
  /** new 是这次新增的表，change 是有变更的表 */
  kind: "new" | "change";
  /** 变更的说明，例如“新增 2 个字段、1 个字段长度变更” */
  note: string;
}

/** 表清单里的一行 */
export interface TableRow {
  key: string;
  name: string;
  /** 中文名。没有中文名时有手工备注的第一行 */
  nameZh: string | null;
  /** 中文名取的是手工备注的第一行 */
  nameZhManual: boolean;
  kind: "table" | "view";
  /** 不算库里已经不存在的字段 */
  fieldCount: number;
  module: string | null;
  gone: boolean;
  mark: Mark | null;
}

/** 后端把“属于哪个项目”摊平在每一行里 */
export interface InProject {
  projectId: string;
  projectName: string;
}

/** 搜表的一条结果。没有关键字时就是清单，分数是 0 */
export type TableHit = InProject & TableRow & { score: number };

/** 搜字段的一条结果 */
export type FieldHit = InProject & {
  tableKey: string;
  tableName: string;
  tableNameZh: string | null;
  tableNameZhManual: boolean;
  matchExcerpt?: string;
  key: string;
  name: string;
  nameZh: string | null;
  nameZhManual: boolean;
  dataType: string | null;
  isPk: boolean;
  gone: boolean;
  score: number;
};

export interface FieldSearch {
  total: number;
  rows: FieldHit[];
}

/** 字段表格里的一行 */
export interface ColumnRow {
  key: string;
  name: string;
  nameZh: string | null;
  nameZhManual: boolean;
  dataType: string | null;
  nullable: boolean;
  defaultValue: string | null;
  isPk: boolean;
  comment: string | null;
  gone: boolean;
  position: number;
  note: Note | null;
}

/** 一张表的详情 */
export interface TableDetail {
  key: string;
  name: string;
  nameZh: string | null;
  nameZhManual: boolean;
  kind: "table" | "view";
  module: string | null;
  gone: boolean;
  comment: string | null;
  note: Note | null;
  mark: Mark | null;
  columns: ColumnRow[];
  project: Project;
}

/** 范围三选一：都不给是全部项目；给了项目是项目，再给模块是项目里的一个模块 */
export interface Scope {
  project?: string | null;
  module?: string | null;
}

export type SortKey = "name" | "nameZh" | "fieldCount";

export interface ListOptions {
  showGone: boolean;
  sort: SortKey;
  descending: boolean;
}

/** 导出的范围 */
export type ExportScope =
  | { kind: "table"; projectId: string; key: string }
  | { kind: "list"; tables: { projectId: string; key: string }[] }
  | { kind: "project"; projectId: string };

/** 一次导出的结果 */
export interface Exported {
  fileName: string;
  /** 写到了哪里。只是预览、或者只要文件名时是 null */
  path: string | null;
  /** HTML 的内容。只有预览 HTML 时才有 */
  html: string | null;
}

export interface Source {
  /** 还没保存过的数据源没有 ID */
  id: string;
  name: string;
  /** oracle 或 mysql */
  kind: string;
  host: string;
  port: number;
  /** Oracle 是服务名，MySQL 是登录时默认的库 */
  service: string;
  /** 上次用的同步范围，几个用逗号分开 */
  schema: string;
  user: string;
}

export interface Settings {
  dataDir?: string;
  lastProject?: string | null;
  window: { width: number; height: number };
  sources: Source[];
  /** 勾了的比对项的编号，现在只有 length */
  compare: string[];
}

/** 启动时界面要的一切，一次给齐 */
export interface BootData {
  settings: Settings;
  dataDir: string;
  /** 数据目录是不是 exe 所在的目录（便携模式，exe 旁边有“便携模式.txt”） */
  portable: boolean;
  /** 这个版本能不能连库同步。Windows 上能，Mac 第一版不能 */
  canSync: boolean;
  projects: Project[];
}

/** 程序自己的信息 */
export interface AppInfo {
  name: string;
  version: string;
  /** 内置的 SQLite 的版本号 */
  sqlite: string;
  canSync: boolean;
}

/** 同步范围里可以勾选的一项：Oracle 是一个用户，MySQL 是一个库 */
export interface SchemaCount {
  name: string;
  tableCount: number;
}

/** 连上以后带回来的东西 */
export interface Connected {
  /** 存下来的数据源。新数据源这时候才有 ID */
  source: Source;
  version: string;
  /** 实际登录进去的账号 */
  user: string;
  /** 这个库里所有的用户（Oracle）或库（MySQL） */
  schemas: SchemaCount[];
  /** 表数是不是都数出来了。Oracle 的大库表数是另外数的，连接回来的时候还没数完 */
  countsComplete: boolean;
}

/** 读数据字典的步骤 */
export type SyncStep = "tables" | "columns" | "columnComments" | "primaryKeys";

/** 同步的进度。后端用事件 sync-progress 报 */
export type SyncProgress =
  | { kind: "connecting" }
  | { kind: "reading"; step: SyncStep; rows: number }
  | { kind: "writing" };

/** 一张因为和别的用户下的表重名，没有写进去的表 */
export interface SkippedTable {
  schema: string;
  name: string;
  /** 留下的是哪个用户（库）下的同名表 */
  keptSchema: string;
}

/** 同步完成后的汇总。只有数量，没有明细 */
export interface SyncSummary {
  tableCount: number;
  columnCount: number;
  tableCommentCount: number;
  columnCommentCount: number;
  pkColumnCount: number;
  newTableCount: number;
  /** 有变更的表：新增字段、删除字段、字段长度变化 */
  changedTableCount: number;
  sameTableCount: number;
  goneTableCount: number;
  /** 表本身已经不存在的不算 */
  goneColumnCount: number;
  /** 有中文说明的字段 */
  namedColumnCount: number;
  skipped: SkippedTable[];
  /** 写入前的备份放在哪里 */
  backupFile: string;
}

/** 同步做完了。后端用事件 sync-finished 报。没做成的时候 message 是原因 */
export interface SyncFinished {
  projectId: string;
  ok: boolean;
  cancelled: boolean;
  summary: SyncSummary | null;
  message: string;
}

/** 一个库里已经不存在的表 */
export interface GoneTable {
  key: string;
  name: string;
}

/** 一个库里已经不存在的字段，它所在的表还在 */
export interface GoneColumn {
  tableKey: string;
  tableName: string;
  key: string;
  name: string;
}

export interface GoneObjects {
  tables: GoneTable[];
  columns: GoneColumn[];
}

export interface Cleaned {
  tables: number;
  columns: number;
  /** 清理前的备份放在哪里。什么都没删时是空串 */
  backupFile: string;
}

/** 表结构和中文名采用哪一边的 */
export type ImportSide = "mine" | "theirs";

/** 一条手工备注的位置。字段名是空字符串表示表级备注 */
export interface NoteKey {
  tableKey: string;
  columnKey: string;
}

/** 一条备摆在哪个位置、写了什么。位置带着原样的名字 */
export interface PlacedNote extends NoteKey {
  tableName: string;
  /** 表级备注是空字符串 */
  columnName: string;
  note: Note;
}

/** 两边都写了、内容不一样的备注 */
export interface Clash extends NoteKey {
  tableName: string;
  columnName: string;
  mine: Note;
  theirs: Note;
}

/** 导入之前先看一眼会怎么处理。只看不改 */
export interface ImportPlan {
  /** 本机对应的那个项目。本机还没有这个项目时，路径是它将被拷到的地方 */
  project: Project;
  /** 本机还没有这个项目：新增一个，不用合并 */
  isNew: boolean;
  structure: ImportSide;
  /** 为什么采用这一边，一句话 */
  structureWhy: string;
  /** 对方写了、本机没写：自动填入 */
  fill: PlacedNote[];
  /** 本机写了、对方没写：保留不动 */
  kept: number;
  /** 两边都写了、内容一样：不动 */
  same: number;
  /** 两边都写了、内容不一样：逐条选 */
  clashes: Clash[];
}

/** 导入数据文件的结果 */
export interface Imported {
  project: Project;
  isNew: boolean;
  structure: ImportSide;
  /** 对方写了、本机没写，填进来多少条 */
  filled: number;
  /** 本机写了、对方没写，留着多少条 */
  kept: number;
  /** 两边都写了、内容一样，多少条 */
  same: number;
  /** 两边都写了、内容不一样，多少条 */
  clashed: number;
  /** 冲突的里面，用了同事那边多少条 */
  tookTheirs: number;
  /** 合并前本机数据文件的备份。新增项目时是空串 */
  backupFile: string;
}
