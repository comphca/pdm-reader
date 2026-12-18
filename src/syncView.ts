import type { SyncSummary } from "./types";
import { esc, icon } from "./util";

export function sourceFormHtml(editing: boolean, hasSources: boolean): string {
  return `
    <div class="sync-heading">
      <h3>${editing ? "修改数据源" : "新建数据源"}</h3>
      ${hasSources ? '<button class="btn sm ghost" id="srcClose">返回数据源列表</button>' : ""}
    </div>
    <div class="sync-fields">
      <label>数据源名称<input class="input" id="srcName" placeholder="订单中心 · 测试库"></label>
      <label>数据库类型<select class="input" id="srcKind"><option value="oracle">Oracle</option><option value="mysql">MySQL</option></select></label>
      <label>主机<input class="input" id="srcHost" placeholder="主机名或 IP 地址" spellcheck="false"></label>
      <div class="sync-server">
        <label>端口<input class="input" id="srcPort" inputmode="numeric"></label>
        <label><span id="srcServiceLabel">服务名</span><input class="input" id="srcService" spellcheck="false"></label>
      </div>
      <label>用户名<input class="input" id="srcUser" placeholder="只读账号" spellcheck="false" autocomplete="off"></label>
      <label>密码<input class="input" id="srcPassword" type="password" placeholder="${editing ? "留空沿用已保存的密码" : "保存在系统钥匙串"}" autocomplete="new-password"></label>
    </div>`;
}

export function syncFormHtml(compareLength: boolean): string {
  return `
    <fieldset id="sourceFields">
      <div id="savedSource">
        <div class="sync-line">
          <label for="syncSource">数据源</label>
          <select class="input" id="syncSource"></select>
          <button class="btn" id="syncEdit" title="修改数据源">修改</button>
          <button class="btn" id="syncNew" title="新建数据源">${icon("plus", "sm")}新建</button>
        </div>
        <div class="sync-sub" id="srcHint"></div>
      </div>
      <div id="newSrc" hidden></div>
    </fieldset>
    <div id="projectBox"></div>
    <div id="connInfo" role="status"></div>
    <section id="syncRange" aria-labelledby="rangeTitle">
      <div class="sync-heading">
        <h3 id="rangeTitle">同步范围</h3>
        <span id="rangeCount" aria-live="polite"></span>
        <div class="mini" id="schemaFilterBox" hidden>${icon("search")}<input id="schemaFilter" aria-label="筛选同步范围"></div>
        <span id="rangeAction"></span>
      </div>
      <div id="syncSchema"></div>
    </section>
    <div class="sync-options">
      <label class="check" title="比较字符长度、精度和小数位"><input type="checkbox" id="cmpLength"${compareLength ? " checked" : ""}>比对字段长度</label>
      <details id="syncHelp">
        <summary>同步说明</summary>
        <div>
          <p>仅查询数据字典。密码保存在系统钥匙串。</p>
          <p>Oracle 账号需要 <span class="mono">CREATE SESSION</span> 和 <span class="mono">SELECT_CATALOG_ROLE</span>，MySQL 账号需要目标库的 <span class="mono">SELECT</span> 权限。</p>
          <p>始终比对表和字段的增删。中文名优先取自 PDM，其次取自库中注释。可另填备注。</p>
        </div>
      </details>
    </div>`;
}

export function resultHtml(name: string, s: SyncSummary): string {
  const num = (n: number) => n.toLocaleString();
  const stat = (label: string, n: number) => `<div><dt>${label}</dt><dd>${num(n)}</dd></div>`;
  const missing = s.goneTableCount || s.goneColumnCount
    ? `<p>库中不存在的 ${num(s.goneTableCount)} 张表、${num(s.goneColumnCount)} 个字段已标记并隐藏。</p>` : "";
  const skipped = s.skipped.length
    ? `<details class="sync-skipped"><summary>${num(s.skipped.length)} 张同名表未写入</summary>
        ${s.skipped.map(x => `<p><span class="mono">${esc(x.schema)}.${esc(x.name)}</span>（保留 ${esc(x.keptSchema)} 下的表）</p>`).join("")}
      </details>` : "";
  return `
    <div class="sync-result">
      <h3>${icon("check")}同步完成，已写入“${esc(name)}”</h3>
      <dl class="sync-totals">${stat("表", s.tableCount)}${stat("字段", s.columnCount)}${stat("表注释", s.tableCommentCount)}${stat("字段注释", s.columnCommentCount)}${stat("主键列", s.pkColumnCount)}</dl>
      <p>新增 <b>${num(s.newTableCount)}</b> 张表，变更 <b>${num(s.changedTableCount)}</b> 张，未变化 <b>${num(s.sameTableCount)}</b> 张。</p>
      <p>有中文说明的字段 <b>${num(s.namedColumnCount)} / ${num(s.columnCount)}</b></p>
      ${missing}${skipped}
      ${s.backupFile ? `<div class="sync-backup">写入前的备份　${esc(s.backupFile)}</div>` : ""}
    </div>`;
}
