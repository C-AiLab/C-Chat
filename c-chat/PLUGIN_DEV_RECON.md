# PLUGIN_DEV_RECON.md — 插件系统侦察报告（C0）

- 日期：2026-11-19 · 基于 `c-chat` @ `8066d56` 全量源码阅读（src-tauri/src/plugins|extensions 约 1.1 万行 + 三个示例包 + 构建脚本 + 既有文档 + 86 案例对抗语料）
- 用途：`docs/plugin-dev/`（C1）编写底稿与事实基准；本报告本身放仓库根，供确认。

---

## A. 等级矩阵与一个必须先澄清的事实

> **澄清：代码中不存在 L1/L2/L3 三档差异。** `plugin.json` 的 `tier` 只接受 **1 或 4**（`manifest.rs:422-424`，注释 `:207-210` 写"1..=3 informational"与校验代码矛盾）。"L1-L3"是文档口径；实际是**沙箱（tier1）与特权（tier4）两档**。C1 文档必须给出权威澄清，否则新开发者会去找不存在的 L2/L3。

| 档 | 载体 | 能力 | 权限面 | 隔离边界 | 适用 |
|---|---|---|---|---|---|
| tier1 沙箱插件 | `.ccplugin` zip → `main.wasm`（wasmtime 50 Component Model，**无 WASI**） | 收 `message:new`、发插件卡片、配额 KV、注册斜杠命令 | 9 权限词表；critical 3 项不可声明；`access:network` 直接拒 | fuel 5M/调用 + epoch≈1s + 专用线程 + 独立 storage.db；3 连 trap 隔离 | 消息机器人/卡片回显 |
| tier4 特权扩展 | `.ccext` zip（dist/ 前端 + 原生库 + 可选 wasm） | tier1 全部 + critical 3 项（UI 接管/原生库/native:fs）+ 接管态 10 个桥 op | 同词表 + critical；critical→Allow 需账户密码票据 | 原生库只进 `--cc-ext-host` 子进程；UI 接管有三重逃生通道；SHA-256 指纹防篡改 | 主题替换/联机游戏 |
| Hyper（v1.0 预埋） | 包内可选 `hyper.json`（schema 独立） | **今天无独立执行体**：现为 tier 启用/安装校验门 + 接管桥权限白名单 + v1.0 外部扩展 manifest 雏形（shell/pipelines/ui_slots 声明字段无消费者） | 6 权限词表（含 `read/write:friends`）；`cchat.*` id 保留；未知字段 parse 即拒 | `ManifestGatedApi` 每方法查白名单 fail-closed | 桥权限清单 + 未来扩展 |

## B. tier1 沙箱插件

### B1 plugin.json 字段表（`plugins/manifest.rs:214-258`）

| 字段 | 必填 | 规则（非法即拒装） |
|---|---|---|
| `id` | ✅ | 反域名 2-4 段，每段 `[a-z0-9-]{1,32}`、不以 `-` 结尾，总长 ≤64（`:609-634`）。注：注释称 `cc.` 前缀保留（`:608`）**但代码不强制**（对照 hyper.json 的 `cchat.` 是强制的） |
| `name` | ✅ | locale map 非空；键 2-16 字符；值 1-64 字符（`:372-382`） |
| `version` / `min_host` | ✅ / ❌ | semver；`min_host` ≤ 宿主版本（`:390-397`） |
| `api` | ✅ | **精确等于 `"1"`**（主版本字符串匹配，非区间）（`:12,385-387`） |
| `tier` | ❌ | 仅 0/1/4（0→1）（`:422-424`） |
| `entry` | tier<4 必填 | 裸 .wasm 文件名，禁 `/` `\` `..`（`:399-417`）；zip 根且头 4 字节 `\0asm`（`mod.rs:306-329`） |
| `permissions` | ❌ | 闭集 9 项：`read:messages, send:messages, render:custom_message, ui:chat-input-menu, storage, access:network, native:fs, ui:override, native:lib`（`:23-33`）；critical 仅 tier4；`access:network` 本版直接拒（`:443-446`） |
| `events.subscribed` | ❌ | 闭集，现仅 `message:new`（`:36`） |
| `message_types` | ❌ | ≤8 项；type=`<id>/后缀`（≤64 字符无 `/`）；`ephemeral` 与 `interactive` 互斥（`:466-494`） |
| `commands` | ❌ | `{name, description, args_hint}`；**安装时不校验 name**（运行时防御跳过，`mod.rs:1502-1505`） |
| `storage.quota_kb` | ❌ | 1-2048，默认 512（`:41-42`） |
| `network.allowed_hosts` | ❌ | 非空即拒（P0-a 占位，`:505-507`） |
| `ui.slots` | ❌ | 闭集 `chat-input-menu`/`message-body`（`:39`） |
| `ui.dist` / `native.libs` | ❌ | **tier4 专属**：安全相对目录 / 平台映射库表（.so/.dll/.dylib，禁穿越）（`:517-580`） |

**风险四级静态分级**（`risk_of` `:92-100`，manifest 不可自标）：storage=low；read:messages / render:custom_message / ui:chat-input-menu=medium；send:messages / access:network=high；native:fs / ui:override / native:lib=critical；**未知→critical（fail-closed）**。

### B2 WIT 契约（`src-tauri/wit/plugin.wit` 45 行，与示例包逐字节一致）

```wit
package cc:plugin@1.0.0;
interface host {
    storage-get: func(key: string) -> result<option<string>, string>;
    storage-set: func(key: string, value: string) -> result<_, string>;
    send-message: func(chat-id: string, chat-type: string, payload: string) -> result<string, string>;
}
world plugin {
    import host;
    export on-load: func(ctx: string) -> result<_, string>;
    export handle-event: func(event: string) -> result<option<string>, string>;
    export on-action: func(action: string) -> result<option<string>, string>;
}
```
边界规则：跨边界数据一律 **JSON-in-string**；错误串闭集（storage：`permission_denied|invalid_key|quota_exceeded|storage_failed`；send：`permission_denied|unknown_type|invalid_payload|not_friend|send_failed|send_timeout|plugin_offline`）。ctx/event/action 的 JSON 形状在 WIT 注释里有权威定义。

### B3 运行时（`plugins/runtime.rs`）

- wasmtime 50，`default-features=false`，仅 cranelift/runtime/std/component-model——**无 WASI 无 winch**：插件零系统调用面（`Cargo.toml:50-55`）。
- 限制：FUEL_PER_CALL=5M；epoch 250ms×4≈1s 连续执行上限；Ask 挂起期间 epoch 顺延（`:44-56,96-109,123-128`）；trap 串截断 220 字符防地址泄漏（`:157-168`）。

### B4 生命周期

| 钩子 | 时机 | 失败后果 |
|---|---|---|
| `on-load` | enable 实例化后（ctx=`{"plugin_id","host_version"}`） | enable 失败回滚 / 置 disabled（`mod.rs:477-486,528-535`） |
| `handle-event` | 每条订阅事件（content 截 16KB） | trap 计 fault；**3 连 trap → quarantine**（`mod.rs:936-963`） |
| `on-action` | 卡片按钮 / 斜杠命令（15s 超时→`plugin_busy`） | trap 计 fault |
| （无 unload 钩子） | disable/uninstall = drop inbox + join 线程 | — |

### B5 Host functions（`plugins/host_api.rs:238-255`）

| 函数 | 权限 | 门与错误 |
|---|---|---|
| `storage-get/set` | `storage` | key ≤128B 无 NUL；value ≤32KB；配额按 key+value 字节和 |
| `send-message` | `send:messages` | payload ≤64KB；type 必须在 manifest `message_types` 声明；content 必须 JSON object；落库 content_type=`plugin:<id>/<type>` |

三态门（`:118-149`）：Allow 直通；Ask 置 suspended 阻塞等前端（30s 超时，1s 节流）；Deny→`permission_denied`。事件投递不走 Ask：`read:messages` 必须 Allow 才投递（`mod.rs:792-802`）。

### B6 安装仪式（两步）

`plugin_install(path)`（`mod.rs:244-373`）：包级限制（条目 ≤256、总量 ≤20MB、plugin.json ≤64KB、entry ≤16MB）→ zip-slip 防护 → tier4 冒充 `.ccplugin` 直接拒（"rename it to .ccext"）→ 解包 `_staging/<uuid>`。`plugin_confirm_install(token, granted)`（`:378-436`）：grants ⊆ manifest 声明集 → 落位 `<plugins>/<id>/` → DB 插行（disabled）→ 存活 grant 全 Allow → enable。**注意 `plugin_install` 不查文件后缀**（任意 zip 路径都会被尝试）；`inbox/*.ccplugin` 手动投放启动时自动安装并**全量授权**（`mod.rs:888-920`）。

### B7 隐性行为（tier1）

- echo-loop 守卫：`plugin:` 前缀消息不再广播回事件总线（`mod.rs:760-762`）。
- `plugin_list` 每行做 on-disk plugin.json 重校验，篡改→红灯（`mod.rs:1163-1170`）；**wasm 本体无指纹**（换 wasm 只有沙箱兜底）。
- 权限热更新：DB 授权推入运行时 map，下次调用即生效（`mod.rs:868-875`）。
- 命令卡片落库用固定 type `plugin:<id>/card`，**无需在 message_types 声明**（`mod.rs:1708-1714`）。

## C. tier4 特权扩展（.ccext）

### C1 包格式与三步仪式（`plugins/privileged.rs`）

扁平 zip：`plugin.json` + 可选 `hyper.json` + 可选 `dist/` + 声明的原生库（包根）+ 可选 entry。限制：条目 ≤4096、总量 ≤200MB、单文件 ≤64MB（`:58-60`）。
1. `ext_install(path)`（`:677-842`）：后缀必须 `.ccext`；tier≠4 拒；hyper.json 存在则整包校验且 id 必须与 plugin.json 一致；**指纹=plugin.json+hyper.json+全部声明原生库（含非当前平台）+dist 全部文件的 SHA-256**（`:785-815`）。
2. 前端血红警告 + 账户口令 → `plugin_verify_password`（限速 10 次/10s，锁 60s）铸造 **5 分钟内存票据**（从不持久化）。
3. `ext_confirm_install(token, grants, ticket)`（`:854-925`）："内裤防线"三查（grants ⊆ manifest；critical→Allow 必须有本账户活票据；指纹落库+审计+消费票据）。装完保持 disabled——激活是另一步。

### C2 激活面与防砖

- `ext_activate_native`（`:934-1081`）：重验 hyper.json+全量指纹 → `current_exe --cc-ext-host <id> <lib>...` 子进程 → 10s 握手 → `{"op":"init","manifest","data_dir"}`（data_dir=**当前账户数据目录**）。
- `ext_activate_ui`（`:1121-1184`）：独占接管 → navigate `ccext://localhost/<id>/index.html`（Windows 为 `http://ccext.localhost/...`，`:410-419`）。
- `ext_panic_exit`：杀子进程 + 导航回 home + **所有 ui:override Allow 降级回 Ask**（下次接管永不静默）。
- 防砖四通道：`--safe-mode` / Windows 按住 Shift / 连续 2 次异常退出（`ext_health.json`，数据根全局）/ 托盘；OS 级全局热键 **Ctrl+Alt+Shift+Esc**（`main.rs:800-818`）。
- 崩溃熔断：子进程死 2 次自动 disable；启动加载锁残留 → 当时 enabled 的扩展全部进 `<profile>/extensions/blacklist.json`（bomb 5，`startup.rs:38-42,136-176`）。

### C3 原生库 C ABI（`plugins/ext_host.rs:21-26`）

```c
int32_t cc_ext_init(const char* manifest_json, const char* data_dir);
int32_t cc_ext_handle_event(const char* event_json);
int32_t cc_ext_shutdown(void);
```
三符号载入时全部强制解析；JSON-lines 管道；父死→EOF→全部 shutdown 后退出；FFI 包 catch_unwind（**信号/段错误仍杀子进程——设计目的**）。子进程拿账户数据目录路径：OS 层无沙箱，隔离仅是"崩溃不连累主进程"。

### C4 `ccext://` 协议与接管桥（`plugins/bridge.rs`）

- 每请求两道门（`:616-651`）：①接管所有权（path 的 ext-id 必须是当前接管方，紧急退出后所有 op 403）；②mtime 缓存重校验 hyper.json → 白名单快照。body ≤72KB。
- **403 语义**=无接管权 / hyper.json 缺失无效 / 权限未列白名单——页面侧据此转离线单机（`cchat-bridge.js:63`）。

| op | hyper 权限 | 请求 → 响应（要点） |
|---|---|---|
| `ctx` | 无 | `{}` → `{ext_id, peer_id, username, host_version, engine:"cchat"}` |
| `friends` | `read:friends` | → `{friends, incoming, outgoing}`（仅元数据，无公钥头像） |
| `friend_add` | `write:friends` | `{peer_id}`；限速 10 次/分/扩展 |
| `friend_respond` | `write:friends` | accept → `{ok, username, safety_code?}`（**首次接受返回 6 位安全码**） |
| `friend_remove` | `write:friends` | `{peer_id}` → `{ok}` |
| `store_get/set` | `storage` | 与 wasm host **共用同一个 storage.db** |
| `send` | `send:messages` | 持久带：type 必须是声明的**非 ephemeral** 类型 |
| `frame` | `send:messages` | 实时带：type 必须 `ephemeral:true`；fire-and-forget 不落库；并发 ≤16 |
| `events` | 无 | 20s 长轮询；队列 256；kind：frame/plugin_message/action/peer_status/overflow |

（op 级失败 = HTTP 200 `{ok:false,error}`；op 名 `[a-z_]+`，`%` 编码即 404。）

## D. Hyper 现状

### D1 hyper.json 字段（`extensions/manifest.rs:82-115`，每层 `deny_unknown_fields`）

| 字段 | 必填 | 规则 |
|---|---|---|
| `id` | ✅ | 同 plugin id 规则 **+ `cchat.` 前缀强制拒绝**（`:78,210-214`） |
| `name` | ✅ | locale 键 2-16、值 1-64（**控制字符/bidi 目前放行**——H-3/H-4） |
| `version` | ✅ | semver（预发布/build 合法） |
| `api` | ✅ | 精确 `"1"` |
| `min_host` | ✅（**与 plugin.json 不同：不可省略**） | semver ≤ 宿主 |
| `entry` | ✅ | 仅路径安全校验（非绝对、无 `\`、无 `..`；**无长度上限**）；loader 永不展开即无害 |
| `permissions` | ❌ | 闭集 6 项：`read:messages, send:messages, storage, access:network, read:friends, write:friends`（`:60-67`） |
| `shell` / `pipelines{outbound,inbound}` / `ui_slots` | ❌ | 类型强制；**声明后今天零消费者**（v1.0 面） |

红线：`keys`/`crypto`/`secret`/`memory` 等任何未知字段 = parse 错误（`:19-26`）；权限串走私同样被词表拒绝。hyper.json 可选但 **present-invalid 即瘫痪**（tier1 拒载、tier4 拒装拒激活、桥全 403）。与 plugin.json 只交叉校验 id（version 可不同步——demo 包 0.3.0/0.2.0 共存即例证）。

### D2 现役角色与已知缺口（vuln corpus 86 案，`tests/vuln/hyper/README.md`）

- 现役生效面 = 接管桥白名单 + 生命周期校验门 + 前端只读展示；外部 loader/pipeline 注入 v1.0 才接。
- 已知缺口（写进文档"已接受的风险注记"）：H-1 `cchat-` 连字符近似名可注册；H-3/H-4 name 控制字符/bidi 放行（UI 层过滤待确认）；H-7 serde 接受位置数组形态过门；V-1 不可读的 hyper.json 被当作"不存在"放行（与模块文档冲突）；V-2 FIFO 可挂起校验门；V-3 无尺寸上限。

## E. 隐式约定清单（只看源码才知道；C1 文档必须逐条显式化）

1. tier 只认 1/4；L2/L3 无实现（§A 澄清）。
2. `cc.` 前缀"保留"仅是注释，代码不查；hyper 的 `cchat.` 才强制。
3. 目录：`<数据根>/plugins/<id>/` 安装目录（内含 storage.db，**wasm host/Hyper API/接管桥三方共用**）；staging 分 `_staging/`（tier1）与 `_staging_ext/`（tier4）；inbox 只认 `.ccplugin` 后缀。
4. 后缀不对称：`ext_install` 强制 `.ccext`；`plugin_install` 不查后缀。tier↔后缀交叉防冒充双向都有。
5. wire 约定：content_type=`plugin:<id>/<type>`；`plugin:` 前缀消息不回广播；卡片 directive 只认 text/button 两类行、≤16 行、style `squad-invite` 专用版式（`DirectiveRenderer.tsx:63-99`）。
6. 版本兼容：`api`=主版本字符串精确匹配；hyper 的 `min_host` 必填、plugin 的可选。
7. 完整性=hash 非签名：tier4 安装指纹+激活重验；tier1 只有 on-disk manifest 重校验。
8. inbox 自动安装=全量授权（手动放置即视为同意）。
9. 接管 URL 平台差异（ccext:// vs http://ccext.localhost）。
10. 首次接受好友的 safety_code 由桥响应返回（主 UI 未挂载时游戏页渲染）。
11. 授权按账户、包目录全局：切账户后需重新 enable_from_db。
12. `_staging` 内任何东西永不执行。
13. echo 的 wasm 构建无脚本（手动 cargo + wasm-tools 组件化）；neon/demo 有脚本（`scripts/build-sample-ext.sh`、`build-game-ext.sh`）。
14. neon 库 stderr 被子进程 `Stdio::null()` 丢弃（示例文案与行为不一致，待确认）。
15. 前端 CSP=null（`tauri.conf.json:22`）——插件安全完全靠后端门，非 CSP 纵深。

## F. 稳定 vs 实验性（C1 的"稳定 API 承诺"章节雏形）

**稳定**（有单测/对抗语料/闭环保护）：plugin.json 与 hyper.json 全部校验（25+ 与 17+ 单测 + 86 案例 corpus）；风险分级静态性；三态/预设；安装器（zip-slip/tier 冒充/指纹篡改均有测试）；echo 全闭环（真 wasm 装载→事件→发送）；桥 10 op（gate/队列/限速/安全码 shown-once 各有测试）；票据全生命周期；黑名单/隔离。
**实验性（文档必须标注）**：`pipelines.{outbound,inbound}`/`shell`/`ui_slots`（纯声明零消费者）；Hyper 外部 loader 本体（不存在）；`access:network`（声明即拒的占位）；`ui:chat-input-menu`/`render:custom_message`（无执行门的死权限，i18n 已标"本版本未开放"）；`native:fs`（纯风险告知标记，无宿主 API）；ephemeral frame 带（较新，有测试无长期生产磨损）；H-1..H-7/V-1..V-3 已知缺口。

## G. 已文档化 vs 缺失 → C1 结构提案

| 主题 | 现状 | C1 去向 |
|---|---|---|
| 六 bomb 接缝+桥硬线 | ARCHITECTURE.md 很详尽但面向架构读者 | 提炼为开发者视角 |
| 等级澄清 / manifest 字段参考 / WIT+错误串 / 安装仪式双视角 / 每-op JSON 形状 / 权限→风险→授权路径 / 防砖逃生指南 / 构建教程（echo wasm + ccext 打包） / vuln 已知风险注记 | **全缺** | docs/plugin-dev/ 八节（快速开始/等级说明/Manifest 参考/Host API/生命周期/调试测试/发布分发/安全红线）+ 附录（隐式约定、桥参考、原生 ABI） |
| README 连"有插件系统"都没提；SECURITY.md 完全不涉插件安全模型 | 缺 | README 补一段入口链接；SECURITY 补插件红线互链 |

## H. C2 示例与 C3 验收计划

- **C2**：把 `plugins/cc-sample-echo` 升格为官方最小示例：补 `examples/` 构建脚本（cargo build --target wasm32-unknown-unknown + wasm-tools component embed，脚本进仓库，消除"手动构建"隐式约定），文档直接引用仓库内代码（保证可编译非伪代码——fixture `cc.sample.echo.wasm` 75,904B 已有，测试 `mod.rs:2448` 走真闭环）。Hyper 示例：demo 包的 hyper.json 即现成教学样本（标 experimental）。
- **C3**：无上下文 Agent 仅凭 docs/plugin-dev/ 完成"写一个 echo 插件并加载成功"，记录卡点回修文档；全部代码块与实际接口一致性跑一遍（manifest 字段表 vs `manifest.rs` 校验、WIT vs wit/plugin.wit、桥形状 vs bridge.rs 逐一核对）。

## I. 待确认项（不编造，C1 前需拍板或标注）

1. L2/L3 是废弃旧设计还是未来分级（影响等级说明的措辞）。
2. `render:custom_message` 是否计划成为前端渲染门（现前端对一切 `plugin:` content_type 无条件渲染）。
3. `native:fs` 是否永远只是风险告知标记。
4. demo 包 plugin.json(0.3.0)/hyper.json(0.2.0) 版本不同步是否有意（独立演进）。
5. H-3/H-4 的 UI 层过滤是否已实现（HyperPermissionCard 未见过滤逻辑）。
6. neon 示例 stderr 文案与 `Stdio::null()` 行为不一致，改文案还是改 Stdio。

---
*本报告为 C0 产物，未改动任何业务代码。经确认后进入 C1（docs/plugin-dev/ 编写）。*
