/* 左侧项目列表和顶部的范围下拉。照原型的“左侧项目列表”一段。
 * 每个项目两行：名称和表数 / 连库情况；下面挂它的模块（pdm 里的物理图）。 */

import { esc, hi, icon, lc, timeText } from "./util";
import { D, S, goneCount, modulesOf, scopeValue, totals } from "./state";
import type { Project } from "./types";

/** 上次连的是哪个库：同步范围@服务名，例如 `TC@ORCL`。这些记在数据文件里，数据源以后改了名或者被删了也还能说清 */
export function connLabel(d: Project): string {
  const scope = (d.dbSchema || "").split(",").map((s) => s.trim()).filter(Boolean);
  const who = scope.length > 2 ? `${scope[0]} 等 ${scope.length} 个` : scope.join("、");
  return who + (d.dbServer ? "@" + d.dbServer : "");
}

/** 项目第二行：连库情况 */
export function statusLine(d: Project): string {
  if (!d.syncedAt) return "未连库 · 来自 PDM";
  return `${esc(connLabel(d))} · ${esc(timeText(d.syncedAt).slice(5))}`;
}

export function renderScopeOptions(): void {
  const t = totals();
  let html = `<option value="all">全部项目（${t.tables}）</option>`;
  for (const d of D.projects) {
    html += `<option value="d:${esc(d.id)}">${esc(d.name)}（${d.tableCount + d.viewCount}）</option>`;
    for (const m of modulesOf(d)) html += `<option value="m:${esc(d.id)}:${esc(m.name)}">　└ ${esc(m.name)}（${m.count}）</option>`;
  }
  const sel = document.querySelector<HTMLSelectElement>("#scope");
  if (!sel) return;
  sel.innerHTML = html;
  sel.value = scopeValue();
}

export function renderTree(): void {
  const f = S.treeFilter.trim().toLowerCase();
  let html = `<div class="tnode root${S.scope.type === "all" ? " sel" : ""}" data-scope="all">${icon("folder")}<span class="lbl">全部项目</span><span class="cnt">${totals().tables}</span></div>`;
  D.projects.forEach((d) => {
    const mods = modulesOf(d);
    const hit = !f || lc(d.name).includes(f) || lc(d.sourceFile).includes(f);
    if (!hit && !mods.some((m) => lc(m.name).includes(f))) return;
    const open = S.open.has(d.id) || !!f;
    // 按 ID 比，不比是不是同一个对象：项目清单重新读过以后，范围里记着的可能还是旧的那个对象
    const inDict = S.scope.type !== "all" && S.scope.d.id === d.id;
    const tip = "数据文件：" + d.path + "\n新建项目时读的 pdm：" + (d.sourceFile || "—")
      + (d.syncedAt ? "\n连库 " + connLabel(d) + " · " + timeText(d.syncedAt) : "");
    html +=
      `<div class="tnode proj${inDict && S.scope.type === "dict" ? " sel" : ""}" data-scope="d:${esc(d.id)}" title="${esc(tip)}">` +
      `<span class="tw${open ? " open" : ""}" data-tw="${esc(d.id)}">${icon("chevron")}</span>` +
      icon(d.syncedAt ? "db" : "file") +
      `<span class="lbl">${hi(d.name, f ? [f] : [])}</span>` +
      `<span class="cnt">${d.tableCount + d.viewCount}</span>` +
      `<span class="sub">${statusLine(d)}</span><button class="del" data-del="${esc(d.id)}" title="删除这个项目（数据文件放进回收站）">${icon("trash")}</button></div>`;
    if (!open) return;
    for (const m of mods) {
      if (!hit && !lc(m.name).includes(f)) continue;
      const sel = inDict && S.scope.type === "module" && S.scope.m?.name === m.name;
      html += `<div class="tnode mod${sel ? " sel" : ""}" data-scope="m:${esc(d.id)}:${esc(m.name)}">${icon("module")}<span class="lbl">${esc(m.name)}</span><span class="cnt">${m.count}</span></div>`;
    }
  });
  const tree = document.querySelector<HTMLElement>("#tree");
  const cnt = document.querySelector<HTMLElement>("#treeCnt");
  if (tree) tree.innerHTML = html;
  if (cnt) cnt.textContent = D.projects.length + " 个";
}

/** 清单上面的“显示库中不存在”按钮。没有这种表就不出现 */
export function updateGoneBtn(): void {
  const b = document.querySelector<HTMLButtonElement>("#btnGone");
  if (!b) return;
  const n = goneCount();
  b.hidden = !n;
  b.classList.toggle("on", S.showGone);
  b.innerHTML = icon("warn") + (S.showGone ? "隐藏" : "显示") + "库中不存在 " + n;
}
