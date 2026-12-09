/* 基础工具。照原型的“基础工具”一段搬过来。 */

export const $ = <T extends HTMLElement = HTMLElement>(sel: string, root: ParentNode = document): T | null =>
  root.querySelector<T>(sel);

export const $$ = <T extends HTMLElement = HTMLElement>(sel: string, root: ParentNode = document): T[] =>
  Array.from(root.querySelectorAll<T>(sel));

export const esc = (s: unknown): string => {
  const map: Record<string, string> = { "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" };
  return String(s ?? "").replace(/[&<>"']/g, (c) => map[c]);
};

export const icon = (name: string, cls = ""): string =>
  `<svg class="ic ${cls}" aria-hidden="true"><use href="#i-${name}"/></svg>`;

export const lc = (s: unknown): string => String(s ?? "").toLowerCase();

// pdm 注释里偶尔带 HTML 标签（旧工具的编辑器留下的），界面上按纯文本显示
export const plain = (s: unknown): string =>
  String(s ?? "")
    .replace(/<[^>]*>/g, " ")
    .replace(/&nbsp;/gi, " ")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&amp;/g, "&")
    .replace(/[ \t]+/g, " ")
    .replace(/ *\n */g, "\n")
    .trim();

// 没有中文名但有手工备注的，把备注的第一行当中文名显示（标成手工的）
export const firstLine = (s: unknown): string =>
  String(s ?? "")
    .split(/\r?\n/)
    .map((x) => x.trim())
    .find(Boolean) || "";

export const nowStr = (): string => {
  const d = new Date();
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
};

/** 把“2026-11-26T19:40:12+08:00”这样的时间显示成“2026-11-26 19:40” */
export const timeText = (iso: unknown): string => String(iso ?? "").replace("T", " ").slice(0, 16);

// 转义并把命中关键字包上 <mark>
export function hi(text: string, terms: string[]): string {
  const s = String(text ?? "");
  if (!terms || !terms.length) return esc(s);
  const low = s.toLowerCase();
  if (low.length !== s.length) return esc(s);
  const ranges: [number, number][] = [];
  for (const t of terms) {
    if (!t) continue;
    for (let i = low.indexOf(t); i >= 0; i = low.indexOf(t, i + t.length)) ranges.push([i, i + t.length]);
  }
  if (!ranges.length) return esc(s);
  ranges.sort((a, b) => a[0] - b[0]);
  const merged: [number, number][] = [];
  for (const r of ranges) {
    const last = merged[merged.length - 1];
    if (last && r[0] <= last[1]) last[1] = Math.max(last[1], r[1]);
    else merged.push(r);
  }
  let out = "";
  let pos = 0;
  for (const [a, b] of merged) {
    out += esc(s.slice(pos, a)) + "<mark>" + esc(s.slice(a, b)) + "</mark>";
    pos = b;
  }
  return out + esc(s.slice(pos));
}

export function toast(msg: string, warn = false): void {
  const box = $("#toasts");
  if (!box) return;
  const n = document.createElement("div");
  n.className = "toast" + (warn ? " warn" : "");
  n.innerHTML = icon(warn ? "warn" : "check") + "<span>" + esc(msg) + "</span>";
  box.appendChild(n);
  setTimeout(() => {
    n.classList.add("out");
    setTimeout(() => n.remove(), 250);
  }, 3200);
}

export async function copyText(text: string, label?: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.style.cssText = "position:fixed;opacity:0";
    document.body.appendChild(ta);
    ta.select();
    document.execCommand("copy");
    ta.remove();
  }
  toast(label || "已复制：" + text);
}

// ---------------------------------------------------------------- 列宽拖动

/** 记住用户拖过的列宽，键是“前缀:列名”。放 localStorage，是每台机器自己的习惯 */
const COL_WIDTH_KEY = "pdmr-colw";

function savedColWidths(): Record<string, number> {
  try {
    const raw = localStorage.getItem(COL_WIDTH_KEY);
    return raw ? (JSON.parse(raw) as Record<string, number>) : {};
  } catch {
    return {};
  }
}

function saveColWidths(widths: Record<string, number>): void {
  try {
    localStorage.setItem(COL_WIDTH_KEY, JSON.stringify(widths));
  } catch {
    // 存不下就算了，这次会话里拖出的宽度还能用
  }
}

/** 把网格模板按空格拆成一条条轨道。minmax(120px,1.5fr) 里的逗号和括号不会拆错 */
function splitTracks(template: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let current = "";
  for (const ch of template) {
    if (ch === "(") depth += 1;
    else if (ch === ")") depth -= 1;
    if (ch === " " && depth === 0) {
      if (current) out.push(current);
      current = "";
    } else {
      current += ch;
    }
  }
  if (current) out.push(current);
  return out;
}

/** 模板里一条轨道最少占多宽：minmax(120px,1.5fr) 是 120，44px 是 44，不带下限的 fr 是 0 */
function trackMin(track: string): number {
  const minmax = /^minmax\(\s*([\d.]+)px/.exec(track);
  if (minmax) return parseFloat(minmax[1]);
  const px = /^([\d.]+)px$/.exec(track);
  return px ? parseFloat(px[1]) : 0;
}

const sum = (xs: number[]): number => xs.reduce((a, b) => a + b, 0);

/** 各列一共只有 `width` 这么宽时，每列最后多宽。`pref[i]` 是第 i 列想要的宽度：记住的宽度，没拖过的是模板里的下限。
 * 加起来放得下就原样；放不下按比例收窄，每列至少留 `least`（栏被拖窄、记住的列宽太宽、拖宽了别的列，都是这一条）；
 * 连 `least` 都留不住（栏被拖得极窄）只能整体按比例挤。结果加起来不超过 `width` */
export function fitWidths(width: number, pref: number[], least: number): number[] {
  const total = sum(pref);
  if (total <= width) return pref;
  const base = pref.length * least;
  if (base > width) return pref.map((p) => (p * width) / total);
  const k = (width - base) / (total - base);
  return pref.map((p) => least + (p - least) * k);
}

/** 已经挂过“表头跟着行横向滚动”的行容器。清单的行容器不重建，每次渲染都会再调一遍，别重复挂 */
const scrollSynced = new WeakSet<HTMLElement>();
/** 每个网格上的 ResizeObserver。清单的网格不重建，重新挂以前先断开上一个 */
const fitters = new WeakMap<HTMLElement, ResizeObserver>();
/** 清单的列放不下时按比例收窄，每列至少留这么宽，免得被挤没（拖宽一列时也一样） */
const LEAST = 24;

/** 让一排表头可以拖宽度。
 * `head` 是表头那一行，`grid` 是套着列模板变量（--cols、--fcols）的网格元素（紧挨在表头后面的是滚动的行），
 * `prefix` 和列名（表头格上的 data-col）一起组成记住宽度的键。
 * `fit` 为真（清单）时各列加起来不许超过栏宽：栏变窄、或者记住的列宽太宽，就按比例收窄，栏里不出横向滚动条。
 * 表头每次渲染都会重建，所以每次渲染完都要调一次。 */
export function resizableColumns(head: HTMLElement, grid: HTMLElement, varName: string, prefix: string, fit = false): void {
  const cells = Array.from(head.children) as HTMLElement[];
  // 调用以前调用方已经把模板写进变量里了，这里读出来当底子
  const base = splitTracks(grid.style.getPropertyValue(varName));
  const names = cells.map((c) => c.dataset.col);
  const key = (i: number): string => prefix + ":" + names[i];
  const mins = base.map(trackMin);
  const setTracks = (tracks: string[]): void => grid.style.setProperty(varName, tracks.join(" "));
  /** 各列记住的宽度，没拖过的是 null */
  const prefs = (): (number | null)[] => {
    const saved = savedColWidths();
    return names.map((_, i) => saved[key(i)] ?? null);
  };
  // 拖过的列换成记住的宽度，没拖过的还是模板里的
  const wanted = (pref: (number | null)[]): string[] => base.map((t, i) => (pref[i] ? `${pref[i]}px` : t));
  /** 照记住的宽度排一遍。放得下弹性列自己会伸开；放不下全部定成收窄以后的宽度 */
  const layout = (pref: (number | null)[], width: number): void => {
    const nat = pref.map((p, i) => p ?? mins[i]);
    if (sum(nat) <= width) setTracks(wanted(pref));
    else setTracks(fitWidths(width, nat, LEAST).map((w) => `${Math.floor(w)}px`));
  };

  const scroller = head.nextElementSibling as HTMLElement | null;
  /** 清单里各列一共能占多宽：表头的内容宽度，扣掉列间的空隙。
   * 再让出 1px：轨道的宽度取整以后可能比量出来的多出零点几个像素，行那边就会多出一条横向滚动条。
   * 不收进栏里（详情的字段表格）时是 0 */
  const room = (): number => {
    if (!fit) return 0;
    // 行那边有竖滚动条时，让表头右边补上一样宽的空白（样式里的 --sb）：弹性列是表头、行各排各算的，
    // 表头比行宽出一条滚动条，算出来的列宽就对不上
    const scrollbar = scroller ? scroller.offsetWidth - scroller.clientWidth : 0;
    head.style.setProperty("--sb", scrollbar ? `${scrollbar}px` : "");
    const cs = getComputedStyle(head);
    const gaps = (cells.length - 1) * (parseFloat(cs.columnGap) || 0);
    const inner = head.getBoundingClientRect().width - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
    return inner - gaps - 1;
  };
  /** 照记住的宽度把清单收进栏里。栏藏着的时候量不出宽度，显示出来时 ResizeObserver 会再叫一遍 */
  const squeeze = (): void => {
    const width = room();
    if (width > 0) layout(prefs(), width);
  };
  /** 清单里第 i 列显示成 `target` 这么宽时，它该记住多宽。栏里放不下时各列都在按比例收，
   * 直接记鼠标量出来的宽度，这一列就不跟手了。显示的宽度随记住的宽度只增不减，对半找 */
  const remember = (i: number, target: number): number => {
    const width = room();
    const others = prefs();
    const shown = (p: number): number => {
      const nat = others.map((x, j) => (j === i ? p : (x ?? mins[j])));
      return sum(nat) <= width ? p : fitWidths(width, nat, LEAST)[i];
    };
    let lo = 30;
    let hi = 1600;
    if (shown(hi) <= target) return hi;
    while (hi - lo > 0.5) {
      const mid = (lo + hi) / 2;
      if (shown(mid) < target) lo = mid;
      else hi = mid;
    }
    return Math.round(hi);
  };
  if (fit) {
    // 栏的宽度一变（拖分隔条、缩窗口、行多了出竖滚动条）就重新收一次。
    // ResizeObserver 是排版以后、绘制以前叫的，不会先画出越界的一帧
    fitters.get(grid)?.disconnect();
    const observer = new ResizeObserver(squeeze);
    observer.observe(head);
    if (scroller) observer.observe(scroller);
    fitters.set(grid, observer);
    squeeze();
  } else {
    setTracks(wanted(prefs()));
  }

  // 行横向滚动时表头跟着走。表头和行是两个元素，不跟着走滚过以后列就对不上了
  if (scroller && !scrollSynced.has(scroller)) {
    scrollSynced.add(scroller);
    scroller.addEventListener("scroll", () => {
      head.scrollLeft = scroller.scrollLeft;
    });
  }

  // 表头格右缘加一道把手
  cells.forEach((cell, i) => {
    const name = names[i];
    if (!name) return;
    const grip = document.createElement("span");
    grip.className = "col-rs";
    grip.title = "拖动调整列宽";
    // 点在把手上不要当成点表头（表头是排序）
    grip.addEventListener("click", (e) => e.stopPropagation());
    grip.addEventListener("pointerdown", (e) => {
      e.preventDefault();
      e.stopPropagation();
      // 把指针抓到把手上：拖出窗口、被系统打断（pointercancel）时事件也不会丢。
      // 抓不上（指针已经不活跃等）也没关系，下面的窗口级监听还在兜底
      try {
        grip.setPointerCapture(e.pointerId);
      } catch {}
      const startX = e.clientX;
      const startWidth = cell.getBoundingClientRect().width;
      const widths = savedColWidths();
      grip.classList.add("on");
      // 清单里这一列最多长到把栏占满，别的列各留一点，免得被挤没。
      // 详情的字段表格本来就横向滚动，上限还是 1600
      const most = fit ? Math.max(30, room() - LEAST * (cells.length - 1)) : 1600;
      // 拖动的时候别一个 pointermove 重排一次（行多的时候会顿）：
      // 宽度先记下来，一帧画一次
      let frame = 0;
      // 详情里记的是显示的宽度；清单里记的是换算过、要写进 localStorage 的宽度（见 remember）
      let width = 0;
      let pref = 0;
      const apply = (): void => {
        frame = 0;
        if (!fit) {
          const current = splitTracks(grid.style.getPropertyValue(varName));
          current[i] = `${width}px`;
          setTracks(current);
        } else {
          const all = prefs();
          all[i] = pref;
          const widthNow = room();
          if (widthNow > 0) layout(all, widthNow);
        }
      };
      const onMove = (ev: PointerEvent) => {
        width = Math.max(30, Math.min(most, Math.round(startWidth + ev.clientX - startX)));
        pref = fit ? remember(i, width) : width;
        widths[key(i)] = pref;
        if (!frame) frame = requestAnimationFrame(apply);
      };
      // 松开、被系统打断、窗口失去焦点，都算拖动结束，一样要收尾
      const end = (): void => {
        grip.classList.remove("on");
        document.body.classList.remove("dragging");
        window.removeEventListener("pointermove", onMove);
        window.removeEventListener("pointerup", onUp);
        window.removeEventListener("pointercancel", end);
        window.removeEventListener("blur", end);
        if (frame) cancelAnimationFrame(frame);
        apply();
        saveColWidths(widths);
      };
      const onUp = end;
      document.body.classList.add("dragging");
      window.addEventListener("pointermove", onMove);
      window.addEventListener("pointerup", onUp);
      window.addEventListener("pointercancel", end);
      window.addEventListener("blur", end);
    });
    cell.appendChild(grip);
  });
}
