/* 清理“库中不存在”。照原型的“库中不存在”一段。
 * 连库后发现库里没有的表和字段：默认隐藏，pdm 那一层的信息还留着；确认不要了再清理。
 * 这里是真删：先备份数据文件，再删掉它们在 pdm 层的记录和挂在上面的一切备注。 */

import { afterCleanup } from "./controller";
import { api, message } from "./api";
import { MODAL, closeModal, openModal } from "./modal";
import { S } from "./state";
import type { GoneObjects, Project } from "./types";
import { esc, icon, toast } from "./util";

/** `tableKey` 给了就只处理这一张表（它“库中不存在”的字段；表本身也不存在时连表一起删），不给就处理整个项目 */
export async function openPurge(d: Project, tableKey: string | null): Promise<void> {
  let targets: GoneObjects;
  try {
    targets = await api.goneObjects(d.id, tableKey);
  } catch (e) {
    toast("读不出库里已经不存在的表和字段：" + message(e), true);
    return;
  }
  if (!targets.tables.length && !targets.columns.length) {
    toast("没有库里已经不存在的表和字段，不用清理");
    return;
  }
  // 删完后选中原来位置附近的那张表
  const at = S.listIdx;
  const list = (names: string[]): string => `<ul>${names.map((x) => `<li class="mono">${esc(x)}</li>`).join("")}</ul>`;
  const m = openModal({
    title: tableKey && targets.tables.length ? "从字典删除这张表" : "清理“库中不存在”",
    body:
      `<div class="note amber">${icon("warn")}<div><b>会从“${esc(d.name)}”里删掉下面这些</b>，删掉后搜不到也导不出，挂在它们上面的手工备注也会一起删除。</div></div>` +
      `<div class="purge-box">${targets.tables.length ? `<h4>表（${targets.tables.length}）</h4>${list(targets.tables.map((t) => t.name))}` : ""}${
        targets.columns.length ? `<h4>字段（${targets.columns.length}）</h4>${list(targets.columns.map((c) => `${c.tableName}.${c.name}`))}` : ""
      }</div>` +
      `<div class="demo">删除前会先把数据文件备份到数据目录的 backup 下，每个项目最多留 5 份。</div>`,
    foot: `<button class="btn" data-close>取消</button><button class="btn primary danger" data-mact="purge-go">${icon("trash")}删除</button>`,
  });

  MODAL["purge-go"] = async () => {
    const btn = m.querySelector<HTMLButtonElement>("[data-mact=purge-go]");
    if (btn) btn.disabled = true;
    try {
      const cleaned = await api.cleanupGone(d.id, targets);
      closeModal();
      toast(`已清理 ${cleaned.tables} 张表、${cleaned.columns} 个字段`);
      await afterCleanup(d.id, at);
    } catch (e) {
      toast("清理失败：" + message(e), true);
      if (btn) btn.disabled = false;
    }
  };
}
