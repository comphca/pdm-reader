# PDM Reader：项目说明

每次新会话先读这个文件。它说明项目是什么、依据在哪里、什么不能做、怎么开发、做到哪了。

## 项目是什么

替代旧工具 PdmReader 的数据字典工具，Windows 和 Mac 都能用。

- 新建项目时读一次 pdm（PowerDesigner 另存的 XML），作为没连库之前的兜底。之后程序不再读 pdm。
- 手头没有 pdm 也行：在“连库同步”的弹窗里填一个新项目名，表结构直接从数据库读进来（2026-11-27 按用户的要求加的，设计方案里没有这条）。
- 每个项目一个数据文件（内置 SQLite），表结构、中文名、手工备注都在里面。扩展名是标准的 `.sqlite`（2026-11-28 用户定的，Navicat 这类工具直接认；设计方案 4.2 写的 .pdmreader 是旧版，旧文件照样打开）。
- 绿色版可以便携（2026-11-28 用户要求）：exe 旁边放一个空文件 `便携模式.txt`，数据（数据文件、settings.json、logs、backup）就存在 exe 所在的目录，整个文件夹拷走就是全部；没有这个文件就按设计方案存到“文档\PDM Reader”。文件夹要可写。
- 便携模式下界面说“本文件夹”，不说一串绝对路径（2026-11-29 用户指出绝对路径会让人以为是写死的；其实它一直是当前实例实际的数据目录，拷到谁的机器显示谁的路径）。`boot_data` 带 `portable` 字段（数据目录是不是 exe 旁边），`project.ts` 按它换文案。
- “打开项目”弹窗里关于同事数据文件和换电脑的两块说明先撤了（2026-11-29 用户要求）：弹窗只留拖入区、打开 .pdm 的说明和二进制 pdm 的警告。拖拽导入数据文件的功能本身保留（`project.ts` 的 handle 照旧认 .sqlite/.pdmreader），说明.txt 里留着给同事看的用法。
- 手动连库同步表结构，支持 Oracle 19c 和 MySQL。只有用户自己点了“连接”或“开始同步”才会连库。
- “打开项目”也能导入同事给的数据文件：按项目 ID 认，本机没有就新增一个，有就合并（表结构取上次同步时间新的那份，手工备注按四条规则处理）。
- 项目可以删除（2026-11-28 用户要求，设计方案里没有这条）：左边项目列表里悬停项目名出现垃圾桶，确认后数据文件和它在 backup 里的备份一起放进回收站（`trash` 这个库，Windows 和 Mac 都有，删错了能捞回来）；有同步正在进行时拒绝删除。删除的函数是 `storage/project.rs` 的 `remove`，测试里传直接删文件的实现，免得测试数据塞进系统回收站。
- Mac 第一版不连库：在 Windows 上同步后，用“打开项目”把数据文件导入进去。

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
- 数据文件、验收数据、原型里的 `data.js` 都是完整的表结构，不提交进仓库，不外传。仓库里的 `.gitignore` 挡着 `*.sqlite`、`*.pdmreader` 和分发包（`绿色版/`、根目录的 zip）。2026-12-09 以前它只挡 `.pdmreader`，扩展名换成 `.sqlite` 以后数据文件是能被 `git add -A` 带进去的；提交前还是 `git status` 看一眼。
- 远程仓库 `github.com/comphca/pdm-reader` 是公开的（2026-12-09 推上去的，用户定的）。内网地址、数据库的服务名和账号名不写进进仓库的文件，代码、测试、界面的占位文字里一律用示例值。这类本机信息记在 `本地说明.md`，它不进仓库。提交以前在要提交的文件里搜一遍 `10\.`、`C##`、`_RO` 这类的字样。

## 开发命令

在项目根目录执行：

```sh
pnpm install
pnpm tauri dev        # 开发模式：弹出窗口，改代码会自动重新编译和刷新
pnpm typecheck        # 界面的类型检查
pnpm build            # 界面打包
cargo test --manifest-path src-tauri/Cargo.toml
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
pnpm tauri build      # 打包

# 要真实数据库或真实 pdm 的验证默认不跑，要加 --ignored
# M0 连库：要真实的只读账号，用环境变量给，写法见 src-tauri/tests/m0_connect.rs 开头
cargo test --manifest-path src-tauri/Cargo.toml --test m0_connect -- --ignored --nocapture
# M1 对账和整体流程：要 pdm 原件和验收数据，位置见 src-tauri/tests/m1_acceptance.rs 开头
cargo test --manifest-path src-tauri/Cargo.toml --test m1_acceptance --test m1_flow -- --ignored --nocapture

# 按“没有连库”的配置检查一遍，也就是 Mac 上的配置（在 Windows 上没法真编 Mac 版，只能这样凑合着看）。
# 用单独的输出目录，不影响平时的编译。改了带 windows 条件的代码以后跑一次
CARGO_TARGET_DIR=src-tauri/target-nodb RUSTFLAGS="--cfg no_db" cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
CARGO_TARGET_DIR=src-tauri/target-nodb RUSTFLAGS="--cfg no_db" cargo test --manifest-path src-tauri/Cargo.toml

# 验证系统钥匙串能用。会真的往钥匙串里写一条测试条目，用完就删
cargo test --manifest-path src-tauri/Cargo.toml --lib 系统钥匙串 -- --ignored

# 出分发包。默认只出绿色版（一个独立的 exe，不用装）；安装包用户指定了才出（2026-11-28 用户定的）
pnpm tauri build --no-bundle      # 绿色版（默认出这个）
pnpm tauri build --bundles nsis   # Windows 安装包（NSIS），只在用户指定时出
```

打包的坑（2026-11-27 都踩过）：

- 这台机器直连 GitHub 时好时坏，打包工具自带 30 秒下载超时，工具包经常下不完。办法：自己用 `curl -C -` 断点续传把工具包下下来，然后本地起一个文件服务，用环境变量 `TAURI_BUNDLER_TOOLS_GITHUB_MIRROR` 把下载源指过去。工具包一共三个：`nsis-3.13.zip`、`nsis_tauri_utils.dll`（版本看打包时它报的地址）、MSI 要的 `wix314-binaries.zip`。`%LOCALAPPDATA%\tauri\NSIS` 里工具下齐一次以后，以后打包不用再碰网络。
- 出 MSI 也要下 WiX（31 MB），没试成，NSIS 安装包够用。
- 发布版下跑测试，`--lib` 和 `--test` 要分成两条命令。放在一条命令里的时候，主程序会链到按测试方式编出来的库上，`link.exe` 报 LNK2019、LNK1120（找不到 `pdm_reader_lib::run`）。分开跑就没事。
- 应用标识不要以 `.app` 结尾（会和 Mac 的应用包扩展名冲突），已经改成了 `com.pdmreader.desktop`。
- 打包产物：绿色版是 `src-tauri/target/release/pdm-reader.exe`（默认只出这个）；安装包在 `src-tauri/target/release/bundle/nsis/`，用户指定了才出。装到别人机器上要 WebView2（Win10/11 一般自带）。
- 出包以前看一眼 `src-tauri\target\release\pdm-reader.exe` 有没有被开着：用户会直接双击它来试，开着的时候 cargo 删不掉旧文件，报“拒绝访问 (os error 5)”。别去关用户开着的程序：等用户关了再出，或者先不出，下次出包时自然跟上（2026-12-09 就是这样）。
- 用户自己也会出包、换包（2026-12-10 就是：自己换了图标、重编、把 exe 换进 `绿色版\`、改了 `说明.txt` 的校验值，还带着没提交的改动）。所以动 `绿色版\` 和根目录的 zip 以前先比一下：里面有实例开着就不动；`说明.txt` 里的校验值和里面的 exe 对得上，说明是用户自己出过包了，别拿手头的 exe 去覆盖。脚本里“有实例开着就停”的判断要真的让整个脚本停下（`exit` 写在子括号里只退出那个子括号，后面的步骤照跑——2026-12-10 就这样在用户开着程序时把根目录的 zip 重打了一遍）。
- 分发包：仓库根目录的 `绿色版\` 就是用户在用的便携目录（exe 名叫 `PDM Reader.exe`，旁边是用户真实的数据文件）。出了新的绿色版只替换里面的 exe 和 `说明.txt`（末尾有 exe 的 SHA256），别的不要动；再重打根目录的 `PDM Reader 绿色版 0.1.0.zip`，它只收 exe、`便携模式.txt`、`说明.txt` 和 `.sqlite`，不带 `settings.json` 和 `logs`。打 zip 用 .NET 的 `ZipFile`（PowerShell），中文文件名才带 UTF-8 标记；本机没有 `zip`、`7z`。这个带数据文件的 zip 是给同事的，只能在内部传。
- 发 GitHub Release（2026-12-10 发过 v0.1.0，仓库是公开的）。这台机器没有 `gh`，用 git 里存的凭据调官方接口：`printf 'protocol=https\nhost=github.com\n\n' | git credential fill` 拿到口令，经标准输入交给 `curl -K -`，别写在命令行里，也别打印出来。步骤：从要打标签的那个提交出发布版 → 打一个只收 exe、`便携模式.txt`、`说明.txt` 的压缩包（**不能带数据文件**，公开的仓库里放不得表结构）→ `git tag -a` 并推标签 → `POST /repos/comphca/pdm-reader/releases` 先建成草稿（带上 `tag_name` 和 `target_commitish`）→ 传附件 → 不登录从公开地址下载回来核对校验值 → 最后 `PATCH {draft: false}` 发布。踩过的坑：附件名只能用英文字母、数字和 `-`、`.`、`_`，中文和空格会被 GitHub 改成 `PDM.Reader.v0.1.0.zip` 这样，起名用 `PDM-Reader-0.1.0-win-x64-portable.zip`；用 `PATCH` 改草稿时每次都带上 `tag_name`，不带的话 GitHub 会把标签名改成 `untagged-…`，发布时还会在远程建出这么一个标签（要改回 `v…`，再 `git push origin :refs/tags/untagged-…` 删掉）；curl 的配置文件里路径不能有中文、不能用反斜杠（用 `cygpath -m`），要上传的文件先复制成英文名；`node -e` 脚本的参数从 `argv[1]` 开始数；带凭据的命令不要丢输出，地址要照着抄。

第一次编译 Rust 要 6 到 9 分钟，之后增量编译大约 20 秒。

耗时上的断言（最大的 pdm 一秒内读完、搜表、扫描清单）只在发布版生效。改了解析和查询以后要加 `--release` 再跑一遍。计时都是跑几遍取最快的一次：这台机器上单次计时抖动很大（同样的活儿有时会慢十几倍，多半是杀毒软件在扫刚写出来的文件），按单次计时会被误伤。2026-11-27 发布版的数字：19 MB 的 pdm 约 0.16 秒读完，扫描 5 个项目约 0.05 到 0.09 秒，搜表 0.03 到 0.1 秒，搜字段 0.07 到 0.19 秒。

在自动化终端里跑 `pnpm tauri dev` 看不到程序自己的日志。要看日志，先把 `pnpm dev` 跑起来，再直接运行 `src-tauri/target/debug/pdm-reader.exe`。

自己动手验证界面时不要用真实的数据目录：设环境变量 `PDMR_DATA_DIR` 指到一个临时目录，数据文件、日志、`settings.json` 就都放在那里。要在自动化终端里操作窗口，运行前再设 `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222`，用 CDP 连 9222 端口去点页面。关窗口要走正常关闭（PowerShell 里对进程调 `CloseMainWindow()`），窗口大小才会存下来；页面里的 `window.close()` 没有权限。用完把临时目录删掉，里面有真实的表结构。

**测试用的程序副本和平时的 exe 共用同一份 WebView2 数据目录**（`%LOCALAPPDATA%\com.pdmreader.desktop\EBWebView`，localStorage 在里面，记着用户拖过的列宽），调试版、发布版、拷到别处的副本都一样。所以跑验证时除了 `PDMR_DATA_DIR`，还要设 `WEBVIEW2_USER_DATA_FOLDER` 指到另一个临时目录，不然测试里一写 localStorage 就把用户的覆盖了。2026-12-09 犯过一次：往里写了测试用的列宽、又清掉了，是从 leveldb 的日志文件（`Default\Local Storage\leveldb\*.log`，没压缩成表以前历史记录都还在）里找回原值写回去的。窗口大小不用真改，CDP 的 `Emulation.setDeviceMetricsOverride` 就能模拟。

要看样子就截图：CDP 的 `Page.captureScreenshot`（`clip` 指定区域，`scale` 放大；输出还会再乘系统的缩放，这台机器是 150%）。悬停、点按用 `Input.dispatchMouseEvent`（先发 `mouseMoved`，再发按下、松开），在页面里直接调函数是改不了 `:hover` 的。界面上的东西放大看一眼再下结论，正常大小的截图看不出小图标歪了、被挤到了别的行。

没有只读账号的时候，用假库把连库同步的整条路走一遍（`src-tauri/src/fakedb.rs`，只在调试版里有）。在临时数据目录的 `settings.json` 里放一个类型是 `fake` 的数据源：

```json
{ "sources": [ { "id": "src-fake", "name": "假库（调试）", "kind": "fake", "host": "local", "port": 1, "service": "FAKE", "schema": "", "user": "FAKE" } ] }
```

点“连接”会列出一批范围：`FAST` 四张表，很快；`SLOW` 两百张表，读得慢，好点“取消”，并且这一次会把 `TUSER.C_NAME` 改长，用来出“变更”的角标；`ONE` 只有一张表，用来试安全阀；`EMPTY` 一张表都没有；另有 `DUMMY01` 到 `DUMMY14` 十四个没有表的用户，凑够数量好让筛选框出现。假库不要密码。

系统的拖放没法在自动化终端里模拟。“打开项目”的弹窗开着时，开发模式下页面里有 `window.__pdmrOpenFiles(["文件的路径"])`，调它就等于把文件拖了进去（正式打包的程序里没有这个函数）。

## 代码结构

| 位置 | 放什么 |
|---|---|
| `src-tauri/src/cmds/` | 给界面调用的 Tauri 命令，按项目、表、备注、数据源、清理、导出分文件。只解析参数、调用后端模块、把结果转成 JSON，业务逻辑不放这里。`sync.rs` 是连库的四个命令（连接、数表数、开始同步、取消），只在带连库的配置里有 |
| `src-tauri/src/pdm/` | pdm 解析。`mod.rs` 是对外的结构和清洗规则，`xml.rs` 是流式读 XML |
| `src-tauri/src/dictionary.rs` | 从库里读到的数据字典的统一结构，还有读的步骤和读的时候会出的错。`db` 读成它，`sync` 比对和写入它。不挑平台 |
| `src-tauri/src/storage/` | 数据文件。`schema.rs` 建表和视图（pdm 层、结构层、备注层，加上记角标的 `sync_marks`），`project.rs` 新建（读 pdm 的，或者 `create_empty` 不读 pdm 的）、扫描、读写项目，`query.rs` 表清单和详情，`search.rs` 搜表和搜字段，`settings.rs` 读写 `settings.json` 和数据源的检查，`backup.rs` 写入前备份，`cleanup.rs` 清理“库中不存在”，`import.rs` 导入同事的数据文件（先看会怎么处理，再新增或者合并） |
| `src-tauri/src/db/` | 连库读数据字典，Oracle 和 MySQL 各一个文件。只在 Windows 上编译。Oracle 的“列用户”和“数表数”是分开的两个函数，原因见下面“连过的真库” |
| `src-tauri/src/sync/` | 连库同步。`mod.rs` 是从读到写的全过程（读的时候可以取消、安全阀、备份、整层替换、汇总），`compare.rs` 是比对项，`tests.rs` 是不连库的测试 |
| `src-tauri/src/secrets.rs` | 数据库密码存取系统钥匙串。测试里用内存里的那份 |
| `src-tauri/src/fakedb.rs` | 开发用的假库，只在调试版、带连库的配置里有 |
| `src-tauri/src/export/` | 导出 HTML 和 Excel |
| `src-tauri/src/logging.rs` | 日志：数据目录下的 `logs\app.log`，按天换文件 |
| `src-tauri/tests/` | 要连真实数据库、读真实 pdm 的验证，默认不跑。`m0_connect` 连库，`m1_acceptance` 对账，`m1_flow` 整体流程 |
| `src/` | 界面，TypeScript + Vite，不引入大型框架。`main.ts` 是启动和事件，`controller.ts` 是换范围、搜索、选中这些动作，`project.ts` 是“打开项目”和导入合并页，`sync.ts` 是连库同步弹窗，`purge.ts` 是清理“库中不存在”，其余每个文件对应界面的一块 |

约定：

- 界面照原型做，把 `app.js` 的结构和交互移植成 TypeScript，不另起一套设计。
- 界面和后端之间传的字段名都是驼峰（`nameZh`、`projectId`）。Rust 这边靠 serde 的 rename 转换，命令里不要手拼 JSON。
- 数据库密码用 `keyring` 存系统钥匙串，不写进数据文件和 `settings.json`。
- 连库这部分（`db`、`cmds/sync.rs`、`fakedb`）都放在 `all(windows, not(no_db))` 条件后面。只在它们里面用到的函数，要加 `#[cfg_attr(not(all(windows, not(no_db))), allow(dead_code))]`，不然按“没有连库”的配置检查时会报没人用。
- 从数据字典里读出来的列，一律按“可能为空”读（`Option`）。真库上一个用户下 3841 个字段有 1461 个没有注释，`COMMENTS` 就是空的，按“一定有值”读会直接崩。
- 后端返回的设置里，没有数据源、没勾比对项时是不输出 `sources`、`compare` 这两项的。界面上统一通过 `api.getSettings()` 拿设置，它会补成空数组。
- 后台干很久的活（连库同步）用事件把进度和结果报给界面（`sync-progress`、`sync-finished`）。程序启动时只听一次（`sync.ts` 的 `syncEvents`），弹窗开着就交给弹窗显示。
- 界面上“是不是当前这个项目”按项目 ID 比，不比是不是同一个对象。项目清单每读一次，`D.projects` 里就都是新对象，范围里记着的那个由 `controller.ts` 的 `refreshScopeProject` 换成新的。
- 弹窗里的事做完要交回结果时（比如导入合并），先把结果交出去再关弹窗。`closeModal` 会让“关掉就当取消”的收尾先跑，反过来的话外面拿到的是“取消了”。
- 只在开发模式下留给自动化测试的口子用 `import.meta.env.DEV` 包着（Vite 打正式包时会把它去掉），别让它进正式包。
- AppState 里的项目清单有缓存（`cmds/mod.rs`），按数据文件的修改时间判断要不要重扫：搜索、选中这些命令打字时一秒来好几次，每次都把所有数据文件打开数一遍就卡了。文件被改过（同步、备注、往目录里拷文件）mtime 会变，自动重扫，所以别的命令不用记得清缓存。新加读写数据文件的命令也不用管它。
- 界面上拖动（列宽把手、三栏分隔条）别一个 pointermove 重排一次：宽高先记下来，`requestAnimationFrame` 一帧画一次（`util.ts` 的 `resizableColumns`、`main.ts` 的分隔条）。
- 键盘有两层：清单上的上下键换表；详情字段表格里点选一个字段（`S.fieldSelKey`）后上下键走字段层（`detail.ts` 的 `moveFieldSelection`，只在内“现在看得见”的字段里移动，到头就停），Esc 回表层，PgUp/PgDn 直接换上一张/下一张表。换表会清掉 `fieldSelKey`（`controller.ts` 的 `selectRow`）。
- “筛选本表字段”是跟着表走的临时视图：换一张表（含换项目）就清空筛选词，新表先显示全部字段（2026-11-29 用户提的，讨论后定的）。重复点同一张表不清。之前只清字段层的选中、不清筛选，切表后“看起来像没字段”，字段层的键盘导航也被收窄。表间对比同名字段用顶部的“搜字段”，它跨表且浏览结果时自然保留。
- 用户说界面“有时候卡卡的”（2026-11-28）。上面两条就是查出来改的。注意 `pnpm tauri dev` 的调试版天生比打包的发布版慢不少（后端约慢一个数量级），别拿调试版的手感当发布版的手感。
- 用户说“打开软件有点慢”（2026-11-28）。量出来（发布版、便携目录）：进程启动→WebView 就绪 1.7~2.5 秒（WebView2 环境初始化，这台机器的杀毒软件每次还要扫一遍 exe，室外因素），页面加载 0.2 秒，启动链路 0.7~0.9 秒。做的：窗口在配置里默认藏着，第一屏就绪后前端调 `show`/`setFocus` 亮出来（`main.ts` 的 boot，权限在 capabilities 里加了 `core:window:allow-show`、`core:window:allow-set-focus`），Rust 侧 5 秒兜底（`lib.rs`），用户不再盯着白窗等；启动要的数据合成一个命令 `boot_data` 一次给齐（`cmds/projects.rs`）。实验过：窗口可见与否不影响启动链路的耗时，隐藏节流不是因素；启动链路剩下的属于 WebView2 页面初始化的固定开销，没再压。打点在 boot 的 finally 里（`window.__bootDoneAt`），量启动用 `performance` 读它。
- 表头可以拖列宽（清单、搜字段结果、详情的字段表格）。拖过的宽度记在 localStorage 的 `pdmr-colw` 里，键是“前缀:列名”（列名在表头格的 data-col 上），所以列多了少了也不会错位。表头每次渲染都会重建，渲染完要重新调 `util.ts` 的 `resizableColumns` 挂把手。
- 用户报告拖列宽松手后高亮不消失、鼠标一动列还跟着跑（2026-11-29）。原因：收尾只挂在 `pointerup` 上，拖出窗口或被系统打断时浏览器发的是 `pointercancel`，没处理就永远收不了尾。修的：pointerdown 时 `setPointerCapture` 把指针抓到把手上（拖出窗口事件也不丢），收尾统一挂在 `pointerup`、`pointercancel`、`window.blur` 三个事件上（`util.ts` 的 `resizableColumns`、`main.ts` 的分隔条同样处理）。验证用合成事件发 `pointercancel`，确认高亮消失、列宽不再跟鼠标。注意：给验证脚本用的合成 `PointerEvent` 没有活跃的 pointerId，`setPointerCapture` 会失败进 catch，测试要走窗口级的监听。
- 用户说项目列表里的删除按钮不好看（2026-12-09）。原因：项目节点是两行（名称和表数 / 连库情况，换行排的），垃圾桶排在第二行后面，被挤到第三行的左下角，悬停时节点还长高，下面的项目跟着跳。当初验证只点了“能删”，没放大看样子。修的：按钮用绝对定位钉在第一行右端、表数的位置上，悬停时表数淡出、垃圾桶淡入，别的一律不动（`styles.css` 的 `.tnode .del`）。比过另外两种，都跳：放第二行右端（那行的文字悬停时多截一截，省略号跳）、表数左移给垃圾桶让位（表数一悬停就跳，和下面的表数对不齐）。代价是悬停的那一下看不到表数。往这种多行的节点上加东西，先想清楚它落在哪一行；验证时量悬停前后节点的高度。
- 用户说移动边框的时候字穿到另外一个模块了（2026-12-09）。截图是清单表头的“中文名 / 字段 / 模块”画在详情栏的标题上。原因：清单的表头和行是两个元素，行那层有滚动、会裁剪，表头不会；列宽加起来比栏宽时（拖过列宽、栏被拖窄、正在拖某一列的分隔线），表头原样画到右边的详情栏上。顺带查出同一类的问题还有两个：详情的字段表格横向滚动时表头不跟着走，滚过以后列对不上；行那边有竖滚动条时，表头和行的弹性列各排各算，列边界差十几像素。修的（`util.ts` 的 `resizableColumns`、`fitWidths`，`styles.css` 的 `.list-pane`、`.cols`）：清单的列一律收在栏里，放不下就按比例收窄、每列至少留 24px，栏变宽再恢复（`ResizeObserver` 在排版以后、绘制以前重算，栏里不出横向滚动条）；栏本身加 `overflow: hidden` 兜底；拖某一列时它跟手，能一直拖到别的列各剩 24px（栏里放不下时显示的宽度和要记住的宽度不是一回事，换算靠对半找，见 `remember`）；表头跟着行横向滚动（`.cols` 开 `overflow-x: hidden`，纵向必须写明 `clip`，不然表头格比内容区高 1px，右边会多出一条竖滚动条）；行有竖滚动条时表头右边补上同样的宽度（`--sb`）。详情的字段表格不收进栏里（它本来就横向滚动），只让表头跟着走。验证时量三样：表头最后一格的右边不超出栏、行的 `scrollWidth` 等于 `clientWidth`、表头和行逐列宽度相同。自动化点把手时要往里挪 2px：把手有 10px 宽，表头格自己裁掉了伸出去的一半，点得到的是靠里的 5px。
- 界面文字、注释、提交说明都用中文。注释写“为什么这么做”，不重复代码本身。
- 做完一步要实际跑一遍再报告结果，没跑的要说没跑。每个里程碑的验收标准见设计方案第 9 节。

## 进度

按设计方案的里程碑走。

| 阶段 | 状态 |
|---|---|
| 骨架 | 2026-11-26 完成。Tauri 2 工程能编译、能运行，界面能调到 Rust。设计方案里用到的依赖都已加进 `Cargo.toml` 并编译通过。模块目录已建好，除 `cmds::app_info` 外还是空的 |
| M0 连库验证 | Oracle 部分完成（2026-11-27），MySQL 还差账号。Oracle 19c 企业版 19.3：`oracledb` 驱动在 Windows 上能连、能登录，四条查询和默认值那一列（LONG 类型）都读得出来。耗时：登录 0.3 秒；列出 450 个用户 0.2 秒；读一个用户的字典（191 张表、3793 个字段）第一遍 6.4 秒、第二遍 4 秒；读到一半取消 8 毫秒就返回。真库上查出并修了一个问题：没有注释的字段 `COMMENTS` 是空的，读库的代码没按可能为空读，一读就崩。还差用 MySQL 的只读账号跑一遍，入口是 `src-tauri/tests/m0_connect.rs` 的 `m0_mysql` |
| M1 读 pdm | 2026-11-26 完成，只在 Windows 上跑过，Mac 要等 M3 打包。新建项目时流式读 pdm，按 XML 声明里的编码读（为此加了 `encoding_rs`）。数据文件、项目列表、表清单、搜表和搜字段、详情、手工备注、建表语句、导出 HTML 和 Excel 都能用，界面照原型移植。验收通过：旧库导入过的 5 个 pdm（1706 张表、41672 个字段）逐表逐字段对账，对不上的只有设计方案里点名的那些（附录 A 的 5 条手工备注、4 个 pdm 里有注释而旧库没有的字段、一个字段名里带换行的字段、类型写成三行的 `VC_FUNDCODE`）；其余 11 个 pdm 的表数、字段数和附录 B 一致，二进制的有明确提示。发布版 19 MB 的 pdm 约 0.15 秒读完。还没做：附录 A 的 5 条备注要在新工具里手工录一遍；“连库同步”在 M2 做，导入 `.pdmreader` 在 M3 做 |
| M2 连库 | 2026-11-27 完成，连过真实的 Oracle 19c：UPS 项目就是直接从库里建出来的（191 张表、3793 个字段，从点“开始同步”到做完 10.6 秒）。MySQL 还没连过真库。做了：连库同步弹窗（选数据源和项目 → 点“连接”列出用户、勾选 → 点“开始同步”，进度一步一步显示，随时能取消）；弹窗里能选“新建项目”，不读 pdm，表结构直接从库里来（设计方案里没有这条，是按用户的要求加的）；大的库用户多，能按名字筛选，登录账号自己的用户排最前并默认勾上，表数另外在后台数、不挡着勾选；比对项只开了“字段长度”，其余五项预留；安全阀（表数不到上次的 80% 就中止）；每次写入前备份，每个项目最多留 5 份；清单上的“新增”“变更”角标；“库中不存在”的开关和清理（表级、字段级）；密码存系统钥匙串（这台机器上实测能存、取、删；界面上填的密码连上后才存，之后同步不用再填，删数据源时一起删，都在真实的程序里走过）。设计方案第 9 节要的三条（重复同步结果稳定、取消后数据文件没有变化、表数骤降时会中止）在不连库的单元测试里过了，也在真实的程序里用假库走通了，包括关掉弹窗等于取消、连不上时的报错。设计方案没写细、先按默认做的几处：同步范围里几个用户下有同名表时只留一张（和 pdm 里名字一模一样的那张优先，其余跳过并在结果页提示）；列同步范围靠用户点“连接”才连库；整个读取过程超过 10 分钟算超时，单次查询 5 分钟；新建和修改数据源都是连上了才保存 |
| M3 协作 | 进行中（2026-11-27）。导入同事的数据文件做完了：“打开项目”里拖进 `.pdmreader`，按项目 ID 认，本机没有就新增一个；有的话先告诉用户表结构采用哪一边（上次同步时间新的那份），再列出手工备注怎么处理：对方写了本机没写的自动填入，本机写了的不会被空值覆盖，两边都写且内容一样的不动，两边都写但不一样的逐条选（可以“全部保留我的”或“全部用他的”）。合并前备份本机的数据文件，同事的文件只读不改。设计方案第 9 节要的三条在不连库的单元测试里过了（`storage/import.rs`），也在真实的程序里走过：新增、有冲突的合并、表结构两个方向的采用、取消、选错文件。先按默认做的几处：两边都没连过库或同步时间一样时保留本机的；本机绑的数据源保留，同步时间、范围、库的种类跟着结构走；新增的项目名字跟拷进去的文件名走，重名加序号；一次只导一个数据文件；选了本机数据目录里自己的文件会提示不用导入。**没做：Mac 打包。** 这台机器是 Windows，打不了，要到 Mac 上 `pnpm install` 再 `pnpm tauri build`。能先做的做了：按“没有连库”的配置（也就是 Mac 的配置）静态检查和测试都通过。到了 Mac 上要看的：窗口能起来、“连库同步”按钮不出现、数据目录在“文稿”下、密码存得进钥匙串、导入数据文件能合并 |

完成一个阶段后，更新上面的表。

## 连过的真库

2026-11-27 用户给过一个 Oracle 的库，用它把 M0 的 Oracle 部分和 M2 验证了，建了 UPS 项目。地址、账号和那次摸出来的情况（库有多大、数表数要多久、真实的数据目录里有什么）记在 `本地说明.md` 里。那个文件不进仓库：仓库是公开的，内网地址、服务名和账号名不放上去。

不管换没换账号都要守的：

- **那个账号不是只读的**，带着能删表、删用户的权限。它是用户自己给的，那次只跑了数据字典上的 `SELECT`。以后再用它之前先问用户，并建议换一个只有 `CREATE SESSION` 和 `SELECT_CATALOG_ROLE` 的账号。
- 账号和密码不写进仓库里的任何文件。跑 M0 的验证时用环境变量传，写法见 `m0_connect.rs` 开头（那里写的是示例值，真实的值在 `本地说明.md` 里）。
- 拿真实数据目录试东西以前先看一眼里面有什么。

## 这台机器的环境

2026-11-26 确认过：

- Rust stable 1.98（x86_64-pc-windows-msvc）、Node 24、pnpm 10、git、WebView2 都已安装。
- npm 走公司内部的 Artifactory，cargo 走 rsproxy 镜像，都能正常下载。
- GitHub 能不能连，看代理软件当时在哪种模式，两种都碰到过：系统代理模式（`127.0.0.1:7890` 在听）时直连不通，git 要加 `-c http.proxy=http://127.0.0.1:7890`；TUN 模式（7890 没在听）时直连能通但时好时坏，这时写了代理反而连不上（`Failed to connect to 127.0.0.1`）。所以 git 的配置里不设代理（2026-12-09 设过 `remote.origin.proxy`，第二天就把推送卡死了，已撤掉），连不上时先看 7890 在不在听，再决定加不加 `-c http.proxy`。凭据在 Git Credential Manager 里（登录名 comphca），推送和调接口都不用另外登录。打包工具的下载超时见上面“打包的坑”。
- C++ 编译工具是 VS 2017 的生成工具，Windows SDK 是 10.0.17763。实测够用：Tauri 2 以及 SQLite、Oracle 驱动、MySQL 驱动都能编译，不需要装新版。
- `rustfmt` 和 `clippy` 组件 2026-11-26 装上了，`cargo fmt` 和 `cargo clippy` 可以直接用。
- `oracledb` 是测试版（26.0.0-beta.6），版本已经固定在 `Cargo.lock` 里，不要主动升级。
