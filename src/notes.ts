/* 手工备注的编辑框。照原型的“手工备注”一段。
 * 手工备注单独保存，连库同步不会改它。记录内容、修改人（系统用户名）和修改时间，这些都由后端来记。 */

import { api, message } from "./api";
import { closeModal, MODAL, openModal } from "./modal";
import type { ColumnRow, Project, TableDetail } from "./types";
import { esc, icon, toast } from "./util";

/** `f` 不给时是表级备注 */
export function openNoteEditor(d: Project, t: TableDetail, f: ColumnRow | null, onSaved: () => void): void {
  const old = f ? f.note : t.note;
  const what = f ? t.name + "." + f.name : t.name;
  const zh = f ? f.nameZh || "" : t.nameZh || "";
  const m = openModal({
    title: "手工备注",
    narrow: true,
    body:
      `<div class="note-target"><span class="mono">${esc(what)}</span>${zh ? `<span class="mut">${esc(zh)}</span>` : ""}</div>` +
      `<textarea class="ta" id="noteText" placeholder="写你自己对${f ? "这个字段" : "这张表"}的补充说明，例如取值含义、注意事项。没有中文名时，第一行会显示成中文名">${esc(old?.content ?? "")}</textarea>` +
      `<div class="note-meta">${old ? `上次修改：${esc(old.author)} · ${esc(old.updatedAt.replace("T", " ").slice(0, 16))}` : "还没有备注"}</div>` +
      `<div class="note-tip">手工备注单独保存。连库同步不会改它；把数据文件拷给同事时会一起带走。</div>`,
    foot:
      `<button class="btn" data-mact="note-del"${old ? "" : " disabled"}>${icon("trash")}删除</button>` +
      `<button class="btn" data-close>取消</button>` +
      `<button class="btn primary" data-mact="note-save">${icon("check")}保存</button>`,
  });
  const ta = m.querySelector<HTMLTextAreaElement>("#noteText");
  if (ta) {
    ta.focus();
    ta.setSelectionRange(ta.value.length, ta.value.length);
  }
  const save = async (text: string) => {
    try {
      // 内容是空的就等于删掉这条备注
      await api.setNote(d.id, t.key, f ? f.key : null, text.trim());
    } catch (e) {
      toast("保存手工备注失败：" + message(e), true);
      return false;
    }
    closeModal();
    await onSaved();
    toast(text.trim() ? "已保存手工备注" : "已清空手工备注");
    return true;
  };
  MODAL["note-save"] = () => void save(ta?.value ?? "");
  MODAL["note-del"] = () => void save("");
}
