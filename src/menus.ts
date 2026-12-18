/* 菜单栏（标题栏下面单独一排）和里面的“关于”。
 * 菜单栏是 2026-12-16 用户要求加的，照传统桌面软件的样子；设计方案和原型里没有。
 * “打开项目”“连库同步”原来是下面那一行右边的按钮，2026-12-17 按用户看过的设计方案挪了进来。
 * 菜单项靠 data-act 认，点的时候交给 main.ts 传进来的动作，这里不管那些动作具体做什么。
 * “关于”里的版本号、内置 SQLite 的版本从后端来（`app_info`），第一次点开时问一次，记在 D.app 里；
 * 能做什么、连库的规矩是固定的话，写在这里。后端给的 name 是 Cargo 的包名（pdm-reader），界面上显示的名称写死，和顶栏一致 */

import { api } from "./api";
import { openModal } from "./modal";
import { D } from "./state";
import { $, $$, esc, icon } from "./util";

/** 菜单栏里的四个动作 */
export interface MenuActions {
  open: () => void;
  sync: () => void;
  about: () => void;
  exit: () => void;
}

/** 现在显示着的几个菜单（不能连库的版本没有“数据库”） */
const menus = (): HTMLElement[] => $$(".menubar > .menu").filter((m) => !m.hasAttribute("hidden"));
const menuOf = (el: Element | null): HTMLElement | null => el?.closest<HTMLElement>(".menu") ?? null;
const items = (menu: HTMLElement): HTMLElement[] => $$<HTMLElement>(".menu-item:not([disabled])", menu);
// 开没开一律看 hidden 这个属性在不在（类型上它是“布尔或字符串”，不直接读它的值）
const isOpen = (menu: HTMLElement): boolean => !menu.querySelector<HTMLElement>(".menu-pop")?.hasAttribute("hidden");

/** 开合一个菜单。标题跟着有浅底，aria-expanded 告诉读屏软件它展开着东西 */
function show(menu: HTMLElement, open: boolean): void {
  menu.querySelector<HTMLElement>(".menu-pop")?.toggleAttribute("hidden", !open);
  const title = menu.querySelector<HTMLElement>(".menu-title");
  title?.setAttribute("aria-expanded", String(open));
  title?.classList.toggle("on", open);
}

/** 切换时让焦点跟着菜单走。旧菜单项隐藏后焦点会退到页面，方向键就会误操作清单。 */
function openMenu(menu: HTMLElement, focusItem: boolean): void {
  for (const m of menus()) show(m, m === menu);
  const first = focusItem ? items(menu)[0] : null;
  (first ?? menu.querySelector<HTMLElement>(".menu-title"))?.focus();
}

/** 菜单栏上的事：点标题开合、开着的时候移到别的标题上就换过去、点外面收起、键盘上下左右和 Esc。
 * 动作由 main.ts 传进来 */
export function bindMenus(actions: MenuActions): void {
  const root = $(".menubar");
  if (!root) return;

  root.addEventListener("click", (e) => {
    const item = (e.target as HTMLElement).closest<HTMLElement>(".menu-item");
    const menu = menuOf(item ?? (e.target as HTMLElement).closest(".menu-title"));
    if (!menu) return;
    // 点到的是菜单项：先收起再办事，弹窗出来的时候菜单已经不在了
    if (item) {
      for (const m of menus()) show(m, false);
      actions[item.dataset.act as keyof MenuActions]?.();
      return;
    }
    if (isOpen(menu)) show(menu, false);
    else openMenu(menu, true);
  });

  // 有菜单开着的时候，鼠标移到别的标题上就换过去（传统菜单的做法）
  root.addEventListener("pointerover", (e) => {
    const menu = menuOf((e.target as HTMLElement).closest(".menu-title"));
    if (menu && !isOpen(menu) && menus().some(isOpen)) openMenu(menu, false);
  });

  // 点到菜单栏外面就收起。听 pointerdown：点到别的东西时菜单先收起，那个东西照样管用
  document.addEventListener("pointerdown", (e) => {
    if (!root.contains(e.target as Node)) for (const m of menus()) show(m, false);
  });
  // 焦点走出菜单栏（比如按 Tab）也收起
  root.addEventListener("focusout", (e) => {
    if (e.relatedTarget instanceof Node && !root.contains(e.relatedTarget)) for (const m of menus()) show(m, false);
  });

  // 处理了的键不再往外传：全局还挂着“上下键换表”，不拦的话菜单开着也会动后面的清单
  root.addEventListener("keydown", (e) => {
    const here = menuOf(e.target as HTMLElement) ?? menus()[0];
    if (!here) return;
    const list = menus();
    const its = items(here);
    const at = its.indexOf(document.activeElement as HTMLElement);
    const anyOpen = list.some(isOpen);
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      e.stopPropagation();
      const step = e.key === "ArrowDown" ? 1 : -1;
      // 菜单没开、或者焦点还在标题上：先开，上箭头落到最后一项
      if (!isOpen(here) || at < 0) {
        openMenu(here, true);
        if (step < 0) its[its.length - 1]?.focus();
      } else {
        its[(at + step + its.length) % its.length]?.focus();
      }
    } else if ((e.key === "ArrowLeft" || e.key === "ArrowRight") && anyOpen) {
      // 左右键在菜单之间换。菜单都没开的时候不管，不拦
      e.preventDefault();
      e.stopPropagation();
      const step = e.key === "ArrowRight" ? 1 : -1;
      openMenu(list[(list.indexOf(here) + step + list.length) % list.length], true);
    } else if (e.key === "Escape" && anyOpen) {
      e.preventDefault();
      e.stopPropagation();
      for (const m of list) show(m, false);
      here.querySelector<HTMLElement>(".menu-title")?.focus();
    }
  });
}

export async function openAbout(): Promise<void> {
  // 第一次点开时问后端，之后用记着的这份。问不到就不写版本号，框照样能开
  if (!D.app) D.app = await api.appInfo().catch(() => null);
  const app = D.app;
  const modal = openModal({
    title: "关于 PDM Reader",
    narrow: true,
    body:
      `<div class="about-box">` +
      `<div class="ahead"><span class="logo">${icon("db")}</span><div>` +
      `<div class="aname">PDM Reader${app ? `<span class="ver">版本 ${esc(app.version)}</span>` : ""}</div>` +
      `<div class="atag">数据字典工具</div></div></div>` +
      // 两句话各成一段：数据从哪来、之后做什么。合成一段的话这个宽度下“之后”正好被拆到两行
      `<p>新建项目时读一次 PowerDesigner 导出的 pdm，或者连库把表结构读进来，存成项目。</p>` +
      `<p>之后查表、搜字段、看详情、写备注都对着项目做，不用再连库。</p>` +
      `<h4>能做的事</h4><ul>` +
      `<li>表清单、搜表、搜字段、表详情、建表语句</li>` +
      `<li>手工备注，导出 HTML 和 Excel</li>` +
      // 不能连库的版本（Mac 第一版）不列这一条，该怎么办写在下面“连库同步”那一行
      (D.canSync
        ? `<li>连库同步表结构（Oracle 19c、MySQL）：只有点了“连接”或“开始同步”才会连库，只查数据字典，要用只读账号</li>`
        : "") +
      `</ul>` +
      // 信息表里原来还有“数据位置”“数据文件”两行，上面还有一条“导入同事给的数据文件”，
      // 2026-12-17 用户让去掉了
      `<dl class="kv">` +
      // 作者一行是 2026-12-17 用户让写的
      `<div><dt>作者</dt><dd>顾礼俊</dd></div>` +
      (app?.sqlite ? `<div><dt>内置引擎</dt><dd>SQLite ${esc(app.sqlite)}</dd></div>` : "") +
      (D.canSync ? "" : `<div><dt>连库同步</dt><dd>这个版本不带。在 Windows 上同步好以后，用“打开项目”把数据文件导入进来</dd></div>`) +
      `</dl>` +
      `</div>`,
    foot: `<button class="btn" data-close>关闭</button>`,
  });
  // 焦点挪到“关闭”上：留在菜单项上的话，框开着的时候按空格、回车会把框再开一遍
  $<HTMLButtonElement>(".modal-foot .btn", modal)?.focus();
}
