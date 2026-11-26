# PDM Reader

数据字典工具，用来替代旧工具 PdmReader。

- 新建项目时读一次 pdm（PowerDesigner 导出的 XML），作为没连库之前的兜底。
- 之后每个项目一个数据文件（内置 SQLite），手工备注也存在里面。
- 手动连库同步表结构，支持 Oracle 19c 和 MySQL。程序不会自己同步。
- Windows 和 Mac 都能用，Mac 第一版不连库。

## 文档

- 设计方案：`..\design\pdm-reader\设计方案.md`
- 界面原型：`..\design\pdm-reader\prototype\index.html`
- 给每次会话看的项目说明：`AGENTS.md`

## 开发

```sh
pnpm install
pnpm tauri dev                               # 开发模式：弹出窗口，改界面代码会自动刷新
pnpm typecheck                               # 界面的类型检查
cargo test --manifest-path src-tauri/Cargo.toml
pnpm tauri build                             # 打包
```
