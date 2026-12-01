# PLUGIN_EXCISION — 插件子系统整块切除（卡 0）

执行基线：HEAD `8735b0e`（卡 01 已并入，吞并条款生效：UI_OVERRIDE_REMOVAL.md 等成果随切）。本卡把仓库切成"没有插件系统的 C-Chat"。

## 1 指纹输出

```
$ cd /home/z/my-project/c-chat && git log --oneline -1
8735b0e fdc061e8-9e46-4df6-ad48-6cf3559cda93

$ wc -l src-tauri/src/plugins/manifest.rs src-tauri/src/plugins/bridge.rs src-tauri/src/extensions/manifest.rs
   960 src-tauri/src/plugins/manifest.rs
  1157 src-tauri/src/plugins/bridge.rs
   550 src-tauri/src/extensions/manifest.rs
  2667 total

$ test -d docs/plugin-dev && echo True
True
$ test -d plugins/cc-game-demo && echo True
True

$ git status --short
（无输出——工作区干净）
```

六项全过，进入测绘（测绘提交：`12683dc docs(excision): survey — file inventory + reference table (card 0, pre-cut)`）。

## 2 文件清单（已删）

**后端 Rust（10 081 行）：** `src-tauri/src/plugins/`（8 文件 7511 行）、`src-tauri/src/extensions/`（4 文件 1498 行）、`src-tauri/tests/hyper_vuln_corpus.rs`（714 行，被测行为=hyper 清单校验，已不存在）、`src-tauri/tests/vuln/hyper/`（87 文件语料目录）、`src-tauri/tests/fixtures/cc.sample.echo.wasm`（插件测试夹具）。

**前端 TS（2 908 行）：** `PluginsSettings.tsx`（992）、`ExtInstallFlow.tsx`（462）、`CriticalConfirmModal.tsx`（195）、`PermissionRequestModal.tsx`（264）、`src/permissions/`（6 文件 546 行）、`src/extensions/manifest.ts`（269）、`src/ui/`（4 文件 237 行——Slot 注册表；默认组件 JSX 已先内联回 Main/ChatWindow 原位）。

**文档与样例：** `docs/plugin-dev/`（12 文件 977 行）、`docs/UI_OVERRIDE_REMOVAL.md`（112，吞并条款）、`docs/MANIFEST_DIFF.md`（279，吞并条款）、`plugins/cc-game-demo|cc-sample-echo|cc-sample-neon`（23 文件）、`/home/z/my-project/vuln-lab/`（整删：gen_corpus/corpus 均仅经 `#[path]` 引入 hyper 清单链，**无"其余"可保留**）。

**保留不动（卡内点名）：** `docs/CONFIG_PORTABILITY.md`、`docs/REPRODUCIBLE_BUILD.md`、搜索 FTS5 设计文档、migrations 007/008/009 建表语句、`tauri.conf.json`（CSP=null 原样）、`.ccdata/.ccconfig` 格式、`src-tauri/wit/plugin.wit`（卡内未列，另记见第 6 节）。

## 3 引用点表（逐行处理方式，已执行）

**后端——非删除文件：**

| 引用点 | 处理方式 |
|---|---|
| `main.rs:10-13,20` `mod extensions/plugins` | 删声明；新增 `mod permissions` |
| `main.rs:56` HYPER 注释、`:618` `bridge_json_response`、`:648-655` `--cc-ext-host` 分派、`:680-687` safe_mode 台账、`:711` mgr_for_plugins、`:736-768` ccext URI scheme 整块、`:745-752` set_home_url、`:784-800` 全局快捷键注册、`:786-829` AccountCore/init_global/load_startup_plugins、`:927-933` 启动事务注释、`:950,953` session_end_clean、托盘 panic/safe 两项（原 1104-1166） | 全部删除（托盘保留 show/quit，图标/tooltip 不变） |
| `main.rs` invoke_handler 24 个 `plugins::*` command | 摘除；改注册 `commands::slash::list_commands` / `commands::slash::execute_command`（原生 /clear /ping /help 是核心 UX，迁移至新模块 `commands/slash.rs`，注册名不变） |
| `main.rs:32` `use tracing::{error, info, warn}` | 去掉已无使用的 `warn` |
| `main.rs:50-54` AppState 管道注释 | 措辞调整（去 HYPER 措辞，字段不动） |
| `config_portability.rs:54` | 改引用 `crate::permissions::{effective_tier, risk_of, PermissionState, HOST_VERSION}`（决策树） |
| `config_portability.rs:1426` `emit_registry_changed()` 调用 | 删调用（注释注明，前端监听同步删） |
| `config_portability.rs` collect_plugins / validate_plugin_entry 的 `Manifest::parse` 交叉校验 | 改为表列读取 / 结构校验（详见第 4 节，`.ccconfig` 不失效） |
| `network/mod.rs:2043-2084` ephemeral 插件帧分支 + publish + push_plugin_message、`:2349-2358` 群路径 publish | 删插件分支调用行；存库/回执/通知逻辑一行未动 |
| `search/mod.rs` PluginHit/search_plugins/plugins 字段/PLUGIN_LIMIT/json_string_values + `plugin_search_*` 测试 | 删（测试注明"被测行为已不存在"；GlobalSearchResults 结构同步瘦身） |
| `commands/mod.rs:229` global_search 注释、`commands/mod.rs` 新增 `pub mod slash` | 措辞调整 / 模块挂载 |
| `db/mod.rs:145` 007/008/009 注册 + SQL | **保留**（建表语句保留，旧库兼容）；`:331` 注释去 `.ccplugin/.ccext` 字样 |
| `messaging/mod.rs` | **零改动**（逻辑一行不动；`send_plugin_message`/`send_plugin_frame` 成为无调用 pub fn，见第 6 节） |
| `events.rs` | **零改动**（本无插件事件常量；插件事件名随目录消亡） |

**前端——非删除文件：**

| 引用点 | 处理方式 |
|---|---|
| `src/main.tsx` registerDefaultSlots | 删（shell 挂载保留） |
| `Main.tsx:69` `<Slot window.titlebar.center>` | 内联还原 `<GlobalSearchBar />`；删 PermissionRequestModal 挂载 |
| `ChatWindow.tsx:454` message.actions.extra | 内联还原 ⧉/ℹ 按钮 JSX（verbatim） |
| `ChatWindow.tsx:1360` chat.toolbar.extra | 内联还原 ☑/🔔/👥 按钮 JSX（verbatim） |
| `ChatWindow.tsx:976-982` plugin_not_running/plugin_busy 分支、`718-722` 🧩 图标分支 | 删（仅插件路由会产生） |
| `SettingsModal.tsx` | 删 plugins section/nav/PermissionCenter import（唯一差异=设置无插件页） |
| `GlobalSearchBar.tsx` | 删 plugins facet + `openSettings('plugins')` |
| `DirectiveRenderer.tsx` | 保留卡片渲染（原生 card + 线上旧对端仍可发 plugin: 内容类型）；删 `plugin_ui_action` 调用与按钮渲染 |
| `api.ts` | 删 ~20 个插件/ext 封装与 ~15 个类型、EVENTS 两键、riskOf/ALL_PERMISSIONS 镜像、GlobalSearchResults.plugins；保留 SlashCommand/CommandOutcome 与 .ccconfig 全套类型 |
| `appStore.ts` | settingsSection 收窄为无参 openSettings；`plugin:` 通知分支保留（线上可达） |
| `DragRestoreOverlay.tsx:43` 注释 | 去 `.ccplugin` 字样 |
| `ConfigPortability.tsx:166` 注释 | 措辞调整（.ccconfig 的 plugins 区行为保留，见第 4 节） |
| `i18n/*` | `plugins` 节留 badge/notificationText/squadInvite（DirectiveRenderer/通知在用），其余 45 键删；`hyperPerm` 38 键删；`command.plugin/pluginBusy/pluginNotRunning`、`search.typePlugin` 删 |
| `tauri.conf.json`、`capabilities/` | **零改动**（CSP=null 原样） |

## 4 迁移记录

**permissions 抽了什么** — 新模块 `src-tauri/src/permissions/mod.rs`（128 行，含 3 个单测），自被删的 `plugins/manifest.rs` 逐字抽出：
- `PermissionState`（allow/ask/deny 三态 + as_str/parse）
- `RiskLevel` 四级枚举 + `risk_of(perm)` 静态分级（unknown→critical，fail closed）
- `effective_tier(raw)`（0→1 归一化）+ `TIER_SANDBOX`
- `HOST_VERSION`（`env!(CARGO_PKG_VERSION)`，plugin_grants.host_version 写入用）
- 未迁移 `Manifest` schema / `is_critical`（前者属插件清单本体已删，后者无库内消费者）。

**ccconfig 怎么改（`.ccconfig` 不失效）：**
- export 侧 `collect_plugins`：改为直接读 `plugins` 表列（`SELECT id, version, manifest_json, state, tier, ext_kind`）——旧安装器写入的行与旧 `serde_json::from_str::<Manifest>` 路径产出逐字段等价（tier 列=manifest.tier、ext_kind 列=is_privileged 推导），manifest_json 仍逐字携带；
- import 侧 `validate_plugin_entry`：manifest 深校验（D4 版本/tier/授权声明交叉核对）降为结构校验（id/版本长度、tier∈{1,4}、ext_kind∈{plugin,extension}、manifest_json 为合法 JSON、grants 三态合法）——schema 校验器随插件子系统消失，被删测试断言以"被测行为已不存在"注记并重写为结构校验负例；
- `apply_plan`/`build_summary`/preview-conflicts/L4-reauth/import_state_for 全部原样保留——旧机导出的含插件 `.ccconfig` 在新机上仍可完整导入（插件行落入保留的惰性表，无运行时加载它们）；
- `emit_registry_changed()` 调用删除（插件卡片 UI 已不存在）；
- `.ccconfig` 文件格式（ZIP 白名单、manifest.json schema、CCCFG 加密封套、三节 payload 结构）**零改动**。

**其余迁移：**
- `commands/slash.rs`（新，249 行）：SlashCommand/CommandOutcome 结构原样（wire 兼容，plugin 字段恒为 None/"native"），`native_commands`/`execute_native`/`native_card_text`/`insert_native_card`/`desc_of` 逐字迁出；`list_slash_commands` 与 `execute_slash_command` 删去插件路由半边，仅剩 /clear /ping /help；两个 tauri command 名不变；
- migration 007/008/009：建表语句与注册保留（旧库兼容），`load_startup_plugins`/`load_startup_extensions` 启动加载调用删除；
- invoke_handler：摘除 24 个插件 command，`list_commands`/`execute_command` 以 `commands::slash::` 深路径注册（tauri generate_handler 对 re-export 不可靠，直接走定义位路径）；
- 前端 24 项封装+监听同步删，`Slot` 三处调用点以默认组件 JSX verbatim 回填（DOM 与删除前逐字节等价——注册表本就渲染 fragment 无包裹）。

## 5 验收输出

```
$ npm run build
> c-chat@0.9.0 build
> tsc && vite build

vite v5.4.21 building for production...
✓ 112 modules transformed.
rendering chunks...
computing gzip for...
dist/index.html                   0.39 kB │ gzip:   0.27 kB
dist/assets/index-10MhTaYk.css   40.99 kB │ gzip:   7.84 kB
dist/assets/index-DCslPRpH.js   390.25 kB │ gzip: 120.38 kB
✓ built in 2.12s
```
（tsc 零类型错误 + vite 构建成功。）

```
$ cargo test --config %TEMP%\cchat-cargo-mirror.toml
未执行——原因：本执行环境为 Linux 沙箱，无 rustc/cargo 工具链（`cargo: command not found`）；
卡内命令按 Windows PowerShell + %TEMP% 镜像配置撰写，本环境不可复现。Rust 侧已做逐文件静态核对
（引用清零、括号配对、`generate_handler` 注册路径核对），但**编译与测试未经机器验证**——见第 6 节。
```

```
$ rg -n "crate::plugins|crate::extensions" src-tauri/src     # 期望 0
（无输出，rg 退出码 1 = 零匹配）✓

$ rg -n "ccplugin|ccext" src src-tauri/src                     # 期望 0
（无输出，rg 退出码 1 = 零匹配）✓

$ test -d src-tauri/src/plugins ; echo $?
1        （目录不存在，test 非零返回）✓
$ test -d src/extensions ; echo $?
1        （目录不存在，test 非零返回）✓
```

```
$ git diff --stat（对照基线 8735b0e → 提交 652d422 的合计）
 181 files changed, 759 insertions(+), 24880 deletions(-)
（含新增文件 src-tauri/src/permissions/mod.rs、src-tauri/src/commands/slash.rs；
工作区收尾后 git status --short 为空。）
```

## 6 遗留项

1. **cargo test 未验证**（最大项）：Linux 沙箱无 Rust 工具链，全部 Rust 改动只有静态核对。需在 Windows 目标机跑 `cargo test --config %TEMP%\cchat-cargo-mirror.toml` 与 `cargo build` 后本卡才算闭环。
2. **messaging 的两个无调用函数**：`send_plugin_message`/`send_plugin_frame` 依"messaging 逻辑一行不动"保留，现为 dead code（bin 目标会产生 dead_code 警告，不报错）；wire 上旧对端仍可发 plugin: 内容类型，函数未删不算纯死码。是否回收待下一卡定夺。
3. **卡内未列的插件周边，按规则 1 另记不动**：`src-tauri/wit/plugin.wit`（契约文件）、`examples/hello/`（教学插件 crate）、`scripts/build-game-ext.sh`/`build-sample-ext.sh`（引用已删的 plugins/cc-*，现为断链脚本）、README.md/SECURITY.md/RELEASE_NOTES.md/PLUGIN_DEV_RECON.md 中指向已删 docs/plugin-dev 与样例的链接、Cargo.toml 的 wasmtime 依赖（规则 5 不改依赖）。
4. **`.ccconfig` 语义残留**：portability 文案 `restartDetail` 仍提"plugin runtime load on the next launch"（运行时已不存在，纯文案陈旧，不影响行为）；import 侧插件行深校验降级（第 4 节）。
5. **DirectiveRenderer 按钮行**：`button` 行不再渲染（动作路径已删）；旧库中带按钮的历史卡片将只显示文本行。native 卡片从不含按钮，无核心 UX 受损。
6. **托盘/快捷键瘦身**：全局快捷键 Ctrl+Alt+Shift+Esc 注册与托盘紧急项随反砖设施删除（对应能力本就无 capabilities 条目）；`tauri.conf.json` CSP 与 capabilities 零改动。

## 自审

**我可能漏了 (≤5)：**
1. cargo 不可跑——Rust 侧未经机器验证的所有风险都归此项（尤其 `generate_handler!` 对 `commands::slash::` 深路径的接受度、config_portability 六元组 SELECT 的类型推断）。
2. DirectiveRenderer 的 squad-invite 卡片仍保留渲染（旧对端发来的战术卡可显示），其按钮 CTA 移除后"接受邀请"类卡片不可交互——若线上语义受损超出预期，待补。
3. `.ccconfig` 导入 L4 行仍写 `fault_note=disabled+重授权` 提示，但该提示文案链（`plugins.status.*`）已随 plugins i18n 节删除——后端写入的 fault_note 是裸字符串非 i18n 键，无渲染缺口，但前端预览摘要里的 note 显示的是后端英文串。
4. events.rs 我未逐行复核是否存在注释级插件提法（grep 判据未命中即放行）。
5. dist/ 产物由构建再生（gitignore 内），未与删除前产物做逐字节对比验证 DOM 等价性声明。

**我没验证的 (≤3)：**
1. `cargo build`/`cargo test`（无工具链，见第 6 节第 1 条）。
2. 运行时行为（登录/加好友/收发消息/文件传输/备份导入导出）——未起应用冒烟。
3. `tauri.conf.json` 的 app 配置（如 `app > security` 之外的段）是否隐含引用 ccext scheme——只检查了 CSP=null，未全文审。

**范围外改动：无**（package-lock.json 曾被 npm install 写入 engines 字段，已 `git checkout --` 还原；node_modules/dist 为 gitignore 内的构建产物）。
