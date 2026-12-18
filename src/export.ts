// 打开时固定三个导出范围，预览和保存使用同一份选择。
import { save } from "@tauri-apps/plugin-dialog";
import { api, message } from "./api";
import { closeModal, openModal } from "./modal";
import { S } from "./state";
import type { ExportScope, TableDetail } from "./types";
import { $, esc, icon, toast } from "./util";

type Format = "html" | "xlsx";
interface Choice {
  label: string;
  scope: ExportScope;
}

function choices(t: TableDetail): Choice[] {
  const projectId = t.project.id;
  // 搜字段时一张表可以出现多次。不同项目的同名表要分别保留。
  const tables = new Map<string, { projectId: string; key: string }>();
  for (const r of S.list) {
    const ref = { projectId: r.d.id, key: r.t.key };
    tables.set(JSON.stringify([ref.projectId, ref.key]), ref);
  }
  const projectCount = t.project.tableCount + t.project.viewCount + t.project.goneTableCount;
  return [
    { label: "当前表 · " + t.name, scope: { kind: "table", projectId, key: t.key } },
    { label: `当前列表 · ${tables.size} 张表`, scope: { kind: "list", tables: [...tables.values()] } },
    { label: `整个项目 · ${t.project.name}（${projectCount} 张表）`, scope: { kind: "project", projectId } },
  ];
}

export function openExport(t: TableDetail): void {
  const options = choices(t);
  const m = openModal({
    title: "导出数据字典",
    body: `
      <label>导出范围<select class="input" id="exScope">
        ${options.map(c => `<option value="${c.scope.kind}">${esc(c.label)}</option>`).join("")}
      </select></label>
      <label>文件格式<select class="input" id="exFormat">
        <option value="html">HTML 网页（.html）</option>
        <option value="xlsx">Excel 工作簿（.xlsx）</option>
      </select></label>
      <div class="export-hint" role="status"></div>`,
    foot: `<button class="btn" data-close>取消</button>
      <button class="btn" id="exPreview">${icon("eye")}预览</button>
      <button class="btn primary" id="exSave">${icon("download")}导出</button>`,
  });
  m.classList.add("export-dialog");
  const scope = $<HTMLSelectElement>("#exScope", m)!;
  const format = $<HTMLSelectElement>("#exFormat", m)!;
  const preview = $<HTMLButtonElement>("#exPreview", m)!;
  const submit = $<HTMLButtonElement>("#exSave", m)!;
  const hint = $(".export-hint", m)!;
  const limited = S.total > S.list.length;
  const update = (): void => {
    preview.hidden = format.value !== "html";
    hint.hidden = scope.value !== "list" || !limited;
  };
  if (limited) hint.textContent = `仅导出已列出的前 ${S.list.length} 个字段所在的表。`;
  scope.onchange = format.onchange = update;
  update();
  scope.focus();

  const run = async (showPreview: boolean): Promise<void> => {
    const choice = options[scope.selectedIndex];
    const ext = format.value as Format;
    scope.disabled = format.disabled = submit.disabled = preview.disabled = true;
    try {
      const info = await api.export(choice.scope, ext, null);
      if (!m.isConnected) return;
      if (showPreview) {
        if (info.html) openPreview(choice, info.html, info.fileName);
      } else {
        await saveFile(m, choice.scope, ext, info.fileName);
      }
    } catch (e) {
      toast("导出失败：" + message(e), true);
    } finally {
      scope.disabled = format.disabled = submit.disabled = preview.disabled = false;
    }
  };
  preview.onclick = () => void run(true);
  submit.onclick = () => void run(false);
}

function openPreview(choice: Choice, html: string, fileName: string): void {
  const m = openModal({
    title: "HTML 导出预览",
    wide: true,
    body: `<iframe class="frame" title="数据字典预览"></iframe>`,
    foot: `<span class="left export-scope">${esc(choice.label)}</span>
      <button class="btn" data-close>关闭</button>
      <button class="btn primary" id="exSave">${icon("download")}导出 HTML</button>`,
  });
  $<HTMLIFrameElement>("iframe", m)!.srcdoc = html;
  const submit = $<HTMLButtonElement>("#exSave", m)!;
  submit.focus();
  submit.onclick = async () => {
    submit.disabled = true;
    try {
      await saveFile(m, choice.scope, "html", fileName);
    } catch (e) {
      toast("导出失败：" + message(e), true);
    } finally {
      submit.disabled = false;
    }
  };
}

async function saveFile(m: HTMLElement, scope: ExportScope, format: Format, fileName: string): Promise<void> {
  const path = await save({
    defaultPath: fileName,
    filters: [{ name: format === "html" ? "网页" : "Excel", extensions: [format] }],
  });
  if (!path || !m.isConnected) return;
  const exported = await api.export(scope, format, path);
  if (m.isConnected) closeModal();
  toast("已导出：" + exported.path);
}
