/* 启动和事件。照原型最后的“事件”和“启动”两段。
 * 界面的结构、交互、样式都沿用原型，只是数据改成从后端拿。 */

import { getCurrentWindow } from "@tauri-apps/api/window";
import { save } from "@tauri-apps/plugin-dialog";
import { api, message } from "./api";
import { afterProjectDeleted, computeList, loadProjects, move, refreshList, search, selectRow, setMode, setScope } from "./controller";
import { defaultDialect, genDDL } from "./ddl";
import { clearFieldSelection, currentDetail, exportScope, moveFieldSelection, pickedExportMode, refreshFieldGrid, renderDetail, renderStatus } from "./detail";
import { renderList } from "./list";
import { bindMenus, openAbout } from "./menus";
import { MODAL, closeModal, modalOpen, openModal } from "./modal";
import { openNoteEditor } from "./notes";
import { openPurge } from "./purge";
import { openProject } from "./project";
import { D, S, projectById, scopeFromValue } from "./state";
import type { ExportScope, Project } from "./types";
import { $$, $, copyText, esc, icon, lc, toast } from "./util";
import { openSync, syncEvents } from "./sync";
import { renderScopeOptions, renderTree } from "./tree";

// ---------------------------------------------------------------- 导出
async function exportHtmlPreview(scope: ExportScope | null): Promise<void> {
  if (!scope) return;
  try {
    const exported = await api.export(scope, "html", null);
    if (!exported.html) return;
    openModal({
      title: "HTML 导出预览",
      wide: true,
      body: `<iframe class="frame" srcdoc="${esc(exported.html)}"></iframe>`,
      foot: `<span class="left">单个文件网页</span><button class="btn primary" data-mact="html-dl">${icon("download")}下载 .html</button>`,
    });
    MODAL["html-dl"] = () => void saveFile(scope, "html");
  } catch (e) {
    toast("导出失败：" + message(e), true);
  }
}

/** 先问后端该用什么文件名，再弹系统的保存框，最后写文件 */
async function saveFile(scope: ExportScope | null, format: "html" | "xlsx"): Promise<void> {
  if (!scope) return;
  try {
    const info = await api.export(scope, format, null);
    const path = await save({
      defaultPath: info.fileName,
      filters: [{ name: format === "html" ? "网页" : "Excel", extensions: [format] }],
    });
    if (!path) return;
    const exported = await api.export(scope, format, path);
    toast("已导出：" + exported.path);
  } catch (e) {
    toast("导出失败：" + message(e), true);
  }
}

// ---------------------------------------------------------------- 事件
function bind(): void {
  const q = document.querySelector<HTMLInputElement>("#q");
  if (!q) return;
  // 停止输入 150 毫秒以后再查（设计方案 5.8）。输入法还在组词的时候不查
  let composing = false;
  let searchTimer = 0;
  q.addEventListener("compositionstart", () => {
    composing = true;
    clearTimeout(searchTimer);
  });
  q.addEventListener("compositionend", () => {
    composing = false;
    search(q.value);
  });
  q.addEventListener("input", () => {
    if (composing) return;
    clearTimeout(searchTimer);
    searchTimer = window.setTimeout(() => search(q.value), 150);
  });
  document.querySelector("#qClear")?.addEventListener("click", () => {
    q.value = "";
    search("");
    q.focus();
  });

  document.querySelector("#modeSeg")?.addEventListener("click", (e) => {
    const b = (e.target as HTMLElement).closest<HTMLButtonElement>("button[data-mode]");
    if (!b) return;
    setMode(b.dataset.mode === "field" ? "field" : "table");
    if (S.terms.length) S.sort = { key: "score", dir: -1 };
    void computeList();
    q.focus();
  });
  document.querySelector("#scope")?.addEventListener("change", (e) => {
    void setScope(scopeFromValue((e.target as HTMLSelectElement).value));
  });

  document.querySelector("#treeFilter")?.addEventListener("input", (e) => {
    S.treeFilter = (e.target as HTMLInputElement).value;
    renderTree();
  });
  document.querySelector("#tree")?.addEventListener("click", (e) => {
    const tw = (e.target as HTMLElement).closest<HTMLElement>("[data-tw]");
    if (tw?.dataset.tw) {
      if (S.open.has(tw.dataset.tw)) S.open.delete(tw.dataset.tw);
      else S.open.add(tw.dataset.tw);
      renderTree();
      return;
    }
    // 删除项目的按钮在项目节点上，先于“选中项目”处理
    const del = (e.target as HTMLElement).closest<HTMLElement>("[data-del]");
    if (del?.dataset.del) {
      void confirmDeleteProject(del.dataset.del);
      return;
    }
    const n = (e.target as HTMLElement).closest<HTMLElement>(".tnode[data-scope]");
    if (n?.dataset.scope) void setScope(scopeFromValue(n.dataset.scope));
  });
  document.querySelector("#btnTree")?.addEventListener("click", () => {
    document.querySelector("#layout")?.classList.toggle("hide-tree");
    // 右边变宽了或者变窄了：“默认值”列要跟着宽度重新显隐
    if (S.sel) renderDetail();
  });
  document.querySelector("#btnGone")?.addEventListener("click", () => {
    S.showGone = !S.showGone;
    // 有关键字时它们多半不在结果里：清掉搜索，保证点完能看到
    if (S.showGone && S.q) {
      q.value = "";
      search("");
    } else {
      void computeList();
    }
  });

  document.querySelector("#listHead")?.addEventListener("click", (e) => {
    const h = (e.target as HTMLElement).closest<HTMLElement>("[data-sort]");
    if (!h?.dataset.sort) return;
    const key = h.dataset.sort as "name" | "desc" | "fields";
    S.sort = S.sort.key === key ? { key, dir: -S.sort.dir as 1 | -1 } : { key, dir: 1 };
    void computeList();
  });
  document.querySelector("#listBody")?.addEventListener("click", (e) => {
    const row = (e.target as HTMLElement).closest<HTMLElement>(".row[data-i]");
    if (row?.dataset.i) void selectRow(Number(row.dataset.i), false);
  });

  document.querySelector("#detail")?.addEventListener("click", (e) => {
    const target = e.target as HTMLElement;
    const t = currentDetail();
    const tab = target.closest<HTMLElement>("[data-tab]");
    if (tab?.dataset.tab) {
      S.tab = tab.dataset.tab === "ddl" || tab.dataset.tab === "export" ? tab.dataset.tab : "fields";
      renderDetail();
      return;
    }
    const cp = target.closest<HTMLElement>("[data-copy-field]");
    if (cp?.dataset.copyField) {
      void copyText(cp.dataset.copyField, "已复制字段名");
      return;
    }
    const nf = target.closest<HTMLElement>("[data-note-field]");
    if (nf && t) {
      openNoteEditor(t.project, t, t.columns.find((c) => c.key === nf.dataset.noteField) ?? null, refreshList);
      return;
    }
    const memo = target.closest(".frow .memo");
    if (memo) {
      memo.closest(".frow")?.classList.toggle("open");
      return;
    }
    // 点字段行：选中它，上下键就在字段之间移动（Esc 回到表层）
    const frow = target.closest<HTMLElement>(".frow[data-f]");
    if (frow?.dataset.f) {
      S.fieldSelKey = frow.dataset.f;
      document.querySelectorAll("#detail .frow.fsel").forEach((x) => x.classList.remove("fsel"));
      frow.classList.add("fsel");
      return;
    }
    const btn = target.closest<HTMLElement>("[data-act]");
    const act = btn?.dataset.act;
    if (!act || !t) return;
    switch (act) {
      case "copy-name":
        void copyText(t.name, "已复制表名");
        break;
      case "copy-ddl":
        void copyText(genDDL(t, S.ddl.dialect || defaultDialect(t.project.target), S.ddl), "已复制建表 SQL");
        break;
      case "note-table":
        openNoteEditor(t.project, t, null, refreshList);
        break;
      case "note-del-table":
        void deleteTableNote(t.project.id, t.key);
        break;
      case "purge": // 清理这张表里“库中不存在”的字段；表本身不存在时连表一起删
        void openPurge(t.project, t.key);
        break;
      case "html": // 详情头上的按钮：导出当前这张表
        void exportHtmlPreview(exportScope("table"));
        break;
      case "html-dl":
        void saveFile(exportScope(pickedExportMode()), "html");
        break;
      case "xlsx":
        void saveFile(exportScope(pickedExportMode()), "xlsx");
        break;
      case "toggle-comment":
        btn?.classList.toggle("open");
        break;
    }
  });
  document.querySelector("#detail")?.addEventListener("input", (e) => {
    if ((e.target as HTMLElement).id !== "fieldFilter") return;
    S.fieldFilter = (e.target as HTMLInputElement).value;
    S.fieldTerms = S.fieldFilter.trim().toLowerCase().split(/\s+/).filter(Boolean);
    refreshFieldGrid();
  });
  document.querySelector("#detail")?.addEventListener("change", (e) => {
    const el = e.target as HTMLInputElement;
    const id = el.id;
    if (id === "ddlDialect") S.ddl.dialect = el.value as typeof S.ddl.dialect;
    else if (id === "ddlDrop") S.ddl.drop = el.checked;
    else if (id === "ddlCmt") S.ddl.comments = el.checked;
    else if (id === "showGoneF") S.showGoneFields = el.checked;
    else if (el.dataset.col) {
      if (el.dataset.col === "dflt") S.dfltAuto = false;
      S.cols[el.dataset.col as "desc" | "dflt" | "memo"] = el.checked;
    } else return;
    renderDetail();
  });

  // 菜单栏里的四个动作。“数据库”菜单在页面上先藏着，等启动时问到后端这个版本能不能连库
  // （Windows 能，Mac 第一版不能）再显示
  bindMenus({
    open: () => void openImport(),
    sync: () => void openSync(),
    about: () => void openAbout(),
    exit: () => void getCurrentWindow().close().catch((e: unknown) => toast("关不掉窗口：" + message(e), true)),
  });
  void syncEvents();
  document.querySelector("#modal")?.addEventListener("click", (e) => {
    const target = e.target as HTMLElement;
    if (target === e.currentTarget || target.closest("[data-close]")) {
      closeModal();
      return;
    }
    const act = target.closest<HTMLElement>("[data-mact]")?.dataset.mact;
    if (act && MODAL[act]) MODAL[act]();
  });

  document.addEventListener("keydown", (e) => {
    const k = e.key;
    const ae = document.activeElement as HTMLElement | null;
    if ((e.ctrlKey || e.metaKey) && lc(k) === "k") {
      e.preventDefault();
      q.focus();
      q.select();
      return;
    }
    if (modalOpen()) {
      if (k === "Escape") closeModal();
      else if ((e.ctrlKey || e.metaKey) && k === "Enter" && ae?.id === "noteText" && MODAL["note-save"]) MODAL["note-save"]();
      return;
    }
    // 菜单栏里标了的快捷键：Ctrl+O 打开项目，F5 连库同步。F5 不拦的话浏览器会重新加载页面
    if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && lc(k) === "o") {
      e.preventDefault();
      void openImport();
      return;
    }
    if (k === "F5" && D.canSync) {
      e.preventDefault();
      void openSync();
      return;
    }
    if (k === "Escape" && ae === q && S.q) {
      q.value = "";
      search("");
      return;
    }
    if (k === "Enter" && ae === q && S.listIdx < 0 && S.list.length) {
      void selectRow(0, true);
      return;
    }
    // 字段层的键盘导航：点选过一个字段之后，上下键在字段之间移动；
    // PgUp/PgDn 直接换上一张/下一张表；Esc 回到表层（上下键恢复换表）
    const inFields = S.tab === "fields" && !!currentDetail() && !!S.fieldSelKey;
    if (inFields && (k === "ArrowDown" || k === "ArrowUp")) {
      e.preventDefault();
      moveFieldSelection(k === "ArrowDown" ? 1 : -1);
      return;
    }
    if (inFields && (k === "PageDown" || k === "PageUp")) {
      e.preventDefault();
      clearFieldSelection();
      move(k === "PageDown" ? 1 : -1);
      return;
    }
    if (k === "Escape" && S.fieldSelKey && S.tab === "fields") {
      clearFieldSelection();
      return;
    }
    const typing = !!ae && ((ae.tagName === "INPUT" && ae !== q) || ae.tagName === "TEXTAREA" || ae.tagName === "SELECT");
    if ((k === "ArrowDown" || k === "ArrowUp") && !typing) {
      e.preventDefault();
      move(k === "ArrowDown" ? 1 : -1);
    }
  });

  // 三栏之间的分隔条
  for (const g of $$<HTMLElement>(".gutter")) {
    g.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      const tree = g.dataset.side === "tree";
      const pane = document.querySelector<HTMLElement>(tree ? "#treePane" : "#listPane");
      if (!pane) return;
      const x0 = e.clientX;
      const w0 = pane.getBoundingClientRect().width;
      const min = tree ? 190 : 300;
      const max = tree ? 460 : Math.round(window.innerWidth * 0.72);
      g.classList.add("active");
      document.body.classList.add("dragging");
      // 把指针抓到分隔条上：拖出窗口、被系统打断（pointercancel）时事件也不会丢。
      // 丢了一次收不了尾，鼠标一动宽度还跟着跑
      try {
        g.setPointerCapture(e.pointerId);
      } catch {
        // 抓不上也没关系，下面的监听还在兜底
      }
      const onMove = (ev: PointerEvent) => {
        // 别一个 pointermove 重排一次整页：宽度记下来，一帧画一次
        width = Math.max(min, Math.min(max, w0 + ev.clientX - x0));
        if (!frame) frame = requestAnimationFrame(apply);
      };
      let width = w0;
      let frame = 0;
      const apply = (): void => {
        frame = 0;
        pane.style.width = width + "px";
      };
      // 松开、被系统打断、窗口失去焦点，都算拖动结束
      const end = (): void => {
        if (frame) cancelAnimationFrame(frame);
        apply();
        g.classList.remove("active");
        document.body.classList.remove("dragging");
        g.removeEventListener("pointermove", onMove);
        g.removeEventListener("pointerup", end);
        g.removeEventListener("pointercancel", end);
        window.removeEventListener("blur", end);
      };
      g.addEventListener("pointermove", onMove);
      g.addEventListener("pointerup", end);
      g.addEventListener("pointercancel", end);
      window.addEventListener("blur", end);
    });
  }

  // 窗口大小变化：清掉拖动留下的固定宽度；“默认值”列按宽度自动显隐
  let resizeTimer = 0;
  window.addEventListener("resize", () => {
    clearTimeout(resizeTimer);
    resizeTimer = window.setTimeout(() => {
      const tree = document.querySelector<HTMLElement>("#treePane");
      const list = document.querySelector<HTMLElement>("#listPane");
      if (tree) tree.style.width = "";
      if (list) list.style.width = "";
      if (S.sel) renderDetail();
    }, 160);
  });
}

async function deleteTableNote(projectId: string, tableKey: string): Promise<void> {
  try {
    await api.setNote(projectId, tableKey, null, "");
  } catch (e) {
    toast("删除手工备注失败：" + message(e), true);
    return;
  }
  await refreshList();
  toast("已删除手工备注");
}

function openImport(): void {
  void openProject({
    dataDir: D.dataDir,
    portable: D.portable,
    onDone: (created: Project[]) => void afterImport(created),
  });
}

/** 删除项目：确认框列出会删掉什么，确认后连数据文件和备份一起放进回收站，界面刷新 */
async function confirmDeleteProject(projectId: string): Promise<void> {
  const d = projectById(projectId);
  if (!d) return;
  openModal({
    title: "删除项目",
    narrow: true,
    body:
      // 不提备份：备份只在连库同步、清理、导入合并之前才有，平时一个项目一份都没有；原来写着“和 backup 里的备份会一起”，
      // 没有备份的时候也照说，用户看了以为有备份（2026-12-17 用户：这个提示完全没有必要）
      `<div class="note amber">${icon("warn")}<div><b>会删掉项目“${esc(d.name)}”。</b>它的数据文件（${d.tableCount} 张表、${d.columnCount} 个字段，含手工备注）会放进回收站，在程序里无法恢复。</div></div>` +
      `<div class="demo">数据文件：${esc(d.path)}</div>`,
    foot: `<button class="btn" data-close>取消</button><button class="btn primary danger" data-mact="del-go">${icon("trash")}删除</button>`,
  });
  MODAL["del-go"] = async () => {
    const btn = $(".modal-foot [data-mact=del-go]");
    if (btn) btn.setAttribute("disabled", "");
    try {
      // 后端会返回跟着删掉的备份份数，界面上不说（见上面的注释）
      await api.deleteProject(projectId);
      closeModal();
      toast(`已删除项目“${d.name}”，数据文件已放进回收站`);
      await afterProjectDeleted(projectId);
    } catch (e) {
      toast("删除失败：" + message(e), true);
      btn?.removeAttribute("disabled");
    }
  };
}

/** 新建了项目：项目清单重新读一遍，然后跳到最后新建的那个项目 */
async function afterImport(created: Project[]): Promise<void> {
  await loadProjects();
  renderTree();
  const last = created.length ? created[created.length - 1] : null;
  const d = last ? D.projects.find((x) => x.id === last.id) : null;
  if (d) await setScope({ type: "dict", d });
  else {
    renderScopeOptions();
    await computeList();
  }
}

// ---------------------------------------------------------------- 启动
async function boot(): Promise<void> {
  try {
    bind();
    // 启动要的一切（设置、数据目录、能不能连库、项目清单）一次拿齐。
    // 启动的头几个 IPC 每个都要一两百毫秒，别一个一个串着要
    const started = await api.bootData();
    D.settings = started.settings;
    D.dataDir = started.dataDir;
    D.portable = started.portable;
    D.canSync = started.canSync;
    $("#menuDb")?.toggleAttribute("hidden", !started.canSync);
    D.projects = started.projects;
    renderTree();
    // 上次打开的是哪个项目就回到它；没有的话用第一个
    const last = started.settings.lastProject ? D.projects.find((d) => d.id === started.settings.lastProject) : null;
    const first = last || D.projects[0];
    if (first) {
      await setScope({ type: "dict", d: first });
    } else {
      renderScopeOptions();
      renderList();
      renderDetail();
    }
    renderStatus();
  } finally {
    // 打点：启动到第一屏各段用了多久，量启动速度用（CDP 里读 window.__bootDoneAt）
    (window as unknown as { __bootDoneAt?: number }).__bootDoneAt = performance.now();
    // 第一屏就绪了才把窗口亮出来（窗口配置里默认藏着，免得先看一片白）。
    // 放在 finally：不管走到哪一步、出没出错，窗口一定要亮，Rust 那边另有 5 秒兜底
    const win = getCurrentWindow();
    win.show();
    win.setFocus();
  }
}

void boot();
