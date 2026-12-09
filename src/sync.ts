/* “连库同步”弹窗。照原型的“连库同步（模拟）”一段，这里是真连库。
 *
 * 三步：选数据源和项目 → 点“连接”列出同步范围、勾选 → 点“开始同步”，在后台读库、比对、写入。
 * 读的过程中随时可以取消，取消或者出错时什么都不写。
 *
 * 后端把进度和结果用事件报过来（sync-progress、sync-finished）。程序启动时听一次就够（syncEvents）：
 * 弹窗开着就交给弹窗去显示，没开着就只在角上提示一句。 */

import { listen } from "@tauri-apps/api/event";
import { confirm } from "@tauri-apps/plugin-dialog";
import { afterSync, selectRow, setScope } from "./controller";
import { api, message } from "./api";
import { MODAL, closeModal, onModalClose, openModal } from "./modal";
import { D, S, projectById } from "./state";
import type { Connected, Project, Source, SyncFinished, SyncProgress, SyncStep, SyncSummary } from "./types";
import { $, $$, esc, icon, toast } from "./util";

/** 上次选的数据源和项目，下次打开弹窗还选着它们 */
let pick = { sourceId: "", projectId: "" };
/** 正在进行的同步。同一时间只会有一个 */
let running: { projectId: string } | null = null;
/** 弹窗开着的时候，后端报的进度和结果交给它 */
let onEvent: ((payload: SyncProgress | SyncFinished) => void) | null = null;

const kindName = (s: Source): string => (s.kind === "mysql" ? "MySQL" : s.kind === "fake" ? "假库" : "Oracle");
const blankSource = (): Source => ({ id: "", name: "", kind: "oracle", host: "", port: 1521, service: "", schema: "", user: "" });
const currentSource = (): Source | null => (D.settings?.sources ?? []).find((s) => s.id === pick.sourceId) ?? null;
const splitScope = (scope: string | null | undefined): string[] =>
  (scope ?? "").split(",").map((s) => s.trim()).filter(Boolean);
const fileName = (path: string): string => path.split(/[\\/]/).pop() || path;
const num = (x: number): string => x.toLocaleString();

function setBusy(busy: boolean): void {
  const b = $<HTMLButtonElement>("#btnSync");
  if (!b) return;
  b.disabled = busy;
  b.title = busy ? "有一个同步正在进行" : "用数据库里的表结构更新项目。只读，只查数据字典";
}

/** 程序启动时调一次：后端报的进度和结果都从这里进来 */
export async function syncEvents(): Promise<void> {
  try {
    await listen<SyncProgress>("sync-progress", (event) => onEvent?.(event.payload));
    await listen<SyncFinished>("sync-finished", (event) => {
      const payload = event.payload;
      running = null;
      setBusy(false);
      if (onEvent) onEvent(payload);
      else if (payload.ok) toast(`已同步“${projectById(payload.projectId)?.name ?? "项目"}”：${num(payload.summary?.tableCount ?? 0)} 张表`);
      else toast(payload.message, true);
    });
  } catch (e) {
    console.warn("听不到同步的进度：", e);
  }
}

/** 把“库中不存在”的表显示出来（清单里带删除线）。照原型的 showGone */
function showGone(d: Project): void {
  S.showGone = true;
  void setScope({ type: "dict", d }).then(() => {
    const i = S.list.findIndex((r) => r.t.gone);
    if (i >= 0) void selectRow(i, true);
  });
}

/** 数据源表单里的各项。`editing` 为真是在改一个已有的数据源 */
function sourceFormHtml(editing: boolean): string {
  const tip = editing
    ? "留空密码就沿用原来存的。改完点下面的“连接”，连上了才会保存。"
    : "填好以后点下面的“连接”，连上了才会把它存下来。";
  const remove = editing
    ? ` <button class="btn sm ghost" id="srcDelete" title="从设置里删掉这个数据源，连它在钥匙串里的密码一起">删除这个数据源</button>`
    : "";
  return (
    `<div class="grid3">` +
    `<div class="field" style="margin-top:0"><label>名称</label><input class="input" id="srcName" placeholder="交易中心·测试库"></div>` +
    `<div class="field" style="margin-top:0"><label>类型</label><select class="input" id="srcKind"><option value="oracle">Oracle</option><option value="mysql">MySQL</option></select></div>` +
    `<div class="field" style="margin-top:0"><label>主机</label><input class="input" id="srcHost" placeholder="192.0.2.10" spellcheck="false"></div>` +
    `</div><div class="grid3" style="margin-top:12px">` +
    `<div class="field" style="margin-top:0"><label>端口</label><input class="input" id="srcPort" inputmode="numeric"></div>` +
    `<div class="field" style="margin-top:0"><label id="srcServiceLabel">服务名</label><input class="input" id="srcService" spellcheck="false"></div>` +
    `<div class="field" style="margin-top:0"><label>用户名（只读账号）</label><input class="input" id="srcUser" placeholder="DEMO_RO" spellcheck="false" autocomplete="off"></div>` +
    `</div>` +
    `<div class="field"><label>密码</label><input class="input" id="srcPassword" type="password" placeholder="存到系统钥匙串" autocomplete="new-password"></div>` +
    `<div class="fhint" style="margin-top:8px">${tip} <button class="btn sm ghost" id="srcClose">收起</button>${remove}</div>`
  );
}

export async function openSync(): Promise<void> {
  if (running) {
    toast("已经有一个同步在进行了，等它做完或者先取消", true);
    return;
  }
  // 数据源和它们上次用的同步范围记在设置里。上一次同步成功以后是后端直接写进去的，
  // 界面手里的一份还是旧的，先重新读一遍
  try {
    D.settings = await api.getSettings();
  } catch (e) {
    console.warn("读不到设置，先用手里的一份：", e);
  }
  if (running) return;
  if (!(D.settings?.sources ?? []).some((s) => s.id === pick.sourceId)) pick.sourceId = D.settings?.sources[0]?.id ?? "";
  // 默认同步到当前打开的项目。一个项目都没有时只能是新建，下面会切到新建的样子
  if (!D.projects.length) {
    pick.projectId = "";
  } else if (!D.projects.some((d) => d.id === pick.projectId)) {
    pick.projectId = S.scope.type === "all" ? D.projects[0].id : S.scope.d.id;
  }

  /** 连上以后列出来的同步范围。没连过是 null */
  let connected: Connected | null = null;
  /** 连接失败的原因，写在同步范围下面 */
  let connectError = "";
  /** 数据源的表单开没开。开着就以表单里的为准 */
  let formOpen = !currentSource();
  /** 表单里正在填的数据源。ID 为空是新建 */
  let draft: Source = currentSource() ?? blankSource();
  /** 勾上的同步范围 */
  let checked = new Set<string>();
  let startedAt = 0;
  let steps: { label: string; key: SyncStep | "connect" | "write" }[] = [];
  let counts: number[] = [];
  /** 是不是新建一个项目再同步进去（不是同步到已有的项目）。一个项目都没有时只能是新建 */
  let creating = D.projects.length === 0;
  /** 新项目的名字 */
  let newName = splitScope(currentSource()?.schema)[0] ?? currentSource()?.name ?? "";
  /** 同步范围里的筛选字样。大的库有几百个用户（试过 450 个），不筛没法勾 */
  let schemaFilter = "";

  /** 这次同步到哪：已有项目的名字和数据文件，或者新项目的名字 */
  const target = (): { id: string | null; name: string; file: string } => {
    if (creating) {
      const name = newName.trim();
      return { id: null, name, file: name ? `${name}.sqlite` : "" };
    }
    const d = D.projects.find((x) => x.id === pick.projectId) ?? D.projects[0];
    return { id: d.id, name: d.name, file: fileName(d.path) };
  };
  const kind = (): string => (formOpen ? draft.kind : (currentSource()?.kind ?? "oracle"));
  const unit = (): string => (kind() === "mysql" ? "库" : "用户（Schema）");

  // 底栏一开始就要给：给了才有底栏这个元素，后面才换得了里面的按钮
  const m = openModal({ title: "连库同步", wide: true, body: "", foot: startFoot() });
  const setBody = (html: string): void => {
    const el = $(".modal-body", m);
    if (el) el.innerHTML = html;
  };
  const setFoot = (html: string): void => {
    const el = $(".modal-foot", m);
    if (el) el.innerHTML = html;
  };
  /** 第一步底部的按钮 */
  function startFoot(): string {
    return `<button class="btn" data-close>取消</button><button class="btn primary" id="btnStart" data-mact="sync-start">${icon("sync")}开始同步</button>`;
  }

  // ---------------------------------------------------------------- 第一步：表单
  const sourceOptions = (): string => {
    const list = D.settings?.sources ?? [];
    const html = list.map((s) => `<option value="${esc(s.id)}"${s.id === pick.sourceId ? " selected" : ""}>${esc(s.name)}（${kindName(s)}）</option>`).join("");
    if (formOpen && !draft.id) return `<option value="" selected>＋ 新建数据源…</option>${html}`;
    return html || `<option value="">还没有数据源</option>`;
  };

  /** 数据源下面那一行：地址、账号，和“修改”的入口 */
  const sourceHintHtml = (): string => {
    const s = currentSource();
    if (!s) {
      return formOpen
        ? "新数据源还没保存。填好以后点下面的“连接”，连上了才会保存"
        : "还没有数据源。点右边的 ＋ 新建一个";
    }
    return `${esc(s.host)}:${s.port} / ${esc(s.service || "—")}　·　账号 ${esc(s.user)}　<button class="btn sm ghost" id="syncEdit">修改</button>`;
  };

  const formHtml = (): string =>
    `<div class="note">${icon("shield")}<div><b>只读操作。</b>只查询数据库的数据字典（表、字段、注释、主键），不会向业务库写入任何内容。密码存在系统钥匙串里，不写进数据文件。<br>只读账号需要的权限：Oracle 是 <span class="mono">CREATE SESSION</span> 和 <span class="mono">SELECT_CATALOG_ROLE</span>；MySQL 是对目标库的 <span class="mono">SELECT</span>。</div></div>` +
    `<div class="grid2">` +
    `<div class="field"><label>数据源</label>` +
    `<div style="display:flex;gap:8px"><select class="input" id="syncSource">${sourceOptions()}</select><button class="btn" id="syncNew" title="新建数据源">${icon("plus")}</button></div>` +
    `<div class="fhint" id="srcHint">${sourceHintHtml()}</div></div>` +
    `<div class="field"><label>同步到项目</label><div id="projectBox"></div></div>` +
    `</div>` +
    `<div class="field" id="newSrc"${formOpen ? "" : " hidden"}>${sourceFormHtml(!!draft.id)}</div>` +
    `<div class="field"><label>同步范围：读取哪些<span class="unit">${unit()}</span>下的表 <button class="btn sm" id="btnConnect" style="margin-left:8px">${icon("db")}连接</button></label>` +
    `<div class="mini" id="schemaFilterBox" style="margin-top:6px" hidden>${icon("search")}<input id="schemaFilter" placeholder="找用户、找库…" aria-label="筛选同步范围"></div>` +
    `<div class="schemas" id="syncSchema"></div>` +
    `<div class="fhint" id="connInfo"></div></div>` +
    `<div class="field"><label>比对项</label>` +
    `<div class="checks"><label class="check" title="比字符长度和精度、小数位。类型名写法不同不算变更"><input type="checkbox" id="cmpLength"${(D.settings?.compare ?? []).includes("length") ? " checked" : ""}>字段长度</label>` +
    `<label class="check" title="已经预留。以后要比对时打开即可"><input type="checkbox" disabled>类型</label>` +
    `<label class="check" title="已经预留。以后要比对时打开即可"><input type="checkbox" disabled>精度和小数位</label>` +
    `<label class="check" title="已经预留。以后要比对时打开即可"><input type="checkbox" disabled>可空</label>` +
    `<label class="check" title="已经预留。以后要比对时打开即可"><input type="checkbox" disabled>默认值</label>` +
    `<label class="check" title="已经预留。以后要比对时打开即可"><input type="checkbox" disabled>主键</label></div>` +
    `<div class="fhint">现在只比对字段长度。新增、删除的表和字段每次都会标记，不依赖比对项。</div></div>` +
    `<div class="field"><label>中文名</label>` +
    `<div class="fhint" style="margin-top:0">用新建项目时从 pdm 读进数据文件的那些中文名，按表名、字段名匹配，不区分大小写。没有的用库里的注释，也可以手工补备注。</div></div>` +
    `<div class="note gray" style="margin-top:14px">${icon("check")}<div><b>只有你自己点了“连接”或“开始同步”才会去连库</b>，程序不会自己连，也不会自己同步。同步完成后自动写入数据文件，不需要逐项确认，写入前会先备份。库里没有的表和字段会标记为“库中不存在”并隐藏，不会直接删除；表的数量突然少很多时会中止，保留上一次的结果。</div></div>`;

  /** “同步到项目”那一栏：选一个已有的项目，或者填一个新项目的名字 */
  const renderProject = (): void => {
    const box = $("#projectBox", m);
    if (!box) return;
    if (creating) {
      box.innerHTML =
        `<div style="display:flex;gap:8px"><input class="input" id="newProjectName" placeholder="新项目的名字，例如 UPS" value="${esc(newName)}" spellcheck="false">` +
        (D.projects.length ? '<button class="btn" id="syncPickExisting" title="改成同步到已有的项目">用已有的</button>' : "") +
        `</div>` +
        `<div class="fhint">新建一个项目，表结构直接从数据库读进来，不用 pdm。中文名只能用库里的注释，不够的可以手工补备注</div>`;
      $("#newProjectName", m)?.addEventListener("input", (e) => {
        newName = (e.target as HTMLInputElement).value;
        updateStart();
      });
      $("#syncPickExisting", m)?.addEventListener("click", () => {
        creating = false;
        renderProject();
        updateStart();
      });
      return;
    }
    box.innerHTML =
      `<div style="display:flex;gap:8px"><select class="input" id="syncProject">${D.projects.map((d) => `<option value="${esc(d.id)}"${d.id === pick.projectId ? " selected" : ""}>${esc(d.name)}</option>`).join("")}</select>` +
      `<button class="btn" id="syncNewProject" title="新建一个项目，表结构直接从这次的数据库读进来">${icon("plus")}</button></div>` +
      `<div class="fhint">只更新这一个项目的数据文件，不动其他项目</div>`;
    $("#syncProject", m)?.addEventListener("change", (e) => {
      pick.projectId = (e.target as HTMLSelectElement).value;
    });
    $("#syncNewProject", m)?.addEventListener("click", () => {
      creating = true;
      // 名字先替用户填一个：勾了的范围里第一个，没勾就用数据源的名字
      newName = [...checked][0] ?? currentSource()?.name ?? "";
      renderProject();
      updateStart();
    });
  };

  const fillForm = (): void => {
    const set = (id: string, value: string): void => {
      const el = $<HTMLInputElement | HTMLSelectElement>(id, m);
      if (el) el.value = value;
    };
    set("#srcName", draft.name);
    const kinds = $<HTMLSelectElement>("#srcKind", m);
    // 下拉框里只有 Oracle 和 MySQL。别的类型（调试版的假库）补一项，不然回填不进去，保存时类型就成了空的
    if (kinds && ![...kinds.options].some((option) => option.value === draft.kind)) {
      kinds.add(new Option(kindName(draft), draft.kind));
    }
    set("#srcKind", draft.kind);
    set("#srcHost", draft.host);
    set("#srcPort", String(draft.port));
    set("#srcService", draft.service);
    set("#srcUser", draft.user);
    set("#srcPassword", "");
    $("#srcService", m)?.setAttribute("placeholder", draft.kind === "mysql" ? "（可不填）" : "ORCL");
    const label = $("#srcServiceLabel", m);
    if (label) label.textContent = draft.kind === "mysql" ? "库名（可不填）" : "服务名";
  };

  /** 表单里填的数据源 */
  const readForm = (): Source => {
    const text = (id: string): string => ($<HTMLInputElement>(id, m)?.value ?? "").trim();
    return {
      id: draft.id,
      name: text("#srcName"),
      kind: $<HTMLSelectElement>("#srcKind", m)?.value ?? "oracle",
      host: text("#srcHost"),
      port: Number(text("#srcPort")) || 0,
      service: text("#srcService"),
      schema: draft.schema,
      user: text("#srcUser"),
    };
  };

  /** 选中的同步范围。连过就以勾选的为准；没连过就用这个数据源上次用的 */
  const pickedSchemas = (): string[] => (connected ? [...checked] : splitScope(currentSource()?.schema));

  /** 连上以后默认勾哪些范围，只定一次。之后用户全部取消也不替他重新勾上 */
  let defaultsApplied = false;

  /** 连上以后先替用户勾上：上次用过的范围；没有的话，登录账号自己名下有表就勾它 */
  const pickDefaults = (): void => {
    if (defaultsApplied || !connected) return;
    defaultsApplied = true;
    const names = new Set(connected.schemas.map((s) => s.name));
    for (const name of splitScope(currentSource()?.schema)) if (names.has(name)) checked.add(name);
    if (!checked.size) {
      const list = connected;
      const mine = list.user.split("@")[0].toLowerCase();
      // 表数还没数出来的时候（countsComplete 是 false）没法看它名下有没有表，照样先勾上
      const own = list.schemas.find((s) => (s.tableCount > 0 || !list.countsComplete) && s.name.toLowerCase() === mine);
      if (own) checked.add(own.name);
    }
  };

  /** 同步范围的列表。登录账号自己的排最前，能按名字筛选 */
  const schemaHtml = (): string => {
    if (!connected) {
      const remembered = splitScope(currentSource()?.schema);
      return `<div class="fhint" style="margin-top:0">点“连接”列出这个库里所有的${unit()}，在这里勾选。表属于哪个${unit()}就勾哪个。${
        remembered.length ? `<br>上次用的范围是 <span class="mono">${esc(remembered.join(", "))}</span>，不重新连就还按它同步。` : ""
      }</div>`;
    }
    const list = connected;
    const mine = list.user.split("@")[0].toLowerCase();
    const filter = schemaFilter.trim().toLowerCase();
    // 登录账号自己的排最前，其余表多的在前，没有表的按名字排在最后
    const rows = list.schemas
      .filter((s) => !filter || s.name.toLowerCase().includes(filter))
      .sort(
        (a, b) =>
          Number(b.name.toLowerCase() === mine) - Number(a.name.toLowerCase() === mine) ||
          b.tableCount - a.tableCount ||
          a.name.localeCompare(b.name),
      );
    if (!rows.length) {
      return filter
        ? `<div class="fhint" style="margin-top:0">没有名字里包含“${esc(schemaFilter.trim())}”的${unit()}</div>`
        : `<div class="fhint" style="margin-top:0">这个账号看不到任何${unit()}下的表。只读账号要对目标的表有 SELECT 权限（Oracle 另外要 SELECT_CATALOG_ROLE）</div>`;
    }
    // 表数是另外数的，Oracle 的大库要等一会儿。不用等它，先按名字勾就行
    const waiting = list.countsComplete
      ? ""
      : `<div class="fhint" style="flex-basis:100%;margin-top:0">表数还在数（库大的时候要一两分钟），不用等，先按名字勾就行。</div>`;
    return (
      waiting +
      rows
        .map((s) => {
          const count = !list.countsComplete ? "表数正在数…" : s.tableCount ? `${num(s.tableCount)} 张表` : "没有表，一般不勾";
          return `<label class="check"><input type="checkbox" value="${esc(s.name)}"${checked.has(s.name) ? " checked" : ""}><span class="mono">${esc(s.name)}</span><span class="mut">${count}</span></label>`;
        })
        .join("")
    );
  };

  /** 表数另外数（Oracle 的大库这一步慢），数完了补到列表上。
   * 弹窗关了或者换了数据源，这份结果就不要了 */
  async function fillCounts(sourceId: string): Promise<void> {
    try {
      const counts = await api.countTables(sourceId);
      if (!connected || connected.source.id !== sourceId) return;
      const of = new Map(counts.map((c) => [c.name, c.tableCount]));
      connected = {
        ...connected,
        schemas: connected.schemas.map((s) => ({ ...s, tableCount: of.get(s.name) ?? 0 })),
        countsComplete: true,
      };
      renderScope();
    } catch (e) {
      // 数不出来不影响同步，只是列表上看不到表数
      console.warn("表数没数出来：", e);
    }
  }

  /** 把页面上的勾记下来。重画同步范围以前要先做，不然一重画勾就丢了 */
  const readChecked = (): void => {
    const box = $("#syncSchema", m);
    if (!connected || !box?.querySelector("input")) return;
    // 筛选会藏起来一部分，藏起来的勾不变，只看露出来的
    for (const input of $$<HTMLInputElement>("input", box)) {
      if (input.checked) checked.add(input.value);
      else checked.delete(input.value);
    }
  };

  /** “开始同步”能不能点。新建项目的时候得有名字 */
  const updateStart = (): void => {
    const b = $<HTMLButtonElement>("#btnStart", m);
    const t = target();
    if (b) b.disabled = !currentSource() || pickedSchemas().length === 0 || (t.id === null && !t.name);
  };

  /** 同步范围那一片、“用户/库”的字样。换了数据源或者刚连上的时候调；
   * 只是勾了一下就别调它，重画会把焦点弄丢 */
  const renderScope = (): void => {
    const box = $("#syncSchema", m);
    readChecked();
    pickDefaults();
    if (box) box.innerHTML = schemaHtml();
    // 用户（库）多了才出现筛选框
    const filterBox = $("#schemaFilterBox", m);
    if (filterBox) filterBox.hidden = !connected || connected.schemas.length <= 12;
    for (const el of $$<HTMLElement>(".unit", m)) el.textContent = unit();
    const info = $("#connInfo", m);
    if (info) {
      info.innerHTML = connected
        ? `已连上 ${kindName(connected.source)} ${esc(connected.version)}，登录账号 <span class="mono">${esc(connected.user)}</span>`
        : connectError
          ? `<span class="fail">${esc(connectError)}</span>`
          : "";
    }
    updateStart();
  };

  /** 数据源那一栏：下拉框和下面的一行 */
  const renderSource = (): void => {
    const select = $<HTMLSelectElement>("#syncSource", m);
    if (select) select.innerHTML = sourceOptions();
    const hint = $("#srcHint", m);
    if (hint) hint.innerHTML = sourceHintHtml();
    $("#syncEdit", m)?.addEventListener("click", () => showForm(true, currentSource()));
  };

  const wireForm = (): void => {
    $("#srcKind", m)?.addEventListener("change", () => {
      const next = $<HTMLSelectElement>("#srcKind", m)?.value ?? "oracle";
      // 端口还是另一种库的默认值时，跟着换成这种库的；自己改过的不动
      const port = $<HTMLInputElement>("#srcPort", m);
      if (port && (port.value === "1521" || port.value === "3306")) port.value = next === "mysql" ? "3306" : "1521";
      draft.kind = next;
      // 不重填表单：用户已经改过的内容要留着，只换和服务名有关的两处字样
      $("#srcService", m)?.setAttribute("placeholder", next === "mysql" ? "（可不填）" : "ORCL");
      const label = $("#srcServiceLabel", m);
      if (label) label.textContent = next === "mysql" ? "库名（可不填）" : "服务名";
      renderScope();
    });
    // 连接信息改了，上一次连出来的同步范围就不作数了，要重新点“连接”
    $("#newSrc", m)?.addEventListener("change", (e) => {
      if ((e.target as HTMLElement).id === "srcPassword") return;
      connected = null;
      connectError = "";
      checked = new Set();
      defaultsApplied = false;
      renderScope();
    });
    $("#srcClose", m)?.addEventListener("click", () => showForm(false, null));
    $("#srcDelete", m)?.addEventListener("click", () => void removeSource());
    for (const id of ["#srcName", "#srcHost", "#srcPort", "#srcService", "#srcUser", "#srcPassword"]) {
      $(id, m)?.addEventListener("keydown", (e) => {
        if (e.key === "Enter") void connect();
      });
    }
  };

  /** 把数据源的表单打开或者收起。`src` 为空是新建 */
  const showForm = (open: boolean, src: Source | null): void => {
    formOpen = open;
    const box = $("#newSrc", m);
    if (!box) return;
    box.hidden = !open;
    if (open) {
      draft = src ? { ...src } : blankSource();
      pick.sourceId = draft.id;
      box.innerHTML = sourceFormHtml(!!draft.id);
      wireForm();
      fillForm();
    } else {
      draft = currentSource() ?? blankSource();
    }
    renderSource();
    renderScope();
  };

  async function connect(): Promise<void> {
    const btn = $<HTMLButtonElement>("#btnConnect", m);
    const source = formOpen ? readForm() : currentSource();
    if (!source) {
      toast("先新建一个数据源", true);
      return;
    }
    // 表单开着的时候，填了密码就用填的；没填就沿用钥匙串里存的
    const password = formOpen ? ($<HTMLInputElement>("#srcPassword", m)?.value ?? "") : "";
    connectError = "";
    if (btn) {
      btn.disabled = true;
      btn.innerHTML = icon("sync") + "连接中…";
    }
    renderScope();
    try {
      connected = await api.connectSource(source, password || null);
      D.settings = await api.getSettings();
      pick.sourceId = connected.source.id;
      checked = new Set();
      schemaFilter = "";
      const filterInput = $<HTMLInputElement>("#schemaFilter", m);
      if (filterInput) filterInput.value = "";
      if (!connected.countsComplete) void fillCounts(connected.source.id);
      if (formOpen) showForm(false, null);
      else renderSource();
      renderScope();
      // 新建项目时名字还空着（打开弹窗的时候还没有数据源）：先替用户填上数据源的名字
      if (creating && !newName.trim()) {
        newName = connected.source.name || [...checked][0] || "";
        renderProject();
      }
      updateStart();
      toast(`已连上 ${kindName(connected.source)} ${connected.version}`);
    } catch (e) {
      connected = null;
      connectError = message(e);
      renderScope();
    } finally {
      if (btn) {
        btn.disabled = false;
        btn.innerHTML = icon("db") + "连接";
      }
    }
  }

  async function removeSource(): Promise<void> {
    const src = currentSource();
    if (!src) return;
    const yes = await confirm(`删掉数据源“${src.name}”？连它在系统钥匙串里的密码一起删。已经同步进项目里的数据不受影响。`, {
      title: "删除数据源",
      kind: "warning",
    });
    if (!yes) return;
    try {
      D.settings = { ...(D.settings ?? (await api.getSettings())), sources: await api.deleteSource(src.id) };
    } catch (e) {
      toast("删除失败：" + message(e), true);
      return;
    }
    connected = null;
    checked = new Set();
    defaultsApplied = false;
    showForm(false, null);
    toast(`已删除数据源“${src.name}”`);
  }

  async function saveCompare(on: boolean): Promise<void> {
    try {
      D.settings = await api.setCompare(on ? ["length"] : []);
    } catch (e) {
      toast("比对项没存下来：" + message(e), true);
    }
  }

  async function start(): Promise<void> {
    const src = currentSource();
    if (!src) return;
    if (formOpen) {
      toast("先点“连接”，确认连得上、选好同步范围", true);
      return;
    }
    const schemas = pickedSchemas();
    if (!schemas.length) {
      toast(`至少勾一个${unit()}`, true);
      return;
    }
    const t = target();
    running = { projectId: t.id ?? "" };
    setBusy(true);
    showSteps(t, src, schemas);
    onEvent = handle;
    try {
      await api.startSync(src.id, t.id, t.id ? null : t.name, schemas);
    } catch (e) {
      running = null;
      setBusy(false);
      showError(message(e));
    }
  }

  // ---------------------------------------------------------------- 第二步：进度
  /** 读数据字典的几步。Oracle 和 MySQL 用的不是同一套视图，步骤名称跟着变 */
  const readSteps = (src: Source, scope: string): [string, SyncStep][] =>
    src.kind === "mysql"
      ? [
          [`读取表和视图 information_schema.TABLES（TABLE_SCHEMA IN ${esc(scope)}）`, "tables"],
          ["读取字段和注释 information_schema.COLUMNS", "columns"],
          ["读取主键 information_schema.KEY_COLUMN_USAGE", "primaryKeys"],
        ]
      : [
          [`读取表和视图 DBA_TAB_COMMENTS（OWNER IN ${esc(scope)}）`, "tables"],
          ["读取字段 DBA_TAB_COLUMNS", "columns"],
          ["读取字段注释 DBA_COL_COMMENTS", "columnComments"],
          ["读取主键 DBA_CONSTRAINTS", "primaryKeys"],
        ];

  const showSteps = (t: { id: string | null; name: string; file: string }, src: Source, schemas: string[]): void => {
    steps = [
      { label: `连接 ${src.host}:${src.port} / ${src.service}（${kindName(src)}）`, key: "connect" },
      ...readSteps(src, schemas.join(", ")).map(([label, key]) => ({ label, key })),
      { label: `${t.id ? "" : `新建项目 ${t.name}，`}比对后写入 ${t.file}`, key: "write" },
    ];
    counts = steps.map(() => 0);
    startedAt = Date.now();
    setBody(
      `<div class="steps">${steps
        .map((st) => `<div class="step"><span class="si">${icon("check")}</span><span>${esc(st.label)}</span><span class="r"></span></div>`)
        .join("")}</div>`,
    );
    setFoot(`<span class="left">正在从数据库读取数据字典…</span><button class="btn" data-mact="sync-cancel">${icon("x")}取消</button>`);
    MODAL["sync-cancel"] = () => {
      void api.cancelSync();
      setFoot(`<span class="left">正在取消，等当前这一步停下来…</span>`);
    };
  };

  const handle = (payload: SyncProgress | SyncFinished): void => {
    if ("ok" in payload) {
      finish(payload);
      return;
    }
    const rows = $$(".step", m);
    if (!rows.length) return;
    const done = (i: number, text: string): void => {
      rows[i]?.classList.remove("run");
      rows[i]?.classList.add("done");
      const si = rows[i]?.querySelector<HTMLElement>(".si");
      if (si) si.innerHTML = icon("check");
      const r = rows[i]?.querySelector<HTMLElement>(".r");
      if (r) r.textContent = text;
    };
    const run = (i: number, text: string): void => {
      rows[i]?.classList.add("run");
      const si = rows[i]?.querySelector<HTMLElement>(".si");
      if (si) si.innerHTML = icon("sync");
      const r = rows[i]?.querySelector<HTMLElement>(".r");
      if (r) r.textContent = text;
    };
    if (payload.kind === "connecting") {
      run(0, "连接中…");
    } else if (payload.kind === "reading") {
      const at = steps.findIndex((st) => st.key === payload.step);
      if (at < 1) return;
      // 连接用了多久只记一次，后面每来一个进度不要重算
      if (!rows[0]?.classList.contains("done")) done(0, `${Date.now() - startedAt} ms`);
      // 这一步前面的那几步都已经读完了
      for (let i = 1; i < at; i++) done(i, `${num(counts[i] ?? 0)} 行`);
      counts[at] = payload.rows;
      run(at, `${num(payload.rows)} 行`);
    } else {
      if (!rows[0]?.classList.contains("done")) done(0, `${Date.now() - startedAt} ms`);
      for (let i = 1; i < steps.length - 1; i++) done(i, `${num(counts[i] ?? 0)} 行`);
      run(steps.length - 1, "比对、备份、写入中…");
    }
  };

  // ---------------------------------------------------------------- 第三步：结果
  const resultHtml = (target: { name: string }, s: SyncSummary): string => {
    const line = (cls: string, count: number, what: string): string =>
      `<div class="dline ${cls}"><b>${num(count)}</b><span class="what">${what}</span></div>`;
    const skipped = s.skipped.length
      ? `<div class="note amber" style="margin-top:14px">${icon("warn")}<div><b>${s.skipped.length} 张表和别的${unitOf()}下的表重名，没有写进去。</b>` +
        `数据文件按表名认表，重名的只留了一张：${s.skipped
          .map((x) => `<span class="mono">${esc(x.schema)}.${esc(x.name)}</span>（留了 ${esc(x.keptSchema)} 下的）`)
          .join("、")}。不想要这样的结果，就只勾一个范围再同步。</div></div>`
      : "";
    return (
      `<div class="note">${icon("check")}<div><b>同步完成，已自动写入“${esc(target.name)}”的数据文件。</b></div></div>` +
      `<div class="sumgrid">` +
      `<div class="sum"><div class="n">${num(s.tableCount)}</div><div class="l">表</div></div>` +
      `<div class="sum"><div class="n">${num(s.columnCount)}</div><div class="l">字段</div></div>` +
      `<div class="sum"><div class="n">${num(s.tableCommentCount)}</div><div class="l">表注释</div></div>` +
      `<div class="sum"><div class="n">${num(s.columnCommentCount)}</div><div class="l">字段注释</div></div>` +
      `<div class="sum"><div class="n">${num(s.pkColumnCount)}</div><div class="l">主键列</div></div>` +
      `</div><div class="dlines">` +
      line("new", s.newTableCount, "张表是本次新增的") +
      line("chg", s.changedTableCount, "张表有变更（新增字段、删除字段、字段长度变化）") +
      line("same", s.sameTableCount, "张表没有变化") +
      line("gone", s.goneTableCount, "张表库里已经不存在，已标记并隐藏") +
      line("gone", s.goneColumnCount, "个字段库里已经不存在，已标记并隐藏") +
      `</div>${skipped}` +
      `<div class="note" style="margin-top:14px">${icon("info")}<div>中文名：<b>${num(s.namedColumnCount)} / ${num(s.columnCount)}</b> 个字段有中文说明（从 pdm 读进数据文件的中文名，加上库里的注释）。</div></div>` +
      (s.backupFile ? `<div class="demo">写入前的备份：${esc(s.backupFile)}</div>` : "")
    );
  };

  /** Oracle 说“用户”，MySQL 说“库” */
  const unitOf = (): string => (currentSource()?.kind === "mysql" ? "库" : "用户");

  const showError = (text: string): void => {
    onEvent = null;
    // 后端的话里已经说了“数据文件没有改动”的，就不再重复一遍
    const head = text.includes("没有改动") ? "<b>同步没有做成。</b>" : "<b>同步没有做成，数据文件没有改动。</b>";
    setBody(`<div class="note amber">${icon("warn")}<div>${head}<br>${esc(text)}</div></div>`);
    setFoot(`<button class="btn" data-close>关闭</button>`);
  };

  const finish = (payload: SyncFinished): void => {
    onEvent = null;
    if (payload.ok && payload.summary) {
      const s = payload.summary;
      setBody(resultHtml(target(), s));
      setFoot(
        (s.goneTableCount || s.goneColumnCount ? `<button class="btn" data-mact="sync-gone">${icon("warn")}查看库中不存在</button>` : "") +
          `<button class="btn primary" data-close>${icon("check")}完成</button>`,
      );
      MODAL["sync-gone"] = () => {
        const d = projectById(payload.projectId);
        closeModal();
        if (d) showGone(d);
      };
      void afterSync(payload.projectId);
    } else if (payload.cancelled) {
      closeModal();
      toast("已取消同步，数据文件没有改动");
    } else {
      showError(payload.message);
    }
  };

  // ---------------------------------------------------------------- 画出来、接上事件
  setBody(formHtml());
  fillForm();
  wireForm();
  renderProject();
  renderScope();
  renderSource();
  MODAL["sync-start"] = () => void start();

  $("#syncSource", m)?.addEventListener("change", (e) => {
    pick.sourceId = (e.target as HTMLSelectElement).value;
    connected = null;
    connectError = "";
    checked = new Set();
    defaultsApplied = false;
    if (formOpen) {
      draft = currentSource() ?? blankSource();
      fillForm();
    }
    renderSource();
    renderScope();
  });
  $("#syncNew", m)?.addEventListener("click", () => showForm(true, null));
  $("#btnConnect", m)?.addEventListener("click", () => void connect());
  // 筛选同步范围。只重画列表，筛选框自己不动，焦点不会丢
  $("#schemaFilter", m)?.addEventListener("input", (e) => {
    schemaFilter = (e.target as HTMLInputElement).value;
    renderScope();
  });
  // 勾一下只记下来、更新按钮，不重画
  $("#syncSchema", m)?.addEventListener("change", () => {
    readChecked();
    updateStart();
  });
  $("#cmpLength", m)?.addEventListener("change", (e) => void saveCompare((e.target as HTMLInputElement).checked));

  // 同步还在跑的时候把弹窗关了，就当是取消了
  onModalClose(() => {
    if (running) void api.cancelSync();
    onEvent = null;
  });
}
