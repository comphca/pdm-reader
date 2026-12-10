/* “打开项目”：拖入或者选文件。照原型的“打开项目”和“导入同事的数据文件”两段。
 * 两种文件走同一个入口（设计方案 5.1、5.6）：.pdm 新建一个项目；.pdmreader 是同事给的数据文件，
 * 按项目 ID 认，本机没有就新增一个，有就合并。原型里是模拟的；这里是真的读文件、写数据文件。 */

import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";
import { api, message } from "./api";
import { openImported } from "./controller";
import { MODAL, closeModal, onModalClose, openModal } from "./modal";
import type { ImportPlan, Imported, Note, NoteKey, Project } from "./types";
import { $, $$, esc, icon, timeText, toast } from "./util";

interface Options {
  /** 数据目录。项目都建在这里 */
  dataDir: string;
  /** 数据目录是不是 exe 所在的目录（便携模式，exe 旁边有“便携模式.txt”） */
  portable: boolean;
  /** 处理完了（不管成功几个）的时候调用，参数是这次新建出来的项目 */
  onDone: (created: Project[]) => void;
}

const fileName = (path: string): string => path.split(/[\\/]/).pop() || path;
const isPdm = (path: string): boolean => /\.pdm$/i.test(path);
const isDataFile = (path: string): boolean => /\.(pdmreader|sqlite)$/i.test(path);
const counts = (p: Project): string => `${p.tableCount} 个表、${p.viewCount} 个视图、${p.columnCount} 个字段`;

export async function openProject(opts: Options): Promise<void> {
  // 便携模式下数据目录就是 exe 所在的文件夹，跟着程序走到哪就是哪；
  // 说“本文件夹”比报一串绝对路径直白，绝对路径放在括号里对得上就行
  const dir = opts.portable
    ? `本文件夹（exe 旁边，<span class="mono">${esc(opts.dataDir)}</span>）`
    : `<span class="mono">${esc(opts.dataDir)}</span>`;
  openModal({
    title: "打开 pdm 或数据文件",
    wide: true,
    body:
      `<div class="drop" id="drop">${icon("upload")}<div><b>拖入 .pdm 或数据文件（.sqlite，旧版的 .pdmreader 也行）</b>，或点击选择（可多选）</div><div class="mut">pdm 需要是 PowerDesigner“另存为”的 XML 格式</div></div>` +
      `<div id="importResult"></div>` +
      `<div class="how"><div class="ct">${icon("file")}打开 .pdm</div><ul>` +
      `<li>每个 pdm 新建一个项目，数据文件建在 ${dir}，不改 pdm 本身。</li>` +
      `<li>结构和中文名先都从 pdm 读，不连库也能查。pdm 只在这时读这一次。</li>` +
      `<li><b>新建之后只操作数据文件</b>，程序不再读 pdm。</li></ul></div>` +
      `<div class="note amber" style="margin-top:16px">${icon("warn")}<div>二进制格式的 pdm（文件里能看到 <span class="mono">PDM_DATA-MODEL_BIN</span>）无法解析，需要先用 PowerDesigner 重新另存为 XML。</div></div>`,
    foot: `<button class="btn" data-close>关闭</button>`,
  });

  const result = $("#importResult");
  const drop = $("#drop");

  // 一次读多个文件，一个一个来：每个都解析再写数据文件，一起做反而慢
  async function handle(paths: string[]): Promise<void> {
    if (!result) return;
    // 数据文件一次只导一个：要合并的话得让用户逐条选，同时来几个没法应付
    const firstDataFile = paths.find(isDataFile);
    const extra = paths.filter((path) => isDataFile(path) && path !== firstDataFile).length;
    if (extra) toast(`一次只能导入一个数据文件，有 ${extra} 个没导`, true);
    result.innerHTML =
      `<div class="steps">` +
      paths
        .map((p, i) => `<div class="step" data-step="${i}"><span class="si">${icon("file")}</span><span>${esc(fileName(p))}</span><span class="r"></span></div>`)
        .join("") +
      `</div>`;
    const created: Project[] = [];
    // 先处理 pdm，别的放在最后：数据文件可能换成合并页，把这个弹窗顶掉
    const ordered = [...paths.filter(isPdm), ...paths.filter((path) => !isPdm(path))];
    for (const path of ordered) {
      const row = result.querySelector<HTMLElement>(`.step[data-step="${paths.indexOf(path)}"]`);
      row?.classList.add("run");
      let ok = true;
      let outcome: string;
      try {
        if (isPdm(path)) {
          const project = await api.openPdm(path);
          created.push(project);
          // 项目名一般就是文件名；重名加了序号的话告诉用户叫了什么
          const same = project.name === fileName(path).replace(/\.pdm$/i, "");
          outcome = counts(project) + (same ? "" : `，项目叫“${project.name}”`);
        } else if (path === firstDataFile) {
          outcome = await importDataFile(path, row);
        } else {
          // 留一行说清楚为什么没动它，不然用户不知道这个文件被跳过了
          ok = false;
          outcome = isDataFile(path) ? "一次只能导入一个数据文件，这个没导" : "不是 pdm 或数据文件，跳过";
        }
      } catch (e) {
        ok = false;
        outcome = message(e);
      }
      if (row) {
        row.classList.remove("run");
        // 读失败的：原因单独占一行，写在文件名下面
        if (!ok) row.classList.add("fail");
        const si = row.querySelector<HTMLElement>(".si");
        if (si) si.innerHTML = icon(ok ? "check" : "warn");
        const r = row.querySelector<HTMLElement>(".r");
        if (r) r.textContent = outcome;
      }
    }
    opts.onDone(created);
    if (paths.some(isPdm)) toast(created.length ? `新建了 ${created.length} 个项目` : "没有新建项目", !created.length);
  }

  /** 导入一个数据文件（设计方案 5.6）。本机没有这个项目就直接新增；有的话要用户选，换成合并页 */
  async function importDataFile(path: string, row: Element | null): Promise<string> {
    const say = (text: string): void => {
      const r = row?.querySelector<HTMLElement>(".r");
      if (r) r.textContent = text;
    };
    const plan = await api.planImport(path);
    if (plan.isNew) {
      say("本机还没有这个项目，新增一个");
      const imported = await api.runImport(path, []);
      await openImported(imported.project.id);
      return `新增了项目“${imported.project.name}”：${counts(imported.project)}`;
    }
    say(`识别项目：${plan.project.name}，本机已有，按合并处理`);
    const imported = await showMerge(plan, path);
    if (!imported) throw new Error("已取消，没有合并");
    await openImported(imported.project.id);
    return `已合并进“${imported.project.name}”`;
  }

  // 开发模式下留个口子，自动化测试好把文件“拖”进来。正式打包时这段不存在
  if (import.meta.env.DEV) {
    (window as unknown as { __pdmrOpenFiles?: (paths: string[]) => void }).__pdmrOpenFiles = (paths) => void handle(paths);
  }
  drop?.addEventListener("click", () => void pick());
  async function pick(): Promise<void> {
    try {
      const picked = await open({ multiple: true, directory: false, filters: [{ name: "pdm 和数据文件", extensions: ["pdm", "sqlite", "pdmreader"] }] });
      if (!picked) return;
      await handle(Array.isArray(picked) ? picked : [picked]);
    } catch (e) {
      toast("打不开文件选择框：" + message(e), true);
    }
  }

  // 拖进来。弹窗关掉以后就不听了，不然开一次弹窗就多一个监听
  try {
    const unlisten = await getCurrentWebview().onDragDropEvent((event) => {
      if (!drop) return;
      if (event.payload.type === "over") drop.classList.add("over");
      else if (event.payload.type === "leave") drop.classList.remove("over");
      else if (event.payload.type === "drop") {
        drop.classList.remove("over");
        void handle(event.payload.paths);
      }
    });
    onModalClose(unlisten);
  } catch (e) {
    // 听不到拖放也不耽误用，还能点进去选
    console.warn("拖放事件用不了：", e);
  }
}

/** 合并页（照原型的 showImportMerge）：告诉用户表结构采用哪一边的，备注怎么处理，
 * 两边都写了而且内容不同的逐条选。做完了返回结果；用户取消了返回 null */
function showMerge(plan: ImportPlan, path: string): Promise<Imported | null> {
  /** 位置写成“表.字段”，表级备注只有表名 */
  const where = (n: { tableName: string; columnName: string }): string => (n.columnName ? `${n.tableName}.${n.columnName}` : n.tableName);
  const who = (note: Note): string => `${note.author} · ${timeText(note.updatedAt)}`;

  return new Promise((resolve) => {
    const modal = openModal({
      title: "导入同事的数据文件",
      wide: true,
      body:
        `<div class="note">${icon("info")}<div>文件里的项目是<b>“${esc(plan.project.name)}”</b>，本机已经有这个项目，按合并处理。<b>${esc(plan.structureWhy)}</b>。手工备注按下面的规则处理。</div></div>` +
        `<div class="msum">` +
        `<div class="mrow auto">${icon("check")}<div><b>对方写了、本机没写：${plan.fill.length} 条</b>，自动填入<div class="mlist">${
          plan.fill.map((n) => `<span class="mono">${esc(where(n))}</span>`).join("") || '<span class="mut">没有</span>'
        }</div></div></div>` +
        `<div class="mrow keep">${icon("shield")}<div><b>本机写了、对方没写：${plan.kept} 条</b>，保留不动<div class="mlist mut">不会被对方的空值覆盖</div></div></div>` +
        (plan.same ? `<div class="mrow keep">${icon("shield")}<div><b>两边都写了、内容一样：${plan.same} 条</b>，不动</div></div>` : "") +
        `</div>` +
        (plan.clashes.length
          ? `<h3 class="mh">两边都写了、内容不同：${plan.clashes.length} 条，请选择保留哪一个<span class="mall"><button class="btn sm" data-mact="merge-all-mine">全部保留我的</button><button class="btn sm" data-mact="merge-all-theirs">全部用他的</button></span></h3>` +
            `<div class="chead"><div>位置</div><div>我的</div><div>他的</div></div>` +
            plan.clashes
              .map((c, i) =>
                `<div class="clash" data-clash="${i}"><div class="ck mono">${esc(where(c))}</div>` +
                `<label class="opt"><input type="radio" name="c${i}" value="mine" checked><span class="meta">${esc(who(c.mine))}</span><span class="txt">${esc(c.mine.content)}</span></label>` +
                `<label class="opt"><input type="radio" name="c${i}" value="theirs"><span class="meta">${esc(who(c.theirs))}</span><span class="txt">${esc(c.theirs.content)}</span></label>` +
                `</div>`,
              )
              .join("")
          : `<div class="note gray" style="margin-top:12px">${icon("check")}<div>两边没有都写过而且内容不一样的备注，不需要你选。</div></div>`) +
        `<div class="demo">合并前会先备份本机的数据文件，每个项目最多留 5 份。同事的文件不会被改。</div>`,
      foot: `<button class="btn" data-mact="merge-cancel">取消</button><button class="btn primary" data-mact="merge-go">${icon("check")}导入</button>`,
    });
    // 结果只认第一次：导入成功以后关弹窗，不能被当成“用户取消了”
    let settled = false;
    const finish = (result: Imported | null): void => {
      if (settled) return;
      settled = true;
      resolve(result);
    };
    // 取消、右上角的叉、Esc 都会走到这里，当没导入
    onModalClose(() => finish(null));
    MODAL["merge-all-mine"] = () => {
      for (const x of $$<HTMLInputElement>(".clash input", modal)) x.checked = x.value === "mine";
    };
    MODAL["merge-all-theirs"] = () => {
      for (const x of $$<HTMLInputElement>(".clash input", modal)) x.checked = x.value === "theirs";
    };
    MODAL["merge-cancel"] = closeModal;
    MODAL["merge-go"] = async () => {
      const btn = $(".modal-foot [data-mact=merge-go]", modal);
      if (btn) btn.setAttribute("disabled", "");
      const takeTheirs: NoteKey[] = plan.clashes
        .filter((_, i) => $<HTMLInputElement>(`input[name="c${i}"][value="theirs"]`, modal)?.checked)
        .map((c) => ({ tableKey: c.tableKey, columnKey: c.columnKey }));
      try {
        const imported = await api.runImport(path, takeTheirs);
        // 先把结果交出去，再关弹窗。反过来的话，关弹窗的收尾会先把“取消了”交出去
        finish(imported);
        closeModal();
        toast(`已导入：填入 ${imported.filled} 条；两边都写过的 ${imported.clashed} 条里，${imported.tookTheirs} 条用了他的`);
      } catch (e) {
        toast("导入失败：" + message(e), true);
        btn?.removeAttribute("disabled");
      }
    };
  });
}
