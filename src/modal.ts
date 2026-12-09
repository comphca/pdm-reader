/* 弹窗和弹窗里的动作。照原型的“弹窗”一段。
 * 弹窗底部和内容里的按钮用 data-mact="名字" 标记，点的时候查 MODAL 里有没有这个名字的动作。 */

import { esc, icon } from "./util";

export const MODAL: Record<string, () => void> = {};

/** 弹窗关掉时要收尾的事，比如不再听拖放事件 */
const closeHooks: (() => void)[] = [];

export function onModalClose(hook: () => void): void {
  closeHooks.push(hook);
}

export interface ModalOptions {
  title: string;
  body: string;
  /** 底部一排按钮。不给就没有底栏 */
  foot?: string;
  wide?: boolean;
  narrow?: boolean;
}

/** 打开一个弹窗，返回弹窗本身，方便往里面找元素 */
export function openModal({ title, body, foot, wide, narrow }: ModalOptions): HTMLElement {
  const root = document.querySelector<HTMLElement>("#modal");
  if (!root) throw new Error("页面上没有弹窗容器");
  root.hidden = false;
  root.innerHTML =
    `<div class="modal${wide ? " wide" : ""}${narrow ? " narrow" : ""}" role="dialog" aria-label="${esc(title)}">` +
    `<div class="modal-head"><div class="mt">${esc(title)}</div><button class="btn sm ghost" data-close aria-label="关闭">${icon("x")}</button></div>` +
    `<div class="modal-body">${body}</div>${foot ? `<div class="modal-foot">${foot}</div>` : ""}</div>`;
  for (const k of Object.keys(MODAL)) delete MODAL[k];
  for (const hook of closeHooks.splice(0)) hook();
  return root.firstElementChild as HTMLElement;
}

export function closeModal(): void {
  const root = document.querySelector<HTMLElement>("#modal");
  if (!root) return;
  root.hidden = true;
  root.innerHTML = "";
  for (const hook of closeHooks.splice(0)) hook();
}

export function modalOpen(): boolean {
  return !document.querySelector<HTMLElement>("#modal")?.hidden;
}
