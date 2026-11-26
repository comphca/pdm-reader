import { invoke } from "@tauri-apps/api/core";

// 骨架阶段：只验证界面能调到 Rust。正式界面按设计方案和原型来做。
interface AppInfo {
  name: string;
  version: string;
  sqlite: string;
}

function show(info: AppInfo) {
  const app = document.querySelector<HTMLElement>("#app");
  if (!app) return;
  const title = document.createElement("h1");
  title.textContent = info.name;
  const line = document.createElement("p");
  line.textContent = `版本 ${info.version} · SQLite ${info.sqlite}`;
  const ready = document.createElement("p");
  ready.textContent = "骨架已就绪，功能还没有开始做。";
  app.replaceChildren(title, line, ready);
}

function showError(err: unknown) {
  const app = document.querySelector<HTMLElement>("#app");
  if (!app) return;
  app.textContent = `读取后端信息失败：${String(err)}`;
}

invoke<AppInfo>("app_info").then(show, showError);
