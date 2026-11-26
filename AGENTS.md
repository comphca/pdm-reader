# PDM Reader：项目说明

每次新会话先读这个文件。它说明项目是什么、依据在哪里、什么不能做、怎么开发、做到哪了。

## 项目是什么

替代旧工具 PdmReader 的数据字典工具，Windows 和 Mac 都能用。

- 新建项目时读一次 pdm（PowerDesigner 另存的 XML），作为没连库之前的兜底。之后程序不再读 pdm。
- 每个项目一个数据文件（内置 SQLite），表结构、中文名、手工备注都在里面。
- 手动连库同步表结构，支持 Oracle 19c 和 MySQL。只有用户点了“开始同步”才会连库。
- Mac 第一版不连库：在 Windows 上同步后，把数据目录拷过去。

## 动手之前先读

| 内容 | 位置 |
|---|---|
| 设计方案，唯一的依据 | `D:\projects\personal\design\pdm-reader\设计方案.md` |
| 界面原型，界面照它做 | `D:\projects\personal\design\pdm-reader\prototype\`，入口是 `index.html`，逻辑在 `app.js`，样式在 `style.css` |
| 验收数据，M1 对账用 | `D:\projects\personal\design\pdm-reader\验收数据\` |
| pdm 原件和旧工具，只能读 | `D:\Tools\pdm38\PdmReader\` |

本文件和设计方案不一致时，以设计方案为准。设计方案没写到的地方，先问用户再动手。

## 不能做的事

- 不改动 `D:\Tools\pdm38\` 下的任何文件，只读。
- 不在 `D:\projects\3.8trunk\` 下做任何事，那是和本项目无关的源码目录。
- 连库只用只读账号，只查数据字典，不查业务数据。用户没有提供只读账号时不连库。
- 下面这些是明确不要的，不要加：自动同步、定时同步、变更清单、WIKI 导出、自动导出、服务端、账号权限。
- 数据文件、验收数据、原型里的 `data.js` 都是完整的表结构，不提交进仓库，不外传。

## 开发命令

在项目根目录执行：

```sh
pnpm install
pnpm tauri dev        # 开发模式：弹出窗口，改代码会自动重新编译和刷新
pnpm typecheck        # 界面的类型检查
cargo test --manifest-path src-tauri/Cargo.toml
pnpm tauri build      # 打包
```

第一次编译 Rust 要 6 到 9 分钟，之后增量编译大约 20 秒。

`cargo fmt` 和 `cargo clippy` 这台机器上还没装，装好后再用，见下面“这台机器的环境”。

## 代码结构

| 位置 | 放什么 |
|---|---|
| `src-tauri/src/cmds/` | 给界面调用的 Tauri 命令。只解析参数、调用后端模块、把结果转成 JSON，业务逻辑不放这里 |
| `src-tauri/src/pdm/` | pdm 解析 |
| `src-tauri/src/storage/` | SQLite 数据文件：打开、建表升级、事务、备份 |
| `src-tauri/src/db/` | 连库读数据字典，Oracle 和 MySQL 各一个文件 |
| `src-tauri/src/sync/` | 比对项和写入 |
| `src-tauri/src/export/` | 导出 HTML 和 Excel |
| `src/` | 界面，TypeScript + Vite，不引入大型框架 |

约定：

- 界面照原型做，把 `app.js` 的结构和交互移植成 TypeScript，不另起一套设计。
- 数据库密码用 `keyring` 存系统钥匙串，不写进数据文件和 `settings.json`。
- 界面文字、注释、提交说明都用中文。注释写“为什么这么做”，不重复代码本身。
- 做完一步要实际跑一遍再报告结果，没跑的要说没跑。每个里程碑的验收标准见设计方案第 9 节。

## 进度

按设计方案的里程碑走。

| 阶段 | 状态 |
|---|---|
| 骨架 | 2026-11-26 完成。Tauri 2 工程能编译、能运行，界面能调到 Rust。设计方案里用到的依赖都已加进 `Cargo.toml` 并编译通过。模块目录已建好，除 `cmds::app_info` 外还是空的 |
| M0 连库验证 | 未开始。需要用户提供 Oracle 和 MySQL 的只读账号 |
| M1 读 pdm | 未开始 |
| M2 连库 | 未开始 |
| M3 协作 | 未开始 |

完成一个阶段后，更新上面的表。

## 这台机器的环境

2026-11-26 确认过：

- Rust stable 1.98（x86_64-pc-windows-msvc）、Node 24、pnpm 10、git、WebView2 都已安装。
- npm 走公司内部的 Artifactory，cargo 走 rsproxy 镜像，都能正常下载。
- GitHub 从命令行连不上，不要依赖 GitHub 上的 git 仓库或下载地址。
- C++ 编译工具是 VS 2017 的生成工具，Windows SDK 是 10.0.17763。实测够用：Tauri 2 以及 SQLite、Oracle 驱动、MySQL 驱动都能编译，不需要装新版。
- `rustfmt` 和 `clippy` 组件没装。需要时执行 `rustup component add rustfmt clippy`。
- `oracledb` 是测试版（26.0.0-beta.6），版本已经固定在 `Cargo.lock` 里，不要主动升级。
