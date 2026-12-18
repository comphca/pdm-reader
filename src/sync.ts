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
import type { Connected, Project, Source, SyncFinished, SyncProgress, SyncStep } from "./types";
import { resultHtml, sourceFormHtml, syncFormHtml } from "./syncView";
import "./sync.css";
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
  // 同步进行的时候，菜单栏里的“连库同步…”变成灰的点不动（原来管的是顶栏上那个按钮，2026-12-17 挪进了菜单）
  const b = $<HTMLButtonElement>('.menu-item[data-act="sync"]');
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
  let connecting = false;
  let countFailed = false;
  let connectError = "";
  /** 数据源的表单开没开。开着就以表单里的为准 */
  let formOpen = !currentSource();
  /** 表单里正在填的数据源。ID 为空是新建 */
  let draft: Source = currentSource() ?? blankSource();
  /** 勾上的同步范围 */
  const checked = new Set<string>();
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
  const m = openModal({ title: "连库同步", body: syncFormHtml(!!D.settings?.compare?.includes("length")), foot: startFoot() });
  m.classList.add("sync-dialog");
  const setBody = (html: string): void => {
    const el = $(".modal-body", m);
    if (el) {
      el.innerHTML = html;
      el.scrollTop = 0;
    }
  };
  const setFoot = (html: string): void => {
    const el = $(".modal-foot", m);
    if (el) el.innerHTML = html;
  };
  function startFoot(): string {
    return `
      <button class="btn sm ghost danger" id="srcDelete" hidden>删除数据源</button>
      <span class="left" id="syncTip"></span>
      <button class="btn" data-close>取消</button>
      <button class="btn primary" id="btnConnect">连接</button>
      <button class="btn primary" id="btnStart" data-mact="sync-start" hidden>${icon("sync")}开始同步</button>`;
  }

  /** “同步到项目”那一栏：选一个已有的项目，或者填一个新项目的名字 */
  const renderProject = (): void => {
    const box = $("#projectBox", m);
    if (!box) return;
    if (creating) {
      box.innerHTML = `
        <div class="sync-line">
          <label for="newProjectName">新项目名称</label>
          <input class="input" id="newProjectName" placeholder="输入新项目名称" value="${esc(newName)}" spellcheck="false">
          ${D.projects.length ? '<button class="btn" id="syncPickExisting">选择已有项目</button>' : ""}
        </div>`;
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
    box.innerHTML = `
      <div class="sync-line">
        <label for="syncProject">目标项目</label>
        <select class="input" id="syncProject">${D.projects.map(d => `<option value="${esc(d.id)}"${d.id === pick.projectId ? " selected" : ""}>${esc(d.name)}</option>`).join("")}</select>
        <button class="btn" id="syncNewProject">${icon("plus", "sm")}新建项目</button>
      </div>`;
    $("#syncProject", m)?.addEventListener("change", (e) => {
      pick.projectId = (e.target as HTMLSelectElement).value;
    });
    $("#syncNewProject", m)?.addEventListener("click", () => {
      creating = true;
      // 名字先替用户填一个：勾了的范围里第一个，没勾就用数据源的名字
      newName = formOpen ? readForm().name : pickedSchemas()[0] ?? currentSource()?.name ?? "";
      renderProject();
      updateStart();
      $<HTMLInputElement>("#newProjectName", m)?.select();
    });
  };

  const updateServiceField = (): void => {
    const mysql = draft.kind === "mysql";
    $("#srcServiceLabel", m)!.textContent = mysql ? "库名（可选）" : "服务名";
    $<HTMLInputElement>("#srcService", m)!.placeholder = mysql ? "例如 orders" : "例如 ORCL";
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
    updateServiceField();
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

  /** 连上以后先替用户勾上：上次用过的范围；没有的话，登录账号自己名下有表就勾它 */
  const pickDefaults = (): void => {
    if (!connected) return;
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
      return `<div class="sync-last"><span>上次选择</span><span class="mono">${esc(remembered.join("、"))}</span></div>`;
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
      return `<div class="sync-empty">${filter ? `没有匹配的${unit()}` : `没有可选的${unit()}，请检查账号权限`}</div>`;
    }
    return rows.map((s) => {
      const count = list.countsComplete ? `${num(s.tableCount)} 张表` : "—";
      return `<label class="check" title="${esc(s.name)}">
        <input type="checkbox" value="${esc(s.name)}"${checked.has(s.name) ? " checked" : ""}>
        <span class="mono">${esc(s.name)}</span><span class="mut">${count}</span>
      </label>`;
    }).join("");
  };

  /** 表数另外数（Oracle 的大库这一步慢），数完了补到列表上。
   * 弹窗关了或者换了数据源，这份结果就不要了 */
  async function fillCounts(list: Connected): Promise<void> {
    try {
      const counts = await api.countTables(list.source.id);
      if (!m.isConnected || connected !== list) return;
      const of = new Map(counts.map((c) => [c.name, c.tableCount]));
      connected = {
        ...list,
        schemas: list.schemas.map((s) => ({ ...s, tableCount: of.get(s.name) ?? 0 })),
        countsComplete: true,
      };
    } catch (e) {
      if (!m.isConnected || connected !== list) return;
      countFailed = true;
      console.warn("表数没数出来：", e);
    }
    renderScope();
  }

  const updateStart = (): void => {
    const b = $<HTMLButtonElement>("#btnStart", m);
    const t = target();
    if (b) b.disabled = connecting || formOpen || !currentSource() || !pickedSchemas().length || (!t.id && !t.name);
    const label = $("#rangeCount", m);
    if (label) {
      label.textContent = connected ? `已选 ${checked.size} / ${connected.schemas.length} 个${kind() === "mysql" ? "库" : "用户"}` : "";
      label.title = [...checked].join("、");
    }
  };

  // 有上次范围时可以直接同步。首次使用和编辑时只给一个主操作，先连接再选择范围。
  const renderScope = (): void => {
    const box = $("#syncSchema", m);
    const btn = $<HTMLButtonElement>("#btnConnect", m);
    const start = $("#btnStart", m);
    if (!box || !btn || !start) return;
    const ready = !formOpen && (!!connected || pickedSchemas().length > 0);
    $("#syncRange", m)!.hidden = !ready;
    $("#sourceFields", m)!.toggleAttribute("disabled", connecting);
    $("#srcDelete", m)!.hidden = !formOpen || !draft.id || connecting;
    $("#cmpLength", m)!.closest("label")!.hidden = formOpen;
    const tip = $("#syncTip", m)!;
    tip.textContent = ready ? "" : formOpen ? "连接成功后保存数据源" : "连接后选择同步范围";
    start.hidden = !ready;
    const slot = ready ? $("#rangeAction", m)! : start.parentElement!;
    if (btn.parentElement !== slot) slot.insertBefore(btn, ready ? null : start);
    btn.className = ready ? "btn sm" : "btn primary";
    btn.disabled = connecting;
    btn.textContent = connecting ? "连接中…" : !ready ? "连接" : connected ? "重新连接" : "连接并选择范围";
    btn.title = ready ? "连接并重新选择同步范围" : "";
    const info = $("#connInfo", m)!;
    info.hidden = !connectError;
    info.textContent = connectError;
    if (ready) {
      const many = !!connected && connected.schemas.length > 12;
      $("#schemaFilterBox", m)!.hidden = !many;
      $<HTMLInputElement>("#schemaFilter", m)!.placeholder = kind() === "mysql" ? "筛选库名" : "筛选用户名";
      box.classList.toggle("has-schemas", !!connected);
      box.classList.toggle("many", many);
      box.innerHTML = schemaHtml();
      const hint = $("#srcHint", m)!;
      if (connected) {
        const progress = connected.countsComplete ? "" : countFailed ? " · 表数暂不可用" : " · 正在统计表数";
        hint.textContent = "已连接 · " + connected.version + " · " + connected.user + progress;
        hint.classList.add("connected");
        hint.title = hint.textContent;
      }
    }
    updateStart();
  };

  const resetScope = (): void => {
    connected = null;
    checked.clear();
    schemaFilter = "";
    countFailed = false;
    connectError = "";
    $<HTMLInputElement>("#schemaFilter", m)!.value = "";
    const box = $("#syncSchema", m);
    if (box) box.scrollTop = 0;
  };

  const renderSource = (): void => {
    $("#savedSource", m)!.hidden = formOpen;
    $("#newSrc", m)!.hidden = !formOpen;
    if (formOpen) return;
    const select = $<HTMLSelectElement>("#syncSource", m)!;
    select.innerHTML = (D.settings?.sources ?? []).map(s =>
      `<option value="${esc(s.id)}">${esc(s.name)}（${kindName(s)}）</option>`).join("");
    select.value = pick.sourceId;
    const s = currentSource();
    const hint = $("#srcHint", m)!;
    hint.classList.remove("connected");
    hint.textContent = s ? `${s.host}:${s.port}${s.service ? " / " + s.service : ""} · ${s.user}` : "";
    hint.title = hint.textContent;
  };

  const wireForm = (): void => {
    $("#srcKind", m)?.addEventListener("change", () => {
      const next = $<HTMLSelectElement>("#srcKind", m)?.value ?? "oracle";
      // 端口还是另一种库的默认值时，跟着换成这种库的；自己改过的不动
      const port = $<HTMLInputElement>("#srcPort", m);
      if (port && (port.value === "1521" || port.value === "3306")) port.value = next === "mysql" ? "3306" : "1521";
      draft.kind = next;
      // 不重填表单：用户已经改过的内容要留着，只换和服务名有关的两处字样
      updateServiceField();
    });
    $("#srcClose", m)?.addEventListener("click", () => showForm(false, null));
    for (const id of ["#srcName", "#srcHost", "#srcPort", "#srcService", "#srcUser", "#srcPassword"]) {
      $(id, m)?.addEventListener("keydown", (e) => {
        if (e.key === "Enter") void connect();
      });
    }
  };

  // 草稿和已连接的数据源分开。返回时保留上次勾选，只有成功连接后才切到新的数据源。
  const showForm = (open: boolean, src: Source | null): void => {
    formOpen = open;
    connectError = "";
    const box = $("#newSrc", m)!;
    box.replaceChildren();
    if (open) {
      draft = src ? { ...src } : blankSource();
      box.innerHTML = sourceFormHtml(!!draft.id, !!currentSource());
      wireForm();
      fillForm();
    }
    renderSource();
    renderScope();
    (open ? $("#srcName", m) : $("#syncSource", m))?.focus({ preventScroll: true });
  };

  async function connect(): Promise<void> {
    if (connecting || running) return;
    const source = formOpen ? readForm() : currentSource();
    if (!source) return;
    const password = formOpen ? $<HTMLInputElement>("#srcPassword", m)?.value : "";
    connecting = true;
    connectError = "";
    renderScope();
    try {
      const list = await api.connectSource(source, password || null);
      if (!m.isConnected) return;
      const settings = await api.getSettings();
      if (!m.isConnected) return;
      D.settings = settings;
      pick.sourceId = list.source.id;
      resetScope();
      connected = list;
      pickDefaults();
      if (creating && !newName.trim()) {
        newName = list.source.name || [...checked][0] || "";
        renderProject();
      }
      formOpen = false;
      $("#newSrc", m)!.replaceChildren();
      renderSource();
      if (!list.countsComplete) void fillCounts(list);
    } catch (e) {
      if (!m.isConnected) return;
      connectError = message(e);
      if (!formOpen) {
        connected = null;
        renderSource();
      }
    } finally {
      connecting = false;
      if (m.isConnected) renderScope();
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
    if (!m.isConnected) return;
    pick.sourceId = D.settings.sources[0]?.id ?? "";
    resetScope();
    showForm(!currentSource(), null);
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
    if (!src || connecting || running) return;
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
    if (!t.id && !t.name) return;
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
  const readSteps = (src: Source): [string, SyncStep][] =>
    src.kind === "mysql"
      ? [["读取表和视图", "tables"], ["读取字段和注释", "columns"], ["读取主键", "primaryKeys"]]
      : [["读取表和视图", "tables"], ["读取字段", "columns"], ["读取字段注释", "columnComments"], ["读取主键", "primaryKeys"]];

  const showSteps = (t: { id: string | null; name: string; file: string }, src: Source, schemas: string[]): void => {
    steps = [
      { label: "连接数据库", key: "connect" },
      ...readSteps(src).map(([label, key]) => ({ label, key })),
      { label: `比对并写入 ${t.file}`, key: "write" },
    ];
    counts = steps.map(() => 0);
    startedAt = Date.now();
    setBody(
      `<div class="sync-progress"><h3>同步到“${esc(t.name)}”</h3><p>${esc(src.name)} · ${esc(schemas.join("、"))}</p></div>` +
      `<div class="steps">${steps
        .map((st) => `<div class="step"><span class="si"></span><span>${esc(st.label)}</span><span class="r"></span></div>`)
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
      setBody(resultHtml(target().name, s));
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
  renderProject();
  showForm(formOpen, currentSource());
  MODAL["sync-start"] = () => void start();

  $("#syncSource", m)?.addEventListener("change", (e) => {
    pick.sourceId = (e.target as HTMLSelectElement).value;
    resetScope();
    renderSource();
    renderScope();
  });
  $("#syncNew", m)?.addEventListener("click", () => showForm(true, null));
  $("#syncEdit", m)?.addEventListener("click", () => showForm(true, currentSource()));
  $("#srcDelete", m)?.addEventListener("click", () => void removeSource());
  $("#btnConnect", m)?.addEventListener("click", () => void connect());
  $("#schemaFilter", m)?.addEventListener("input", (e) => {
    schemaFilter = (e.target as HTMLInputElement).value;
    const box = $("#syncSchema", m)!;
    box.innerHTML = schemaHtml();
    box.scrollTop = 0;
  });
  // 只改这一项，筛选掉的范围仍保留勾选。
  $("#syncSchema", m)?.addEventListener("change", (e) => {
    const input = e.target;
    if (!(input instanceof HTMLInputElement)) return;
    if (input.checked) checked.add(input.value);
    else checked.delete(input.value);
    updateStart();
  });
  $("#cmpLength", m)?.addEventListener("change", (e) => void saveCompare((e.target as HTMLInputElement).checked));

  // 同步还在跑的时候把弹窗关了，就当是取消了
  onModalClose(() => {
    if (running) void api.cancelSync();
    onEvent = null;
  });
}
