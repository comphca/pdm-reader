/* 清单行高固定。上下留出没有渲染的行的高度，让原生滚动条仍然代表整份清单。 */
const BUFFER = 12;

export class ListViewport {
  private height = 32;
  private count = 0;
  private first = 0;
  private end = 0;
  private row = (_i: number) => "";
  private tail = "";

  constructor(private readonly body: HTMLElement) {
    body.addEventListener("scroll", () => this.draw());
    new ResizeObserver(() => this.draw()).observe(body);
  }

  reset(count: number, height: number, row: (i: number) => string, tail: string, keepScroll: boolean): void {
    this.count = count;
    this.height = height;
    this.row = row;
    this.tail = tail;
    this.body.style.setProperty("--row-height", height + "px");
    if (!keepScroll) this.body.scrollTop = 0;
    this.draw(true);
  }

  private draw(force = false): void {
    const { body, count, height } = this;
    const top = Math.min(count, Math.floor(body.scrollTop / height));
    const bottom = Math.min(count, top + Math.ceil(body.clientHeight / height) + 1);
    // 走到缓冲区的一半再换一批，避免每滚过一行就重建节点。
    if (!force && (this.first === 0 || top >= this.first + BUFFER / 2)
      && (this.end === count || bottom <= this.end - BUFFER / 2)) return;
    this.first = Math.max(0, top - BUFFER);
    this.end = Math.min(count, bottom + BUFFER);
    const space = (n: number) => n ? `<div aria-hidden="true" style="height:${n * height}px"></div>` : "";
    let html = space(this.first);
    for (let i = this.first; i < this.end; i++) html += this.row(i);
    body.innerHTML = html + space(count - this.end) + this.tail;
  }

  select(i: number, scroll: boolean): void {
    // 鼠标滚到很远的地方后按方向键，目标行可能还没有对应的节点。
    if (scroll && (i < this.first || i >= this.end)) {
      this.body.scrollTop = i * this.height;
      this.draw();
    }
    this.body.querySelector(".row.sel")?.classList.remove("sel");
    const row = this.body.querySelector<HTMLElement>(`.row[data-i="${i}"]`);
    row?.classList.add("sel");
    if (scroll) row?.scrollIntoView({ block: "nearest" });
  }
}
