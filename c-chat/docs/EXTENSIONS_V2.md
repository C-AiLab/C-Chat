# 卡 2：v2 骨架 —— 单一清单 + 三容器 + 权限独立开关 + 零状态机

状态：后端闭环 + 前端列表/开关已实现。
相关文件：`src-tauri/src/ext/{mod.rs,manifest.rs}`、`src-tauri/src/commands/ext.rs`、
`src/components/ExtensionsSection.tsx`、`src/lib/api.ts`。

## 1 一个扩展就是一个文件夹

```
<data root>/extensions/<id>/
  manifest.json      ← 唯一清单
  panel.html         ← 视图入口（相对路径，不能是 ../ 或绝对路径）
```

没有 `plugin.json` + `extension.json` 两份、没有 `dist/` 特殊目录、没有“先注册再安装”。
文件夹在，扩展就在；文件夹删掉，扩展就消失。列表本身不缓存任何东西，每次 `list_extensions`
都重扫磁盘 —— 个人开发者的真实需求是“拖进去就好了”，不是“记得点刷新索引”。

## 2 清单契约

```json
{
  "manifest_version": 2,
  "id": "cc.notes",
  "name": "笔记",
  "version": "1.2.0",
  "description": "…",
  "author": "z",
  "host": { "min_version": "0.9.0" },
  "views": [
    { "id": "main", "title": "笔记", "container": "sidebar", "entry": "panel.html" }
  ],
  "permissions": ["storage", "read:messages"]
}
```

| 规则 | 判定 |
|---|---|
| `manifest_version` | 必须 = 2，其它值明确报错 |
| `id` | 3–64 字符，小写字母/数字/`.`/`-`/`_`，首字符必须是字母或数字，**含 `..` 直接拒** |
| `id` 与文件夹名 | 必须一致（不一致 → fault，防止两个包抢同一个 id） |
| `version` | 必须 semver |
| `views` | ≤ 8 个；id 唯一；`entry` 必须是包内相对路径 |
| `entry` 文件 | 打包时必须真实存在，缺文件 → fault 并指名是哪个视图 |
| `permissions` | 只允许 `KNOWN_PERMISSIONS` 里的 8 项；重复列出直接拒 |
| 未知字段 | `deny_unknown_fields`，整包拒 |

## 3 三容器，没有第四种

`sidebar`（侧栏面板）/ `tab`（工作区页签）/ `canvas`（会话画布）。

`window` 不是“暂不支持”，是**按名字拒绝**并给出理由：

> container `window` is not supported: an extension may add a view, it may never take over the window (no takeover, no enter/exit mode)

这条错误信息是给从旧系统迁移过来的人看的 —— 旧 `ui:override` 就是这么写清单的，现在会被明确告知这条路已经不存在。

## 4 权限：一项一个开关，没有捆绑

- **分级写在代码里**（`permissions::risk_of`），清单永远不能给自己定风险等级；未知权限按 `critical` 兜底（fail closed）。
- 新扩展落地时，每个声明的权限初始状态是 **`ask`（未决）**。
- **启用前置条件**：所有权限都必须是 `allow` 或 `deny`。只要还有一个 `ask`，启用就报错并列出是哪几个 —— 因为运行时已经没有任何“询问弹窗”了（那些 modal 随卡 0 一起删了），留着一个 `ask` 就是一句谎话。
- 已启用时不能把某项改回 `ask`：要求先停用，再改，再启用。不做隐式状态切换。
- 清单改版删掉的权限，对应的 grant 行会被清掉，UI 不会留下幽灵开关。

## 5 状态只有三种，fault 自动禁用

`enabled` / `disabled` / `fault`。

fault 的来源：清单不合法、文件夹名与 id 不符、视图入口文件缺失、注册写入失败。一旦 fault：

- 强制写成 `disabled`（fail closed —— 坏包不能带着旧行继续跑）；
- `fault_note` 存人话理由（例如 `missing view entry file: view main -> panel.html`）；
- 列表照常显示它，用户可以看见问题，也可以直接删文件夹。

下次包被修好，fault_note 清空，但**不自动重新启用** —— 开关是用户的，扫描器不替他按。

## 6 为什么复用 `plugins` / `plugin_grants` 两张旧表

不为省事，为两个实打实的理由：

1. **零迁移**。migration 007/009 建的表就是为这份内容建的（`id/version/manifest_json/dir/state/tier/ext_kind/fault_note` + 权限三态 + 风险快照 + 审计）。再建一套 `extensions` 表等于让老库带着两张同义表。
2. **`.ccconfig` 继续有效**。B1 的导出列就是 `id, version, manifest_json, state, tier, ext_kind`，导入侧写的就是 `plugin_grants`。换成新表，卡 1 的环境包和 B1 的便携配置会同时断掉。

代价是列名仍叫 plugin。`ext_kind = 'extension'` 作为 v2 标记，`tier = 1`，读的时候不区分。

同时 `config_portability::plugin_root()` 改为委托 `ext::extensions_root()`，让“等包中（awaiting package）”的判定和扩展列表看的是同一个目录——以前它指向 `<root>/plugins`，切了子系统后那个目录已经没人写了。

## 7 验收（`cargo test`，8 条新测试）

| 测试 | 守住的东西 |
|---|---|
| `dropped_folder_is_indexed_disabled_with_every_permission_asked` | 新包默认停用、权限全 `ask`、风险来自代码、行标记 `extension` |
| `enabling_waits_for_every_permission_then_persists` | 启用被未决权限挡住；逐项解析后启用成功；重扫保持用户选择 |
| `ask_on_an_enabled_extension_is_refused` | 不允许把已启用扩展的权限改回 `ask` |
| `broken_packages_are_listed_as_fault_and_forced_disabled` | 改成 `window` 的包立刻 fault + 被禁用 + 理由可读 |
| `folder_name_must_match_the_manifest_id` | 文件夹名与 id 不符 → fault |
| `undeclared_permission_and_garbage_state_are_refused` | 未声明的权限、乱码状态、未知 id 全部拒绝 |
| `grants_for_removed_permissions_are_pruned_and_stale_notes_cleared` | 清单删权限时 grant 行同步消失 |
| `non_extension_folders_are_ignored` | `_archived/`、`.trash/`、散落文件不进列表 |

清单侧另有 6 条：`window` 被拒且理由正确、未知容器、未知字段、坏 id/版本/路径/权限、重复视图 id、缺入口文件。

## 8 卡 2 没做的（后续卡）

- **容器渲染**：现在清单声明了视图、设置页能看到它们，但宿主还没把 `panel.html` 渲染进侧栏/页签/画布。这需要隔离的 iframe + 受限资源协议，属于卡 3（wasm 沙箱）与卡 5（postMessage 视图桥）的落地范围，先渲染一个没有桥的空壳等于挖坑。
- 拖放安装 / 双击安装：卡 6（开盒即用）。
- 事件、命令、配额：卡 4。

## 9 卡 3：wasm 沙箱（`src-tauri/src/ext/sandbox.rs`）

一条扩展的逻辑可以是一个 wasm 模块。它不是"给插件用的运行时"，是**一个只能算数、别的什么都干不了的盒子**。

### 9.1 五道硬墙

| 墙 | 值 | 破了会怎样 |
|---|---|---|
| 模块体积 | 32 MiB | 直接拒装（这不是扩展，是数据块） |
| 线性内存 | 16 MiB（StoreLimits） | 实例化失败，报"memory over 16 MiB" |
| 每次调用燃料 | 20,000,000 单位 | `(loop $spin (br $spin))` 死在燃料上，宿主继续活着 |
| 输入 | 64 KiB | 拒绝，不进 guest |
| 输出 | 64 KiB | 拒绝，不读 guest 宣称的越界结果 |

**host import 一律为零**。模块只要声明了任何 import（哪怕叫 `host::storage_get`），加载阶段就拒，理由是"the sandbox exposes none yet"——不是因为 host 函数没实现，而是因为**沙箱里没有任何一条路径通向宿主状态**。卡 4 会开 storage / send 两个口子，每个口子背后挂权限门禁。

没有 WASI 就没有文件、没有时钟、没有随机数、没有网络。`default-features = false` + 只开 `cranelift/runtime/std`，`component-model` 这次没编译进来（上次 200 个 crate 里最贵的就是它）。

### 9.2 ABI：JSON 进，JSON 出

```wat
(memory (export "memory") ...)              ;; 必须有
(func (export "cc_alloc") (param i32) (result i32))   ;; 申请缓冲
(func (export "cc_handle") (param i32 i32) (result i64)) ;; (ptr<<32)|len，0 = 空
(func (export "cc_free") (param i32 i32))   ;; 可选，尽力而为
```

三个导出在**加载时**就探测，缺一个立刻报错——不让坏包活到第一条消息才炸。

形状取自 `wit/plugin.wit`（`all cross-boundary data is JSON-in-string`）。那份 WIT 仍是目标契约（`on-load` / `handle-event` / `on-action` 三个导出、`storage-get`/`storage-set`/`send-message` 三个 import），但从 component 换成 core module 传输：component 的测试夹具必须靠外部 `wasm32-wasip2` 工具链现编，而 core module 可以拿内联 WAT 直接测。**这是传输层选择，不是接口变更**——两边说的还是 JSON 字符串，将来升 component 时扩展作者只换绑定的壳子。

### 9.3 验收（7 条新测试，全绿）

| 测试 | 守住的东西 |
|---|---|
| `a_well_formed_module_runs_and_returns_its_bytes` | 一次完整往返拿到 8 字节 JSON；燃料每次重灌，第二次调用同样成功 |
| `an_infinite_loop_dies_on_fuel_instead_of_hanging` | 死循环被燃料掐死，宿主存活且下一次仍拒绝陪它转 |
| `host_imports_are_refused_before_instantiation` | 声明 import 的模块在实例化前被拒，错误里点名 `host::storage_get` |
| `memory_over_the_ceiling_fails_to_instantiate` | 400 页（25.6 MiB）实例化失败 |
| `missing_abi_exports_are_reported_at_load` | 缺 `cc_handle` / 缺 `memory` 都在加载期报 |
| `oversized_module_and_oversized_input_are_refused` | 32 MiB+1 模块、64 KiB+1 输入都拒 |
| `a_guest_pointer_outside_its_memory_is_rejected` | guest 宣称 64 KiB 结果放在 63 KiB 处 → 越界拒绝，不 panic |

全量 `cargo test`：**102 passed / 0 failed**（卡 2 的 95 + 这 7 条）。

### 9.4 卡 3 没做的

- **没接进注册表**：`Sandbox` 现在只能被测试和未来的调用方直接 `load()`，扩展的 `manifest.json` 还不会指向 wasm 入口、也不会订阅事件。这属于卡 4（事件/命令/配额）——那里才会决定"谁在什么时候调用 `cc_handle`、配额算谁的"。
- **没测全量重建时间**：wasmtime core 回归后编译成本上升（去掉 component-model 已削掉最贵的一段），下次全量构建时记录真实数字。

## 10 卡 4：事件 / 命令 / 配额（`src-tauri/src/ext/runtime.rs`）

沙箱（卡 3）会跑模块；这一层决定**谁跑、跑几次、跑挂了怎么办**。

### 10.1 清单多了 `logic`

```json
"logic": {
  "entry": "main.wasm",
  "events": ["message:new"],
  "commands": [{"id": "echo", "title": "回响", "description": "把你说的重复一遍"}]
}
```

三句硬话：

- `message:new` 必须在 `permissions` 里声明 `read:messages`。**没说出口就不许读**——清单报错，不给"运行时再问你"的幻想。
- 入口文件不存在 = fault，和视图入口同一条规矩。
- 事件表是白名单（目前只有 `message:new`），未知事件直接拒：事件是宿主对扩展的承诺，承诺不随包乱改。

### 10.2 一个扩展一个实例，磁盘就是真相

- 首次用到时编译实例，之后复用——guest 能在自己内存里攒状态，这是它**唯一**的状态。
- 缓存键是 `(mtime, size)`。往同名路径丢一个新构建，下一次调用自动是新版本，不用重启、不用点"重新加载"。
- 关掉扩展 → 实例被丢弃，内存里的东西一起没了。开关不是"隐藏"，是真的停。
- 切换账号 → 全部丢弃并清空配额桶：上一个 profile 告诉 guest 的东西（授权、会话 id）不该活到下一个。

### 10.3 `on-load` 是开关的一部分

打开扩展时跑一次 `on-load`（`{"kind":"on-load","extension_id":…,"host_version":…}`）。**guest 拒绝启动，开关就自己弹回去**：状态写回 `disabled`、`fault_note` 写 `on-load failed: …`、错误原文返给 UI。

这是刻意的：一个只能半个身子起来的扩展摆着"已启用"，比明确告诉你它起不来要糟得多。修好包再点一次就能重试——所以是 `disabled` 而不是 `fault`，`fault` 留给"包本身坏了"。

### 10.4 事件出口只有一个

`events::emit_event` 是所有 UI 事件的总闸（消息、好友、群、传输、网络……）。扩展交付挂在这里，并且在最前面先查快照：

```rust
if !wants(event) { return }   // 一次无争用互斥读，没装扩展就等于零成本
```

订阅快照在**注册表变动时**重建（列表、开关、改权限），消息热路径永远不扫磁盘。

### 10.5 配额：一分钟 60 条，超了丢，宿主不陪着转

每个扩展目录每分钟最多 60 次事件交付；超出直接丢并记 warn。配额按**目录**计而不是按 id——两个 profile、或者测试夹具和真实安装，不会共享一个桶。

燃料（20M/次）是单次上限，配额（60/分）是频率上限，两者都不够时宿主仍然活着。

### 10.6 命令：复用 Composer 已有的"插件命令"槽位

- `list_commands` = 原生三条 + 每个扩展声明的命令，`kind: "plugin"`，`plugin_id` = 扩展 id。前端**零改动**就认得这个槽位（它本来就给插件命令画另一种图标）。
- `/echo hi` → `invoke_command_at` → guest 收到 `{"kind":"command","command","args","chat_id","chat_type","from_self":true}`，答 `{"text": "..."}`。
- 答里的 `text` 以卡片消息落进聊天（和 `/ping` 同一个后端制卡函数），标题写成 `/{command} · {ext_id}`——**谁生成的，卡片上写着**。
- 扩展停用时报 `\`cc.x\` is disabled — enable it to use \`/echo\``，不是静默失败。

### 10.7 验收（7 条新测试，全绿）

| 测试 | 守住的东西 |
|---|---|
| `a_subscribed_message_is_delivered_and_answered` | 订阅 + 启用 + 授权 → guest 收到并作答；`text` 能取出来 |
| `an_unsubscribed_event_or_a_disabled_extension_gets_nothing` | 没订阅的事件、停用的扩展都是 `Ok(None)`，不报错也不打扰 |
| `a_denied_permission_stops_the_payload_at_the_host` | `read:messages = deny` → 事件根本不出宿主 |
| `a_rebuilt_module_is_picked_up_without_restarting` | 换 wasm 文件（同路径新内容）→ 下一次调用就是新版本 |
| `the_minute_budget_drops_the_excess_instead_of_stalling_the_host` | 第 61 条被丢，错误里写明配额 |
| `a_guest_that_traps_on_load_is_switched_back_off_with_a_reason` | `on-load` 崩溃 → 状态回 `disabled` + 理由 |
| `a_declared_command_reaches_the_guest_and_only_when_enabled` | 命令出现在列表；停用时拒绝；启用后返回卡片文本 |

全量 `cargo test`：**109 passed / 0 failed**。

### 10.8 卡 4 没做的

- **guest 的事件回答被丢弃**。`fanout` 拿到 JSON 就只记日志：把"扩展想说的话"直接渲染进聊天，等于让扩展空投 UI——那要卡 5 的视图桥和明确的卡片契约。
- **没有 storage / send 的 host import**。沙箱仍然零 import，所以"配额"目前只约束派发频率与燃料，不约束读写。给 guest 开任意一个 host 口子都是一次权限面扩张，值得单独一张卡，而不是塞进事件层顺手做。
- **事件派发是同步的**，跑在 UI 事件线程上。单次有燃料上限、每分钟有配额上限，所以最坏情况有界；真要上高频事件（输入中、文件进度）之前，得先挪到 worker。

## 11 卡 5：视图真的出现了（受限资源协议 + 隔离 iframe + 侧栏容器）

卡 2 到卡 4 里，扩展"在数据里存在"：清单、权限、事件、命令都通了，但没有人看见过它的界面。这一卡把它变成画面。

### 11.1 只有一个入口：`ccasset`

```text
http://ccasset.localhost/<扩展 id>/<包内路径>      (Windows)
ccasset://localhost/<扩展 id>/<包内路径>            (macOS / Linux)
```

`src-tauri/src/ext/serve.rs` 是个纯函数（根目录 + 一个 `enabled` 查询闭包 + 请求路径 → 字节流），所以七种拒绝都能被测到，不用起窗口：

| 请求 | 回答 | 为什么 |
|---|---|---|
| 已启用包里的 `panel.html` | 200 + 按扩展名定的 MIME | 正常路径 |
| 包存在但停用 | **403 disabled** | 关掉的包不能继续往旧 iframe 里递 HTML |
| id 不存在 | **404** | "没这个扩展"不泄露任何东西 |
| `../outside.txt` | **403 traversal** | 先在磁盘之前判，`%2e%2e%2f` 解码后再判，同一答案 |
| 指向包外的软链接 | **403 traversal** | `canonicalize` 后做前缀比对——"在文件夹里"说的是真实路径，不是字符串 |
| 包自己的 `manifest.json` | **403 manifest** | 清单是宿主的账本，不是视图的资源 |
| 目录 / 缺文件 / 空路径 | **404** | 目录不列、不猜 |
| 单文件 > 8 MiB | **413** | 视图是一页，不是一张盘 |

响应头固定加 `X-Content-Type-Options: nosniff` 与 `Cache-Control: no-store`：前者让"改了扩展名的脚本"变不成脚本，后者让重建马上生效——缓存的旧页比报错更难查。

### 11.2 隔离靠 `sandbox="allow-scripts"` 一个属性

`ExtensionFrame.tsx` 里那行是关键：

```html
<iframe sandbox="allow-scripts" referrerPolicy="no-referrer" ...>
```

没有 `allow-same-origin`，页面就跑在**不透明源**上：读不到宿主的 DOM、storage、cookie，也调不到 `invoke`。它不知道自己在哪，也说不出自己是"谁"。

代价要承认：没有同源，`localStorage` 直接抛异常。所以视图的持久化只能走宿主（storage API 是后面的一张卡），这正是"抽屉归宿主管"的设计——用户能看见、备份能带走。

### 11.3 桥 v0 只有三句话

- 宿主 → 视图：`{type:'cc:init', extensionId, viewId, locale}`（iframe `onLoad` 后发）
- 视图 → 宿主：`{type:'cc:ready'}`
- 视图 → 宿主：`{type:'cc:resize', height}`，宿主夹在 120–900 px 之间

宿主侧校验 `event.source === iframe.contentWindow`——页面上别的 frame 冒充不了它。**就这三条，没有第四条**：数据通道是独立一张卡，在这里先许诺一个 `cc:rpc` 只会变成一个兑现不了的空壳。

样式上还写了一条产品规则：视图可以要"更多高度"，不能要"整个窗口"——`resize` 上限 900 是这句话的具体实现。

### 11.4 侧栏容器：有东西才出现

`Main.tsx` 里的"扩展"页签：

- 只有存在**已启用**且声明了 `container: "sidebar"` 的视图时才出现——一个空页签是一个没有内容的承诺；
- 多个视图用 chip 行切换，所以"加一个视图"永远不会变成"加一排页签"；
- 宿主画外框（chip 行 + 状态文案），扩展只填内容区。

URL 由宿主生成（`ViewInfo.url`），前端不再自己判断 Windows/macOS 的 scheme 拼法——平台差异只在一个地方。

### 11.5 样例包现在真的活了

`examples/cc.sample.notes/panel.html` 改成了会握手的版本：等 `cc:init`、回 `cc:ready`、按内容高度发 `cc:resize`，并在页脚显示"已连接：cc.sample.notes / main · zh-CN"。它同时是一份最小可抄的样板。

### 11.6 验收

- `cargo test`：**117 passed / 0 failed**（卡 4 的 109 + 协议 7 + 计数变动）
- `npm run build`：`vite ✓ 115 modules`，`tsc` 零错误
- `cargo check`（非测试）：零警告

**未验证**：没有真机启动过。协议与隔离的判定逻辑有测试覆盖，但"WebView2 真的把 `http://ccasset.localhost` 拦给了处理器、iframe 真的跑起来"只能在打开窗口时看见。这一步留给成品验收。

### 11.7 卡 5 没做的

- **`tab` 与 `canvas` 容器**：工作区页签需要"多文档标签栏"这件尚未存在的东西；会话画布需要一个"在某个聊天里打开一块面板"的入口。两者都是新的布局工作，不是渲染工作，单独排卡。
- **CSP 仍是 `null`**。现在没有内容安全策略，隔离靠 sandbox 属性和协议本身。收紧 CSP（`frame-src` 只许 `ccasset`、禁内联脚本）要在真机跑通之后做，否则容易把宿主自己的样式打断。
- **视图没有存储**：opaque origin 下 `localStorage` 不可用，这是故意留的口子，等 storage API 那张卡。

## 12 卡 5b：`tab` 与 `canvas` 容器（工作区页签 / 会话画布）

两种容器都不引入"模式"。它们只是同一套 `ExtensionFrame` 换了个位置：

- **`tab`**：`Main.tsx` 的 `<main>` 从单窗改成"可选的标签条 + 内容区"。标签条**只在存在已启用的 `tab` 视图时出现**，第一格永远是"会话"，其余是各扩展视图。所以没装扩展的机器上看不到任何变化——这是"添加一个视图"而不是"进入某个模式"的最低成本证明。
- **`canvas`**：`ChatWindow` 头部多一个 🖼 按钮，**只在有已启用 `canvas` 视图时存在**；点开是右侧 380px 面板，宿主画边框与标题，扩展只填内部。`cc:init` 里额外带 `container: "canvas"`、`chatId`、`chatType`、`chatName`，画布终于知道"自己被打开在哪个会话里"。

两个细节值得记下来：

1. **切到页签视图时聊天不卸载**（`hidden` 而不是不渲染）：看一块面板不该丢掉半条草稿。
2. **入口不存在而不是置灰**：没有视图就没有按钮。一个永远灰着的入口等于在问用户"你要不要进入某个模式"。

### 12.1 验收

`cargo check` 零警告、`tsc --noEmit` 零错误、`vite ✓ 115 modules`；`cargo test` 见 §14。

**未验证**：仍然没有真机启动。页签条与画布面板的布局是纯 CSS 改动，风险低但未目视。

## 13 卡 6：存储（`src-tauri/src/ext/storage.rs`）

清单里 `storage` 这一项权限从"有名字没实现"变成"有抽屉"。表 `ext_kv(ext_id, key, value, updated_at, PK(ext_id,key))`，迁移 `013_extension_storage`。

### 13.1 四个上限，都是硬的

| 项 | 上限 | 拒绝时 |
|---|---|---|
| 单个 key | 128 B | 报字节数与上限 |
| 单个 value | 16 KiB | 同上 |
| key 数量 | 256 | "delete something first" |
| 总占用（key+value） | 64 KiB | 报将要用多少 |

**改写只付差额**：预算 = `总量 − 该键旧占用`，所以"把 8 KiB 换成 8 KiB"永远不算两次。**拒绝时不破坏旧值**（先算后写，失败即无事发生）——这条有专门用例。

### 13.2 门禁在服务端，每次调用都查

`live()` 同时要求：`state = enabled` **且** `storage = allow`。两把锁分开查，因为"开关"和"授权"是两件事：撤销权限不必停用扩展，停用扩展也不必撤销权限。前端传什么都在服务端重算，扩展 id **只取 props 不取消息体**——`ExtensionFrame` 里的 id 来自宿主，视图不能靠伪造一条消息去开别人的抽屉。

### 13.3 桥上的四条消息

视图侧：`cc:storage.get|set|delete|keys`，宿主回 `cc:storage.result {rid, ok, value?, error?}`。错误原文回给视图（配额、未授权、停用都不静默），让创作者当场看见自己的 bug 而不是猜。

### 13.4 存储没有进 `.ccconfig` 备份

新增 section 会动 `.ccconfig` 的格式白名单，这是**格式变更**不是功能补丁，需要单独拍板。当前答案：不静默改。

## 14 对抗用例库（`src-tauri/src/ext/corpus.rs`）

旧 `vuln-lab/` 随卡 0 整体删除，v2 的漏洞库重建为"可复现的攻击用例"：每个测试是一个攻击形状，不是一条功能路径。原则：**能从字节复现的才写进来**，"请用户注意"不算防御也测不了。

覆盖九类：
1. 清单自称是别的东西（id 里塞 `..`、条目绝对路径、`window` 容器、`ui:override` 权限、未知字段、重复视图/命令、超量视图、旧版本号）
2. 事件越权（`message:new` 却没声明 `read:messages`）
3. 路径编码戏法（`%2e%2e%2f`、`%5c`、`%00`、双斜杠、`..` 穿越）
4. 大小写与 Win32 别名（`CC.PROBE`、`cc.probe.` —— **检出真实问题**：Win32 会悄悄去掉尾点，`cc.probe.` 会解析到 `cc.probe` 的目录。已在 `serve::valid_extension_id` 与 `manifest::valid_id` 两处同时拒绝尾点，宿主与包对"什么是一个名字"的认定必须一致）
5. 中途拔电源（同一个请求在 Enable/Disable 前后结果必须翻转）
6. 超限资产（`MAX_ASSET + 1` 给 413，不挂起）
7. 配额边界（value/key 恰好等于上限要过、+1 要拒；格式错误的键不是键）
8. 租户隔离与撤销（同名 key 互不可见；`deny` / disabled 逐次生效；**关掉不等于删掉**）
9. 宿主自己不认任何具体扩展（守卫测试扫描 `src/` 与 `src-tauri/src`，禁止出现 `cc.sample` / `cc.example` 字面量——样例一旦被宿主记住，样例就变成了功能；注释不在此列）
 
### 14.1 全量结果

- `cargo test`：**140 passed / 0 failed**（117 → 存储 6 → 容器与守卫与对抗 17）
- `cargo check`（非测试）：零警告；`tsc --noEmit` 零错误；`npm run build`：`vite ✓ 115 modules`

**未验证**（同前）：真机启动、页签与画布目视、`ccasset` 在 WebView2 下的实际握手。

## 15 陌生创作者的最短路径（30 分钟，零构建）

一个只会写 HTML 的人，不需要读前面 14 节。三步：

1. **建文件夹**：目录名就是扩展 id，必须 3–64 位小写字母/数字/点/横线/下划线，首字是字母或数字，不能有 `..`，**不能以点结尾**（Win32 会把尾点丢掉，宿主视为另一个名字）。示例：`cc.my.notes`。
2. **写 `manifest.json`**：

```json
{
  "manifest_version": 2,
  "id": "cc.my.notes",
  "name": "我的便签",
  "version": "1.0.0",
  "description": "一句话说清它干什么",
  "author": "你",
  "views": [
    { "id": "panel", "title": "便签", "container": "sidebar", "entry": "panel.html" }
  ],
  "permissions": []
}
```

`container` 三选一：`sidebar`（左侧栏）、`tab`（工作区页签）、`canvas`（会话右侧画布）。想要存储就把 `permissions` 写成 `["storage"]`——这是唯一一项"零门槛"权限，其余权限都有风险等级。

3. **写 `panel.html`**，只要会这三句话：

```html
<script>
  const send = (msg) => parent.postMessage(msg, '*');
  window.addEventListener('message', (e) => {
    if (e.data && e.data.type === 'cc:init') {        // 1. 宿主说：我来了
      send({ type: 'cc:ready' });                     // 2. 你回：收到
      send({ type: 'cc:resize', height: 320 });       // 3. 报告高度（120–900）
    }
    if (e.data && e.data.type === 'cc:storage.result') { /* ... */ }
  });
</script>
```

存储用 `cc:storage.set/get/keys/delete`，带一个自增 `rid`，回包是 `cc:storage.result {rid, ok, value?, error?}`。存不下时 `error` 会写清是哪个上限、超了多少——照它改就行。

**四条最容易踩的**：
- frame 是 opaque origin：**`localStorage`/`sessionStorage` 不可用**，要持久化只能走 `cc:storage`；
- 不要在视图里 `import` 任何 CDN 脚本（离线与隐私都靠"没有外部请求"）；
- `entry` 是包内相对路径，不能以 `/` 开头、不能含 `\` 或 `:`；
- id 必须等于文件夹名，否则扫描时直接进 `fault`，设置页会用人话告诉你哪里不一致。

想看活的样板：`examples/cc.sample.clock/`（零构建、零权限）与 `examples/cc.sample.notes/`（用存储）。

### 15.1 现成语料库（不是我自己想的用例）

手写用例只能覆盖我想到的那部分。`src-tauri/src/ext/corpus_data/` 里现在放了两份公开语料（SecLists，MIT，经 Gitee 镜像取得）：

| 文件 | 来源 | 条数 |
|---|---|---|
| `traversal.txt` | `Fuzzing/LFI/LFI-Jhaddix.txt` + `LFI-linux-and-windows` + `doble-uri-hex.txt` | 400 条去重 |
| `naughty.txt` | `Fuzzing/big-list-of-naughty-strings.txt` | 495 条 |

三条判定，全部数据驱动：

1. **每一条 traversal 向量对准真实包**：任何 200 都算泄漏，断言不是"某个状态码"，而是"不许出文件"。
2. **同一条向量用作 `entry`**：要么直接拒，要么接受后仍必须是包内普通路径（同一规则在清单与协议层各验一次）。
3. **naughty 字符串打三个字段**：`id` 若被接受必须是文件系统无法重定向的名字（无尾点、无空格、无斜杠）；`storage` 的 value 必须逐字节原样回来；key 若被接受必须不含控制字符。

**这轮又抓到一个真洞**：`%25%5c..%25%5c..` 曾被当作合法 `entry`——因为清单只查字面 `..`。`%` 不是文件名字符，它只是"编码的写法"，而请求侧会解码，所以 `valid_rel_path` 现在直接禁 `%`。第二个洞是被语料打出来的，不是被推理打出来的。

### 15.2 虚拟桌面与真机目视

按提示切到 PiP 虚拟桌面试过，结论如实写：

- PiP 桌面本身可用（`cu.switch_desktop("pip")` 成功，截屏拿到的是干净的 PiP 桌面）；
- **从 shell 起的 GUI 进程一律落在 main 桌面**，PiP 里看不到窗口；切回 main 需要"独占模式"用户授权，你当前不在线，授权超时——所以这一轮仍然没能目视确认 `ccasset` + iframe 在 WebView2 里真实渲染；
- 为此建的桌面快捷方式与开始菜单入口已删除，拉起的进程已结束，主桌面上没有留下窗口。

你回来后三步即可验收：`src-tauri\target\release\main.exe` → 设置 → 扩展 → 启用"专注计时"，然后看三处：左侧"扩展"页签有计时器、工作区顶部出现"会话 / 专注计时（大）"两条页签、聊天头部出现 🖼 按钮。三处都出现即通过。

### 15.3 后来的补丁：第一条命令先问清楚

写这一节时还没有命令行。卡 20 之后，陌生创作者的第一步可以是这样：

```
c-chat --validate-extension <包目录>
```

它不安装、不开窗口、不碰数据库，只回答“宿主会不会收这个包”——用的是安装器同一套 `Manifest::parse`，外加“声明的入口到底在不在文件夹里”。30 分钟路径的第一分钟，现在不用靠猜（详见 §32）。

## 16 卡 7：用户能自己装包了（`src-tauri/src/ext/install.rs`）

在此之前，装扩展的唯一办法是"把文件夹拷进 `<data root>/extensions/`"——这是开发者的路径，不是用户的路径。陌生人走不到那儿，所以"任何人的插件都能用"一直缺一扇门。

现在是三件事：

1. **`install_extension_zip(path, replace?)`**：选一个 `.zip`，宿主决定落什么。`replace` 只在用户对"覆盖旧副本"点过确认之后才为真。
2. **`extensions_dir()`** + 前端的"打开扩展目录"：想看包里到底有什么、想手动改，一步到位，不用教用户找 `%APPDATA%`。
3. **`ext_fingerprints` 终于有人写**（`kind='package'`）：装上时逐文件记 SHA-256，之后每次扫描比对。文件被换过就在扩展行下面说一句，但**不替代用户改开关**——自己更新包不是攻击。

校验链按顺序执行，任何一步失败都不落盘：

- **条目名**：`..`、绝对路径、`\`、`:`（盘符 / ADS）、`%`（编码写法）、控制字符、尾点或尾空格（Win32 会悄悄吃掉）、`CON`/`com1.txt` 这类设备名，一律拒；同一包内重名也拒。
- **条目类型**：符号链接与特殊文件（fifo/socket/device）一律拒。zip 里的 `lrwxrwxrwx` 是唯一能把包内文件指到包外的结构。
- **尺寸**：先看声明（单文件 16 MiB、总量 64 MiB、条目 4096），写入时再按实际字节数一遍——头部撒谎赢不了第二次。
- **位置**：`manifest.json` 必须在包根，或正好一层包裹目录下（那是 Explorer"压缩这个文件夹"的产物）；多包共存、藏得更深都拒。
- **内容**：清单必须解析通过，且每个声明的视图/逻辑入口都真的在包里。
- **落盘**：解到 `<root>/.staging-*`（点开头，扫描器不认），再 `rename` 成 `<root>/<id>`；覆盖时旧副本先挪到 `.trash-*`，rename 失败就挪回来。
- macOS 垃圾（`__MACOSX/`、`.DS_Store`）直接忽略：那是 Finder 的噪音，不是用户的意图。

12 条测试，其中一条把 vendor 进来的 400 条 traversal 向量逐条当**压缩包条目名**再跑一遍：每条都必须被拒，或者被接受后仍然老老实实落在包内——任何"逃出包外"都算失败。另一条把仓库里真发给陌生人的样例 `examples/cc.sample.notes/` 现压成 zip 走这扇门——样板过不了门，那就是门错了。

顺带修掉一个真 bug：`opener:default` 并不包含 `allow-open-path`，所以 `openPath` 一直没有权限，聊天里附件菜单的"打开文件夹"此前是静默失败的。现在 `capabilities/default.json` 显式加了 `opener:allow-open-path`。

## 17 权限清单去伪

清单从 8 项缩到 4 项，删掉 `render:custom_message`、`ui:chat-input-menu`、`native:fs`、`native:lib`。

理由和删 `ui:override` 是同一条：**清单是作者唯一会读的文档**。写着一个宿主永远不会兑现的名字，比不写更坏——作者照它设计功能，用户授权时以为买了那个能力，最后什么都没发生。

兼容性：清单请求这四个名字 → 解析期直接报 `unknown permission`；旧库里残留的 grant 行会被 `persist_manifest` 的剪枝逻辑清掉；`risk_of` 对未知仍然给 `Critical`（未知不因删除而变轻）。测试 `the_known_list_holds_only_permissions_that_do_something` 把长度锁在 4 并把五个名字逐个断言不存在，防止以后"顺手加回来"。

## 18 备份诚实

扩展自己的本地数据（`ext_kv`）**在 `.ccdata` 里**：数据备份打包的是整个账号目录，`data.db` 里就装着 `ext_kv`，恢复后原样回来。它不在 `.ccconfig`（设置包）里，因为那是格式白名单，加一张表就是格式变更（见 §13.4）。

真正不在备份里的是**扩展包本身**（`extensions/` 全局目录）：包是用户自己装的东西，几十兆的第三方代码不该跟着账号加密备份走。所以对话框写一行明话：

> 扩展自己存的数据跟着账号数据库一起备份；但扩展包本身不在备份里，换机后要把扩展重新装一遍。

这一行纠正了之前那句"扩展数据不在备份里"——那句话是错的，写错和不写一样伤口碑。
## 19 卡 8：实时信道（房间 + 帧 + 在场，`src-tauri/src/ext/channel.rs`）

这是平台一直缺的那个"口"。聊天能带文字，但一个要"活"的扩展——共享画板、不建服的联机大厅、在场点——需要的是另一种东西：数量多、体积小、**绝不能变成聊天气泡**的包。EasyTier 那类方案的诉求，本质就在这里；现在换成 C-Chat 自己的 P2P 走。

四条锁，写在代码里而不是写在文档里：

1. **只发给已经互相同意的朋友**：每一帧都走 `messaging::send_plugin_frame`，非好友在进程内就被拒，一个字节都不出。
2. **只属于它自己那个扩展**：线路类型是 `plugin:<ext_id>/frame` 与 `plugin:<ext_id>/presence`；接收端用**自己**的注册表查这个 id，停用、没授权、没声明这个房间，一律丢。
3. **不落库、不可回放、不排队**：入站在**持久化之前**拐走（不进 pipeline、不存行、不发光泡）；对方离线就失败，帧等一等就过期了，排队等于撒谎。
4. **有配额、有可见性**：每个"扩展+房间"每秒 30 帧出去；每个"扩展+对端"每秒 120 帧进来；本地没有视图打开的房间，收到也不收（没有画布可画，存着就是骗人）；发送端只发给**在场名单里确实在这个房间**的人。

**在场**是房间花名册：一个 `plugin:<ext_id>/presence` 小帧，说明"我开了哪几个房间"。视图开着时每 45 秒刷新，超过 120 秒没再说话就从名单里消失。没有它就只剩两个烂选择：要么广播给所有好友，要么第一个人永远等不到第二个人。

**清单新增字段**（`manifest_version` 仍是 2，可选）：

```json
"permissions": ["access:network"],
"realtime": { "rooms": ["lobby"] }
```

规则：房间名复用 id 规则（3–64、小写、`[a-z0-9._-]`、不以点结尾、不许 `..`），每包最多 4 个；声明了 `realtime` 却不在 `permissions` 里写 `access:network`，清单直接判错——不能让作者以为能开房、结果第一帧被拒。

**视图桥**（`ExtensionFrame`）：`cc:init` 多带一个 `rooms` 数组；视图发 `cc:net.join {rid, room}` / `cc:net.leave` / `cc:net.send {rid, room, payload}`，宿主回 `cc:net.result {rid, ok, reached?, error?}`；入站帧推成 `cc:net.event {room, from, payload, at}`。`from` 永远是**已认证的连接对端**，不是包里的自称。发送返回 `reached`，0 是错误（"房间没人"），不是静默成功。视图卸载时宿主自动 `leave` 它开过的房间。

**故意不做的**：帧不交给 wasm guest。带燃料、零 import 的 guest 撑不住 20 Hz，假装能撑是又一个兑现不了的承诺。低延迟的面是视图（HTML iframe 自己的 JS），guest 是慢脑子。另外没做：跨账号房间、房间服务器/中继、以及"四人 20 Hz 下加密开销到底够不够"的实测——后者是下一张卡的第一个问题。

**样例**：`examples/cc.sample.lobby/`（`id=cc.sample.lobby`，权限只有 `access:network`，房间 `lobby`，canvas 视图）。打开后画布上会显示朋友的鼠标点（颜色由 peer id 哈希决定，3 秒不动就消失），左上角写着当前有几个人在房间里。零构建，没有服务器，没有第三方。
## 20 卡 9：能力握手（"加载器"先说清自己能提供什么）

问题的原话是："要么有一个类似加载器的东西（一些提供针对游戏设计的工具，例如实时信道；另一些提供别的），要么把限制放宽点，让开发者自己写逻辑。"

裁决是先做前者，并且做成可验证的第一刀：`cc:init` 里带一句 `services: [...]`，说明**此刻**宿主会真的兑现哪些服务——因为它把"放宽"这件事变得安全：开发者需要的不是更少的锁，而是**更多可以调用的门**。

`services` 不是从清单抄名字，而是从用户**已经打开的授权**推出来的：

- `storage` —— 声明了 `storage` 且用户点了允许；
- `realtime` —— 声明了 `realtime.rooms` 且用户允许了 `access:network`。

没授权时列表是空的，视图可以据此降级（"这块功能需要你在设置里开一个开关"），而不是第一次调用就把红字糊到用户脸上。样例 `cc.sample.lobby` 已经这么做：`realtime` 不在列表里就不去 join，直接写"请在设置里允许网络访问"。

同时把 `send:messages` 从清单白名单里摘掉：宿主现在没有任何路径能把视图的文字发进聊天。权限表只剩三项（`storage`、`read:messages`、`access:network`），三项都真的有代码在后面。等哪天真接了 `chat` 服务，再加回来——顺序永远是"先有实现，后有名字"。

### 为什么另一条路（放宽限制、让开发者自己写逻辑）不走

视图里已经是完整的 HTML/JS：Canvas、WebGL、Web Worker、IndexedDB 都在。**"写逻辑"从来没被限制，被限制的是"能碰到什么"。**

放宽到进程、文件系统、原生库，等于把 C-Chat 变成"每个人都能往你电脑里塞一个任意程序"的软件——这正是 Electron 外壳（`方舟启动器` 那个包）和 `easytier/win` 驱动的问题。一个没有中心服务器的 IM 里，这类权限一旦给出去，删号和备份都救不回来。

真正该做的是把"门"一个个补上，每扇门带三件事：显式权限、配额、可见性（调用在界面上有痕迹）。候选清单按价值排：

1. `chat` 服务：视图请求发一条消息（权限 `send:messages`），限频、限长，消息带 `plugin:<id>/` 前缀，一眼看出是插件发的；
2. `files` 服务：只经宿主弹"另存为"对话框落盘，插件拿不到任意路径；
3. `http` 服务：宿主代理 GET，域名清单用户可见，按扩展限速计量；
4. `notify` / `clipboard`：小、便宜、真有用（计时器提醒、复制结果）。

`native:fs` / `native:lib` / 起进程：**永远不做**。需要这些的，应该是一个独立程序，通过本地接口连着 C-Chat，而不是住进它里面。

### 这一段的验证

- `cargo test`：167 项全过（`ext::` 83 项，含新增的服务握手测试：没授权 → 空；允许 storage → `["storage"]`；拒绝 → 又空；realtime 包在门没开时 → 空，开了 → `["realtime"]`）
- `tsc --noEmit` 零错误，`vite` 409.66 KB
- 权限表测试锁在 3 项，并把 `send:messages` 加进"不许出现"的名单
## 21 卡 10：`chat` 服务 —— 第一扇会写进聊天的门

`send:messages` 回到权限表了，因为背后真的有代码（`src-tauri/src/ext/chat.rs`）。这是平台第一次允许扩展**写进**聊天，所以四条锁一起上：

- **权限**：High 风险，默认 `ask`，不 `allow` 直接拒。视图在 `cc:init.services` 里先看到 `chat` 在不在，不在就别试。
- **归属写在正文里**：每条内容前缀 `〔扩展名〕`。不是新消息类型、不要渲染器，就是肉眼可见的来源。别人收到能一眼看出这是插件发的，不是你说的。
- **目标只有一个**：`chatId` / `chatType` 来自宿主给的帧上下文，后端再校验——私聊必须是已同意的好友（走 `messaging` 原有的 friend 检查），群聊必须是本账号真的在里面的那个 topic（`chat_id` 就是 topic，无法凭空发明）。所以侧栏里的视图没有会话可写，会拿到"这里没有打开会话"。
- **慢是设计**：两条消息之间 2 秒，每分钟 20 条，单条 500 字符。想高频刷新的，去用实时信道；那是为小包设计的，也不落库。

配额与统计：`ext::chat` 的桶按扩展 id 存，停用/卸载/切账号分别 `forget` / `forget_all`。每次成功发送写一条 `plugin_audit(action='chat:send')`。

桥协议：`cc:chat.send {rid, text}` → `cc:chat.result {rid, ok, id?, error?}`。`id` 是落库的消息行号，方便扩展自己引用。

### 21.1 顺手做的两件事

**清单报错说人话**：以前 `serde` 的原话（"expected value at line 3 column 12"）直接进 `fault_note`，作者只能猜。现在 `friendly_json_error` 把它翻成"清单里有这一版不认识的字段 `requires_mode`：删掉它，或检查拼写（第 3 行第 12 列）"这种可以照着改的句子，并且每一条都带行列位置。缺必填字段、类型写错、括号没配对各有各的话。校验类的报错（id 规则、容器、权限表）本来就带规则原文，没动。

**备份那句话是错的，改了**：`ext_kv` 一直在 `.ccdata` 里（备份打包整个账号目录，`data.db` 里就装着它）。之前对话框写"扩展数据不在备份里"是假的。改成："扩展自己存的数据跟着账号数据库一起备份；但扩展包本身（extensions 目录）不在备份里，换机后要重装一遍。"

### 21.2 没做的

真实双端实测没做：需要一个好友在线、一个在会话画布里打开视图，然后点"发送"。逻辑层有单元测试（限频、长度、清洗、归属），端到端得你回来看。

## 22 磨砂下的“小按钮”也玻璃了

用户真机点开设置时说：“磨砂情况下部分按钮不会有悬浮和磨砂质感。”这不是错觉，是材质系统漏了两层。

**第一层：没有类可用。** 材质的 `backdrop-filter` 只挂在 `.bubble` / `.input-field` / `.btn-primary` / `.btn-secondary` 上，而且只有它们带 hover。凡是**自己画边框、没挂 `btn-*` 类**的小控件——扩展页的权限三态按钮、设置里的材质选择卡——在磨砂模式下一直是实色，鼠标移上去也没反应。补两个“小控件”类：

- `.btn-chip`：权限三态这种成组小按钮，带 hover、禁用态。
- `.glass-option`：材质选择卡这种大一点的选项块，带 hover。

**第二层（真正的根因）：卡片不透明。** 设置页是 `.card`，而 `.card` 当年被定成“两种材质都不透明”。0.55 的白玻璃叠在纯白卡片上，物理上还是白 —— 所以卡片里的按钮**永远不可能有磨砂质感**，不管给它多少 `backdrop-filter`。这一层不解决，第一层做了等于没做（真机上“撤销 / 清除画布”就长这样）。

改法：磨砂模式下 `.card` 变成厚玻璃——`blur(18px) saturate(1.4)` + 72% 底色 + 亮边 + 大投影。卡片后面是模糊的 scrim 或页面底色，玻璃这才有东西可透。`.panel`（侧栏、顶栏这些贴边 chrome）仍然不透明，透了只会糊。

**悬浮态重新设计。** 原来 hover 是 `bg-surface-alt`（slate-50），放在白卡片上几乎看不见；磨砂版 hover 提亮到 0.85 白色，叠在白卡上同样看不出来。现在：

- 实色模式：hover 是 5% 黑（深色模式 8% 白），在任何底色上都看得见。
- 磨砂模式：底色 0.34 → 0.62、边框从亮白转成 18% 黑、加一层 0 3px 8px 投影。等于“玻璃被按亮了一档、还抬起来了一点”。
- 选中态（`data-selected='true'`）仍写在这之后，主色 0.14 + 主色边框，不被 hover 吃掉。

深色模式三个状态各有一份。小控件底色之所以压到 0.34 而不是 0.55：0.55 的白色叠在浅色卡片上就是白，看不出是玻璃。

范围判断：`w-11 h-6` 那种开关、纯图标按钮没有加。开关是“拨”，拨动本身就是反馈；图标按钮的反馈由 icon 变化承担。这一条是判断，不是定论——真机上觉得不够，把它们并进 `.btn-chip` 即可，改一处就生效。

验证方式：真机 release 截图 + 像素采样（悬浮前后同点取色），不靠眼睛猜。顺带记一条环境坑：本机 release 构建在内存吃紧时会以 `0xc0000409 STATUS_STACK_BUFFER_OVERRUN` 崩在 rustc 的 LTO 阶段，与代码无关；腾出内存重跑即可，不要改 LTO 配置去“绕过”。

## 23 权限分层：四档半径，一套默认

用户的原话：“磨砂情况下部分按钮没有悬浮……”之后紧跟一句“现在做权限分层”，再往后才把口径说清：**按“能碰多远”分档，每档对上真实产品里的一种授权**（手机里的“选一张照片 / 所有照片 / 所有文件访问”就是这套东西）。

### 23.1 为什么要分

改之前所有权限一个待遇：新装一律 `ask`。这带来两个具体毛病。

1. **`ask` 是个谎。** 宿主没有运行时提示，`ask` 和 `deny` 在运行时完全一样——都拦着。界面写“未决”，用户以为点了就能用，实际上点之前也是关着的。
2. **四行平铺没有阅读顺序。** 权限按字母序排列，`access:network` 排最前，`storage` 排最后。普通用户看到的是四个英文名 + 四个“未决”，没有任何一句话告诉他哪个是关键的。

分层同时解决这两件事：**档位给默认**（不用逐个点），**档位给顺序**（从“只碰自己”到“能对外”）。

### 23.2 四档

半径，不是动作。同一个接口可以落在不同档——`files` 就横跨 L2/L3/L4，因为它能伸到的距离完全不同。

| 档 | 一句话 | 默认 | 里面有什么（已定义） |
|---|---|---|---|
| L1 | 只碰自己 | allow | `storage`（128 KB 自有抽屉）· `notify`（只往外弹一条提示） |
| L2 | 只碰你点名的 | ask | `files:read:picked` · `files:write:picked` |
| L3 | 你的一整类 | ask | `files:read:common` · `files:write:common` · `clipboard:write`（卡 22 从 L2 挪上来）· `read:messages`（= `:text`）· `read:messages:text` · `read:messages:media` · `read:messages:custom` |
| L4 | 任何地方、对外 | deny | `files:read:any` · `files:write:any` · `clipboard:read` · `send:messages`（= `:text`）· `send:messages:text` · `send:messages:media` · `send:messages:custom` · `access:network` · `http` |

**已定义 20 项，已活 16 项**：`storage`(L1)、`notify`(L1)、`files:read:picked`(L2)、`files:write:picked`(L2)、`clipboard:write`(L3)、`files:read:common`(L3)、`files:write:common`(L3)、`read:messages`(L3)、`read:messages:text`(L3)、`read:messages:media`(L3)、`send:messages`(L4)、`send:messages:text`(L4)、`send:messages:media`(L4)、`access:network`(L4)、`http`(L4)、`clipboard:read`(L4)。其余 4 项只在阶梯表里（`permissions::DEFINED_PERMISSIONS`），不在可声明清单（`KNOWN_PERMISSIONS`）——**定义了但门没开的名字仍然会被清单校验拒掉**，这是卡 7 立下的规矩：清单只能写代码真兜得住的东西。阶梯比代码走得远一点，是为了门开时不用回头改策略。

`Layer` 枚举就叫 `L1..L4`，序列化成 `"l1".."l4"`；`layer_of()` 只认表里的名字，表外一律 `None`（fail closed）。

### 23.3 默认态与启用门槛

`default_state()` = L1 `allow`、L2/L3 `ask`、L4 `deny`。三个直接后果：

- 只声明 `storage` 的包，装上就能用（不必先点“允许”）。
- 声明了 `read:messages` 的包，启用会被拦住，报“先回答这些权限问题”；答完（允许或拒绝都算答）才放行。
- 声明了 `send:messages` / `access:network` 的包，默认就是关着的；用户想给才去给。这一步不需要“回答”，因为它已经不是问题了。

`ask` 仍然只在 L2/L3 出现，且仍然挡住启用——这正是它该做的事：**读类权限必须由人答一次**。

### 23.4 迁移 014：把旧库里的 `ask` 归位

旧库里存量行都是 `ask`。迁移 `014_permission_layers` 按新阶梯重贴标签：

- `send:messages` / `access:network` 的 `ask` → `deny`（L4）
- `storage` 的 `ask` → `allow`（L1）
- `read:messages` 的 `ask` 保持 `ask`（L3，真的还在等人答）

这一步**没有新授予任何运行时能力**：`ask` 本来也不允许任何东西，所以 `storage` 从 `ask` 变 `allow` 只是把“它一直能干的事”说出来，界面从此不再显示一行假的“未决”。

### 23.5 界面

- 权限区按 L1→L4 分组，每组一行标题 + 一句人话（“只在自己的小抽屉里做事，装好就能用，随时能关”）。
- 每张卡片右上角一个 **“细调”**，默认收起；有 `ask` 时自动展开（否则用户会被一个看不见的开关卡住启用）。收起时只显示每层的“几项 / 默认什么 / 改过几项”，展开后才是逐项三态。
- 三态颜色：**允许绿、未决黄、拒绝红**，但不再是三个常驻按钮。每一行右边一个小圆点，颜色就是这一项的答复；圆点本身是开关——点它才展开「允许 / 未决 / 拒绝」三个选项，选完自动收起。好处是默认状态下这一屏几乎全是留白和一句人话，只有需要改的那一项才长出按钮。
- 颜色只加在圆点和展开后的 `.btn-chip` 填充上，磨砂材质和 hover 规则不动——磨砂验收过的东西不为这次改回退。
- 文案同步改了两句原先在骗人的：`read:messages` 从“能收到新消息事件（还读不到历史）”改成“只能收到新消息事件，读不到历史记录”；`access:network` 补上“不能自己连外网”。

### 23.6 消息类型拆六项（已定义，未开放）

`read:messages` / `send:messages` 两个粗名字表达不了“只让它读文字、不给看图片”这种真实诉求。阶梯里拆成 `:text` / `:media` / `:custom` 各一份，旧名字保留为 `:text` 的等价写法（存量包和测试都在用旧名，不能一刀切）。四项新名字**现在不可声明**——`media` 依赖 `files:read:picked`，`custom` 依赖自定义消息协议（信封扩展字段、双方都装才渲染、没装显示占位卡、禁止伪装内置类型）。等门开了再从“未定义”翻成“可声明”，布局和文案不用再改。

### 23.7 两个顺手挖出来的坑

**坑一：带冒号的 i18n key 从来没生效过。** 权限名本身带冒号（`read:messages`），而 i18next 默认把冒号当命名空间分隔符——`t('extensions.permDesc.read:messages')` 永远查不到，之前那四行说明其实一直是空白，只是没人展开看过。现在用一张无冒号的别名表（`storage` / `readMessages` / `sendMessages` / `accessNetwork`）来定位，查不到的仍回落到“这个权限还没有说明”，不显示空白。

**坑二：启用被卡住时弹的是一句英文日志。** 后端返回 `answer these permission questions first (allow or deny): read:messages`，中文界面里直接弹出来。现在这一种错误在前端翻成人话（“先回答这几项权限（允许或拒绝），再启用：读新消息”），权限名用界面上的叫法。其它后端口径不动。

### 23.8 测试锁住的东西

- 每个已活权限必须有档，且档位与风险不自相矛盾（Low→L1、Medium→L3、High→L4）。
- 除 L1 外，任何已定义权限的默认态都不许是 `allow`。
- 已定义但未建的 16 个名字：有档、不可声明；且“已定义 = 已活 + 未建”的算术对得上。
- 迁移 014 的四行归位（含“读保持 ask”）。
- 只声明 `storage` 的包装上即可用（服务可见），`send:messages` / `access:network` 一装上就是 `deny`。
- 新装包的启用门槛只卡“黄”，不再把“已经默认拒绝的”算成待答。

## 24 卡 12：普通网页兼容层（`localStorage` 垫片）

评测标准只有一句话：**一个按浏览器习惯写死的网页，粘进扩展文件夹，能不能原样跑起来。**
拿一个现成的 HTML5 小游戏量了一下：纯 HTML5 + Canvas，存档、账号、令牌全在 `localStorage` 里，第一行就开始读。沙箱里的扩展是 opaque origin（`sandbox="allow-scripts"`，没有 `allow-same-origin`），`localStorage` 直接抛异常——于是每次启动都是新号。

这一卡只补这一块，不碰联机。

### 24.1 清单要先说

```json
{
  "permissions": ["storage"],
  "compat": ["localStorage"]
}
```

- `compat` 是**显式声明**，不声明就一点代码都不注入，HTML 原样发出去。
- 目前只认 `localStorage` 一个值；写别的（比如 `indexedDB`）在安装时就被拒，并列出宿主能提供的清单。
- `localStorage` 背后是扩展自己的存储抽屉（`ext_kv`），所以必须同时声明 `storage`；只写 `compat` 不写权限，安装时直接报错，不会给你一个“永远是空”的假存储。

### 24.2 宿主怎么注入

`ccasset` 协议在发 HTML 文档时（只对 `.html`/`.htm`，绝不改 `.js`/`.css`）：

1. 读出这个包当前抽屉里的**全部键值**，做成快照；
2. 把一段内联 `<script id="cc-compat-local-storage">` 插到 `<head>` 之后（没有 `head` 就 `<html>` 之后，再不行就 doctype 之后——**绝不放到 doctype 前面**，那会把页面打进 quirks 模式，布局全变）；
3. 快照跟着脚本文本一起走，所以页面**第一行**同步 `getItem` 就有值，不用等任何消息往返。

插入位置在宿主手里，不是在作者手里：顺序是被保证的，而不是被建议的。

### 24.3 垫片的行为

- `getItem` / `setItem` / `removeItem` / `clear` / `key` / `length` 全在，读写先落内存，再异步 `postMessage` 进抽屉——所以「写完立刻读」这种最普通的写法不会失效。
- 抽屉拒绝（配额满、权限被撤、包被停用）时，写失败不会静默：控制台一条中文警告，页面还能收到 `cc-storage-error` 事件，自己决定怎么提示。
- 键值里的 `</script>`、U+2028/U+2029 会被转义，一个值不可能提前关掉内联块。

### 24.4 配额放宽了一次

原来是“单值 16 KB、合计 64 KB”，装一份游戏 JSON 存档很容易顶到。现在 **单值 32 KB、合计 128 KB、键数仍 256**。界面上的“存储”一行同步改成 128 KB。超出仍按老规矩：写入被拒、旧值不动。

### 24.5 已知边界（不装作没有）

- **只有 `localStorage`**。`sessionStorage`、`indexedDB`、Cookie 都没有；真需要就写进 `compat` 的白名单，一版一版来。
- **没有网络**。网页里的 `fetch('/api/...')`、`new WebSocket(...)` 在扩展里没有宿主代理，也没有端口转发；要联机得走 `cc:net` 的房间，或者等专门的一扇门。
- **快照是请求那一刻的**。页面写入后如果立刻整页刷新，抽屉里的异步写可能还没落盘，刷新后读到的是上一版。正常“存了继续玩”的用法没有这个问题。
- 数据在 SQLite 里、跟着账号备份走，不在浏览器 profile 里——这是好事，但它也意味着**停用扩展不会清空数据**，要清得在设置里删。

### 24.6 测试锁住的东西

- 声明了 `compat` 的文档里，垫片出现在页面自己的第一个 `<script>` 之前；doctype 仍在第一位。
- 没声明的包，HTML **逐字节不变**。
- `.js` 资产无论声明与否都不被改写。
- 值里带 `</script><script>alert(1)</script>` 时只出现转义后的文本，不能逃出内联块。
- `compat` 的三种拒绝：未知值、重复值、没有 `storage` 权限。

### 24.7 真机验收时抓到的真 bug：`Arc<AppState>` 从来没被注册过

真机一打开页签，`ccasset` 回的是一行 `{"error":"disabled"}` —— 数据库里明明 `enabled`。
原因在 `main.rs`：只 `.manage(mgr)`（账号管理器），而协议处理和 `runtime.rs` 要的是 `Arc<AppState>`，`try_state` 一直取不到，`enabled` 闭包因此永远 `false`。也就是说**扩展视图从卡 5 起就没有真正显示过**，之前的验收只看到了设置里的卡片。
修法：`.manage(state.clone())` 一起注册；协议里取不到状态时打一条 error 日志，而不是安静地当成“停用”。
修完真机复验：页签能出画面、`localStorage` 垫片生效、加分写进 `ext_kv`、**重启应用后首行仍读到 3**。

## 25 卡 13：开发者工具 —— 让作者看得见自己在干什么

生态能不能长起来，不取决于门有多少扇，取决于**第一次写扩展的人能不能在十分钟内知道自己错在哪**。所以这一卡不新增任何能力，只补三件"开发者每天要用"的东西。

### 25.1 视图自己的日志（`cc:log`）

在此之前，视图的 `console.log` 落进一个没人打开的 iframe 控制台：作者看不见，用户更看不见。现在视图可以：

```js
parent.postMessage({ type: 'cc:log', level: 'info', text: '我的 view 走到了这里' }, '*');
```

宿主把这一行放进**这个包自己的**环形缓冲：每包最多 120 行、单行 500 字符（按字符，不按字节，中文不会半截）、换行压成空格（一行就是一行）。设置页每张卡片上多了一个"看它自己的日志"，随点随看，还能清空。

三条约束，都是为了不让一个调试工具变成攻击面：

- **只有启用的包能写**：后端先查 `plugins.state == 'enabled'`，否则静默丢弃——停用的包在屏幕上没有 frame，它的日志不该出现在别人笔记本里。
- **限频是滑窗**：每包每 60 秒最多 200 行，超了不写、计数，累计 50 行后补一句"（限频：又丢弃了 N 条）"，不让作者以为是自己的代码没跑。
- **不落库**：这是进程内的调试缓冲，重启即空。日志不是数据，别让人以为它在备份里。

### 25.2 存盘即见（`ext_stamp`）

改一行 HTML 要重启整个应用，这在 2026 年是不能接受的。做法是一个**目录指纹**：

- `ext::dev::signature(dir)` 递归走一遍包目录（深度 6，跳过 `.git`、`node_modules`、`target`、`dist`），把 `相对路径 + 大小 + mtime` 折成一个 16 位哈希；
- `ext_stamp(id)` 命令把它交给前端；`ExtensionFrame` 挂载后每 2.5 秒问一次，变了就把顶部飘出来一条"这个扩展的文件刚被改过 · 重新加载"；
- 点"重新加载"才真正 remount iframe（React 的 `key` 变化即重载，`ccasset` 会重新读盘）。

**故意不做自动刷新**：作者可能正在页面里打字、开着画布、连着房间，突然被刷新一次等于丢一次状态。提示条比"贴心"更重要。

**故意不上 file watcher**：每个打开的视图一根 watcher 线程，换来的只是"省 2.5 秒"，而目录 stat 本身几乎免费。等有人真的需要 100 ms 级刷新，再换成 `notify`。

### 25.3 脚手架：`tools/new-extension.mjs`

零依赖、单文件：

```
node tools/new-extension.mjs cc.my.tool --name 我的工具
```

生成 `manifest.json` + `index.html` + `README.md`，其中页面**已经接好了桥**：收 `cc:init` 显示"宿主给的服务"、按钮发 `cc:log`、按钮走 `cc:storage.set/get`、并 `cc:resize`。作者第一次启用就能看到日志出现在设置页，而不是先面对一个白板。脚本还会拒绝覆盖已有 `manifest.json`/`index.html` 的目录。

### 25.4 这一段的验证

- `cargo test`：**191 passed / 0 failed**（新增 7 条 `ext::dev`：环形上限、长文本截断与换行压平、未知级别回落 `info`、滑窗限频、被限频的行不涨缓冲、空 id/空行忽略、目录指纹在新文件/重写/`node_modules` 三种情况下各自的行为）
- `npx tsc --noEmit` 零错误；`npm run build` 通过（`index-*.js` 418.34 kB）
- 脚手架真跑：生成 `cc.demo.hello`，manifest 结构与 examples 一致

### 25.5 已知边界

- 日志是**拉取**的：打开面板读一次，不自动追。实时 tail 要等"日志流"需求真的出现。
- 没有 `console` 劫持：页面里写 `console.log` 仍然进 iframe 自己的控制台，要进宿主日志必须显式发 `cc:log`。注入一段改写 `console` 的脚本会破坏"文档逐字节不变"的承诺（§24.2），所以暂时不做。
- 热重载只看**文件指纹**，不看内容语义：git 切分支、格式化工具跑一遍都会触发提示，这是预期。
- 重启后日志为空、指纹基线重算，二者都不进备份。

---

## 26. 卡 14：注册表（声明式内容由宿主统一索引）

### 26.1 这一卡解决什么

到卡 13 为止，一个包能"声明"的东西里，只有视图会被宿主收进来（侧栏 / 页签 / 画布，宿主自己画标签、自己管切换）。房间不一样：`realtime.rooms` 从卡 8 起就是一棵字符串数组，宿主只在两个地方用它——校验"你有没有声明这个房间"，以及决定要不要给 `realtime` 服务。**房间对用户不可见**：一个包开了三个房间，用户只能靠包自己画的界面知道有这回事；包没画，就等于不存在。

注册表要做的就是把"声明"变成"被索引"：包只管说"我有哪些房间、叫什么、几个座"，宿主负责把它们排成一张表、给出状态、并且**只在真能进的时候才显示成能进**。

### 26.2 清单写法：两种拼法都收

```json
"realtime": {
  "rooms": [
    "lobby",
    { "id": "table.1", "title": "大厅一号桌", "max": 4 }
  ]
}
```

- 老写法（纯字符串）**一字不改**继续有效——注册表要是把已有的包写坏，它就不叫注册表。这种情况显示时用 id 当名字，座位数用默认 8。
- 新写法多两个可选字段：`title`（给人看的名字，留空则回落到 id）、`max`（座位数，省略 = 8）。
- 自定义 `Deserialize` 走 `#[serde(untagged)]`，所以两种形状在同一个数组里混着写也行（验收包里就是一个字符串 + 一个对象）。

### 26.3 拒绝在安装时，不在运行时

`room.id` 必须过 `valid_id`（3–64 位小写字母/数字/`.`/`-`/`_`，不含 `..`）。新增三条，全部在清单校验阶段给出人话：

| 情况 | 报错 |
| --- | --- |
| 同一个房间两种写法各来一次 | `` room `lobby` is declared twice `` |
| `max` 给了 1 或 33 | `` room `lobby` max is 33 (leave it out for 8, or use 2–32) `` |
| `title` 超过 40 字 | `` room `lobby` title is longer than 40 characters `` |
| 对象里写了不认识的键（如 `seats`） | serde 的 `unknown field`，被 `friendly_json_error` 翻成中文 |

1 个座不叫房间，33 个座叫服务器——这个宿主不是服务器，所以 32 是硬顶（`MAX_ROOM_SEATS`）。

### 26.4 宿主怎么呈现（`ext::RoomInfo`）

`ExtensionEntry` 多一个 `rooms: Vec<RoomInfo>`（原来的 `realtime: Vec<String>` 保留不动，兼容老前端）：

```rust
pub struct RoomInfo {
    pub id: String,
    pub title: String,     // 声明了 title 就用，否则 = id
    pub seats: u16,        // 声明了 max 就用，否则 = 8
    pub detailed: bool,    // 包是否给了 title/max（只用于展示）
    pub reachable: bool,   // 现在能不能进
    pub blocked: String,   // not-enabled / needs-network / ""
}
```

`reachable` 是这一卡的核心：房间能不能进，**不取决于清单怎么说，取决于用户怎么答**。

- 包没启用 → `blocked = "not-enabled"`
- 启用了但 `access:network` 不是 `allow` → `blocked = "needs-network"`
- 两者都成立 → `reachable = true`

设置页扩展卡片里多一行"联机房间"，每个房间一个胶囊：`大厅一号桌 · 4座`，不可进时整块变淡并补一句原因（`· 未启用` / `· 没答应走好友网络`）。用户在这里看到的和用户实际给过的授权永远一致——关掉网络，胶囊立刻灰掉；重新允许，立刻亮起来。

### 26.5 座位数是真的会数

只显示座位数不数，等于在骗人。`join` 现在先算一次当前房间里还有多少人：只看 `presence` 里 TTL 内、且确实声明在这个房间的 peer，满了就拒绝：

```
room `table.1` is full (4/4)
```

自己已经在这个房间时不再占座（重复 `join` 幂等）。用 TTL 而不是永久计数，是因为崩溃的 peer 不应该一直占着椅子。

### 26.6 这一段的验证

- `cargo test`：**193 passed / 0 failed**（新增 2 条：`rooms_accept_both_the_old_name_and_the_registry_object` 覆盖老字符串/新对象/空白 title 回落；`bad_rooms_are_rejected_at_install_time` 覆盖非法 id、两种写法重复、1 与 33 座、超长 title、未知键）
- `npx tsc --noEmit` 零错误；`npm run build` 通过
- 真机（`cc.rooms.demo`，一个字符串房间 + 一个 4 座对象房间）：
  1. 停用状态 → `lobby · 8座 · 未启用`、`大厅一号桌 · 4座 · 未启用`
  2. 点启用 → 两条都变成 `· 没答应走好友网络`
  3. 在权限里把"走好友网络"点允许 → 两条胶囊立刻变亮，原因消失
  4. 打开"房间演示"页签，宿主给的服务是 `realtime`；点"进 lobby"→ `{"type":"cc:net.result","rid":1,"ok":true}`
  5. 点"往 lobby 发一条横幅"→ `{"ok":false,"error":"nobody in this room right now"}`（单机没有好友在线，符合预期）

### 26.7 已知边界

- 注册表目前只在**设置页**里呈现。主界面还没有"有哪些房间开着"的常驻面板——那需要一个跨组件的房间入口，属于后续"钩子/呈现"的范围，不在这一卡里硬塞。
- 座位数只约束"本机视角下能进的房间"：这是个无中心服务器的 P2P 网络，没有权威裁判，两个 peer 同时按下"进"时可能都成功。注册表的承诺是"多数情况下不挤"，不是"分布式锁"。
- 注册表只收**房间**。命令、侧栏按钮、主题包还没有注册表——它们是同一套机制的下几刀：先把"声明 → 索引 → 呈现"这条路走通，再往上加第二类东西。

---

## 27. 卡 15：命令注册表（同一套机制的第二个抽屉）

### 27.1 为什么要再做一层

卡 14 把房间从"清单里的一句声明"变成了"卡片上的一行事实"。命令是同一个问题的第二个受害者：包在 `logic.commands` 里写了 `/echo`，宿主在编辑器的斜杠菜单里展示它，但**设置页里看不到**——用户没法回答"这个包装完到底往我的输入框里加了什么"。

所以这一卡不做新功能，只把已有的命令搬进索引：

```rust
pub struct CommandEntry {
    pub id: String,          // echo
    pub trigger: String,     // /echo —— 用户真正敲的字符串
    pub title: String,       // 回响
    pub description: String,
    pub reachable: bool,     // 现在敲了会不会有反应
    pub blocked: String,     // not-enabled / ""
}
```

`ExtensionEntry.commands` 与 `rooms` 并排：同一份扫描、同一次刷新、同一个"不骗人"的规矩。

### 27.2 `trigger` 是给用户看的，`id` 是给程序用的

清单里写的是 `id`，用户敲的是 `/echo`。让 UI 自己拼 `/` + id 看起来一样，但那等于把"命令怎么敲"这条规则复制到前端。注册表直接把 `trigger` 发出去，前端只负责显示：哪天命令前缀换了（`/` → `:`），改一处。

### 27.3 不可用只有一种原因，而且只有一种就够了

房间有两种关门理由（没启用、没答应走好友网络）。命令只有一种：**包没跑起来**。命令跑在 wasm 里，包停了 wasm 就不在，没有第三种可能。

顺带一个决定：**坏包不列命令**。清单解析失败或文件缺失的包，整个条目是 `ExtensionEntry::fault`——没有视图、没有权限、也没有命令。与其列一个永远只会失败的 `/echo`，不如承认这个包现在是坏的那一行。

### 27.4 标题有预算，在装的时候就把关

命令行和别的包的命令行、和权限开关挤在同一张卡片里。一段两百字的描述会把开关挤出屏幕，所以长度上限写进解析期校验，而不是渲染时截断：

- `MAX_COMMAND_TITLE = 40` 字符
- `MAX_COMMAND_DESC = 200` 字符

超了就是安装失败，报错指名是哪个命令、长了多少：

```
command `echo` title is too long (57 chars > 40)
```

按字符算而不是字节：中文标题按 40 个字算，不是 13 个。

### 27.5 这一段的验证

- `cargo test`：**196 passed / 0 failed**（新增 3 条：`commands_are_indexed_with_trigger_and_reachability` 覆盖索引 + 启用后变可达；`a_faulted_package_offers_no_commands_at_all` 覆盖坏包不列命令；`command_labels_have_a_one_line_budget` 覆盖标题/描述预算与纯空白标题）
- `npx tsc --noEmit` 零错误；`npm run build` 通过
- 设置页扩展卡片新增一行"命令"：`/echo · 回响`，包停用时整块变淡并补 `· 未启用`。原来"逻辑"那一行不再重复列命令，只列事件。

### 27.6 已知边界

- 命令只在**设置页**呈现，主界面没有"这个包提供了哪些命令"的入口——斜杠菜单已经够用，再加一个常驻面板是重复。
- 注册表不判断命令**能不能成功**：wasm 里怎么答是运行时的事，这里只回答"现在敲了会不会被送到包里去"。
- 第三类东西（侧栏按钮、主题包）还没进来。命令这一刀证明了机制可以复用：声明 → 索引（触发字符串 + 可达性 + 预算）→ 呈现（一行胶囊 + 原因）。下一刀照抄即可。

---

## 28. 卡 16：主题包（包只能改色，改不了材质）

### 28.1 为什么只给两个颜色

上一卡把材质收成了宿主自己的一套参数（`--glass-*`、`--wash-*`）。这一卡如果让包直接给 CSS，那套参数就白收了：包可以写 `body{display:none}` 藏掉一个权限开关，也可以把正文和背景调成同一个色。所以清单里只有两个字段：

```json
"theme": { "name": "海盐", "primary": "#0EA5A4", "accent": "#8B5CF6" }
```

- 只接受 `#RGB` / `#RRGGBB` 字面量。`rgb()`、命名色、`var()`、`url()`、带花括号的字符串，一律装的时候拒绝。
- 名字上限 16 字（它要塞进一个胶囊），空名回落成包名。
- 未知字段仍然是错误：想加 `css` 字段的包装不上去。

### 28.2 宿主做两件包做不了的事

**换写法。** 样式里到处是 `rgb(var(--color-primary) / 0.5)`，变量必须是 `47 109 246` 这种三元组。包写 `#2f6df6`，宿主转成三元组再发出去——包不需要知道变量是怎么拼的。

**保证不透明。** 模糊、透明度、阴影、泛光强度全部留在宿主手里。包换的只是“哪个色相”，不是“能不能看清”。

### 28.3 索引与呈现

```rust
pub struct ThemeInfo {
    pub name: String,
    pub primary: String,     // #rrggbb —— 画小圆点用
    pub primary_rgb: String, // 47 109 246 —— 直接喂给 CSS 变量
    pub reachable: bool,     // 包在跑才能穿
    pub blocked: String,     // not-enabled / ""
}
```

设置卡片里一行“主题包”：两个色点 + 名字 + `套用配色`。穿上之后 `App` 往 `<html>` 写两个 inline 变量（inline 赢过 `[data-theme]` 预设），取下时删掉，预设色立刻回来，不用重启。

三处诚实：

- 包停用 → 主题行变淡、按钮消失；停用那个正在穿的包，颜色同时取下（`toggle` 里同一个动作）。
- 选预设主题色 = 用户拿回笔，身上的包一起取下。
- 如果包被删了、或者升级后不再带主题，下次打开扩展列表会把身上的包摘掉——窗口不会一直穿着一个列表里查不到的颜色。

### 28.4 这一段的验证

- `cargo test`：**198 passed / 0 failed**（新增 2 条：`a_theme_pack_is_two_hex_colours_and_nothing_else` 覆盖大小写/三位写法/三元组转换，以及 `red`、`#12345`、`rgb(...)`、`var(...)`、`url(#x)`、注入串、超长名、`css` 未知字段全部被拒；`a_theme_pack_is_indexed_with_rgb_triplets_and_reachability` 覆盖索引、启用后变可达、没有主题的包没有这一行）
- `npx tsc --noEmit` 零错误；`npm run build` 通过
- 配色落地：用构建产物里的真 CSS 把 `--color-primary: 14 165 164` / `--color-accent: 139 92 246` 写进 `<html>`，泛光、自己的气泡、发送按钮、头像一起变青紫，卡片仍是实心白、气泡仍是玻璃——说明包换的是色相，材质一根没动

### 28.5 已知边界

- 旧写法只给两个颜色。想换字体、圆角、材质参数，这一版不给——那都是宿主测量过的可读性。
- 主题包不区分明暗两套：深色下的深浅由宿主用同一套色相自己算（`color-mix` / 透明度），包不参与。
- 一个窗口同时只穿一个包，没有“混搭”。

### 28.6 多预设主题画廊（2026-12，仍由宿主把关）

单个 `theme` 保留兼容；清单可以声明 `themes` 数组（最多 12 个），每个预设带稳定的 slug `id`：

```json
"themes": [
  { "id": "meteor", "name": "流星", "primary": "#10a37f", "accent": "#8ab4ff",
    "surface": "#0b0d10", "ink": "#e6e8eb", "backdrop": "meteor" }
]
```

- 仍然只有颜色和闭集夜空名字：`surface`/`ink` 必须成对，对比度低于 **4.5:1** 拒绝安装；`backdrop` 只认 `stars` / `meteor`；不能写 CSS。
- 宿主推导中性色板（`surface_alt`、次级文字、边框、`dark`），前端只负责把三元组写进 inline CSS 变量；夜空效果由宿主用 CSS 绘制（`html[data-backdrop]`，`prefers-reduced-motion` 时关闭动画），不拦截鼠标。
- 桥新增 `cc:theme.apply`（`preset` 或自定义颜色）与 `cc:theme.clear`，见 `docs/BRIDGE.md` 4.16；需要 `ui:theme` 授权。扩展卡片与 设置 → 外观 都列出可达预设，点一下套用、再点取下。
- 自带插件 `plugins/cc.themes`（主题工坊）：12 套预设（含 GPT 风格深色「流星」）+ 主色/点缀色/背景/文字滑杆，实时套用。
- 验证：`cargo test ext::` 191 passed / 0 failed；全量 `cargo test` 与 `npm run build` 见提交记录。

## 29. 卡 17：卸载（装得进来，也得走得出去）

### 29.1 缺口是代码自己承认的

`ext/dev.rs` 里那句注释一直挂在那里：*“There is no uninstall command yet; `ext_logs_clear` is the manual version.”* 用户能把 zip 装进来、能启用、能改权限、能套配色——但没有任何一条路把包拿走。删文件夹也不行：索引里留着一行动不了的记录，`ext_kv` 里留着一抽屉孤儿数据，`plugin_grants` 里留着一套已经无人认领的授权。

一条命令行不通，用户就会自己去删文件夹，然后得到一个更坏的状态。

### 29.2 一次卸载到底删了什么

删的顺序是有讲究的：**先放下运行时，再清记录，最后删文件夹**。

1. 运行时（`runtime::forget_at` / `channel::close_all` / `chat::forget` / `dev::forget`）：Windows 上文件夹删不掉的头号原因就是还有一个打开着的句柄；缓存实例、房间、每分钟配额、视图日志，一起放掉。
2. 记录四张表：`plugin_grants`、`ext_kv`、`ext_fingerprints`、`plugins`。
3. 文件夹 `root/<id>`。
4. 审计表 `plugin_audit` **不删**，追加一行 `uninstall`。审计的意义正是“这个东西存在过、做过什么”——把它的痕迹跟着包一起删掉，那张表就只剩讨好用户的记录了。

顺序反过来（先删文件夹）会留下一个中间态：目录已经没了，索引还在说它“已停用”。现在的顺序下，中途失败最坏是“记录已清、目录还在”——下次扫描看到一个没人索引的文件夹，安静、惰性，用户自己删掉即可，报错里也写明了路径。

### 29.3 三条拒绝

```rust
if !manifest::valid_id(id) { ... }            // 不拿没校验过的字符串拼路径
let entry = scan_at(...).find(|e| e.id == id)
    .ok_or(...)?;                            // 只删索引里真的列出来的包
if entry.state == "enabled" { ... }           // 跑着的包不删
```

- **id 必须过 `valid_id`。** 整个扩展代码里唯一一处 `remove_dir_all` 就在这里，`../x`、绝对路径、盘符，一律在这一行之前被挡掉。
- **只删宿主列过的包。** 不是“传进来的名字”，而是“这次扫描里确实存在的那个条目”。名字对不上就是 `no extension `cc.ghost``，不会顺手删掉旁边的 `keep.txt`。
- **启用中拒绝。** 删一个正在跑的包的文件夹，是和 guest 抢时间；拒绝一次、给一句话（“先停用再卸载”），比修一个“删了一半还能不能启动”的诡异状态便宜得多。
- 顺带一条：**符号链接按链接删。** 包目录如果是个 symlink，删的是链接本身而不是它指向的地方——那边可能是用户的任何目录，不归我们删。

### 29.4 UI：两次点击，不用弹窗

卡片底部一条细线，右下角一个安静的小字“卸载”。点一下，它变成一句说明加两个按钮：**“文件夹和它的存储一起删”** / `确认卸载` / `取消`。

不用 `confirm()` 弹窗，因为这句话本身就该出现在卡片上——用户正在看这个包的信息（版本、视图、权限），此刻告诉他“删的是什么”比一个只有“确定/取消”的模态框有用。后端仍然拒绝启用中的包，所以前端点确认时如果包还在跑，会先按顺序停用再删（停用成功才继续），失败就原样报错、列表刷新回真实状态。

主题包如果正穿着这个包，卸载时一起取下——和停用那条路一样。

### 29.5 这一段的验证

- `cargo test`：**201 passed / 0 failed**（新增 3 条）
  - `uninstalling_takes_the_folder_the_rows_and_the_drawer`：装一个带两个权限和一个抽屉条目的包，卸载后目录消失、`plugins` / `plugin_grants` / `ext_kv` / `ext_fingerprints` 全为 0、`plugin_audit` 里恰好一行 `uninstall`、列表为空
  - `a_running_package_is_refused_until_it_is_switched_off`：真 wasm 启用后卸载被拒（“switch the extension off”），目录还在；关掉之后同一次调用成功
  - `uninstall_only_deletes_a_folder_the_host_actually_listed`：`../cc.notes` 被 `valid_id` 挡住、`cc.ghost` 报“没有这个包”、同目录的 `keep.txt` 卸载后仍在
- `npx tsc --noEmit` 零错误；`npm run build` 通过（`index-2S9KS0H0.css` 46.15 kB / `index-CWtpeCLx.js` 420.93 kB）

### 29.6 已知边界

- 不回收 `plugin_audit`，也不提供“彻底抹掉这个包的一切痕迹”的开关。审计是宿主的账本，不是包的附属品。
- 卸载不可撤销，没有回收站（安装时替换旧版本用的 `trash` 是临时目录，不适用这里）。包本体还在用户自己的 zip 里，重装是唯一的路。
- 不删 `%TEMP%` 里的 `staging`/`trash` 残留——那些由安装流程自己收尾。

## 30. 卡 18：出口只有一道门（按域名放行、每次记账）

### 30.1 之前那扇门是画上去的

`permissions.rs` 的阶梯上一直挂着 `http`（L4，默认 `deny`），但 `KNOWN_PERMISSIONS` 里没有它——按这套代码自己的规矩，“没有代码背书的权限名不许声明”。所以清单里写 `http` 会直接被拒，包也从来没有真正的出口。

这一卡把那扇门造出来。名字用 `http`，不是 `BUILD_PLAN.md` 里写的 `net:request`：阶梯表已经给 `http` 留了位置，再造一个同义名字等于让两份词表各说各话。

### 30.2 清单：白名单就是权限的内容

```json
"permissions": ["http"],
"http": { "hosts": ["https://api.example.com", "127.0.0.1:8080"] }
```

两边缺一个都装不上：只要权限不要 hosts = 一扇没有边界的门；只要 hosts 不要权限 = 一个宿主永远不兑现的承诺。

条目解析（`parse_host_entry`）比一般 URL 校验严，因为这条字符串就是一条网络权限：

- 可以写 `http://` / `https://` 钉死协议，别的协议名直接拒。
- 不许带路径、查询、`user@`、片段——一条 host 规则就是一条 host 规则。
- `*.example.com` 只匹配子域，不匹配 `example.com` 自己；裸 `*`、`*.com` 这种“整个顶级域”一律拒。
- **IP 字面量和 `localhost` 必须带端口**（`127.0.0.1:8080`）。否则“允许 127.0.0.1”等于允许扫这台机器上的所有服务。
- 最多 8 条，单条 ≤ 253 字符，重复条目拒。

### 30.3 代理的拒绝顺序

`ext/net.rs::request` 在开 socket 之前依次问：

1. 包在跑吗（`enabled`）
2. 用户答应 `http` 了吗（L4，装机默认 `deny`）
3. 方法在 GET/POST/PUT/PATCH/DELETE 里吗
4. URL / body / header 在额度里吗（2048 / 256 KB / 16 个各 1 KB）
5. 协议是 http/https、host+port 命中白名单吗
6. 每分钟额度还有吗（60 次、16 MiB 响应）

两条设计上的硬规矩：

- **不跟跳转。** `Policy::none()` 写在客户端上，不是写在请求上——一个 `302` 到 `evil.example` 会让“一个域名”的白名单变成整个互联网，而那一跳发生在检查之后。
- **每次都记账，拒绝也记。** `plugin_audit` 里 action 叫 `net-request`，detail 是 `GET https://host/path -> 200, 1234 bytes, 87ms`。**查询串永远不写进日志**——webhook 把 token 放在那里，账本不该是泄密点。

响应最多留 1 MiB，多出来的丢掉并标 `truncated`；UTF-8 走 `body`，二进制走 `body_base64`，两个字段不会同时有值。

### 30.4 页面自己的网络被关掉了

光有白名单还不够：iframe 里 `fetch()` 一句就能绕过。所以 `ccasset` 协议现在给每份页面加一条 CSP：

```
connect-src 'none'; form-action 'none'; base-uri 'none';
```

`script-src` / `style-src` 仍然允许 inline（那是页面自己的代码，跑在不透明源里，摸不到宿主）。于是“出去的唯一方式”不是一句注释，而是浏览器强制的事实：`cc:http.request` → `ExtensionFrame` → `ext_http_request` → 代理。

### 30.5 卡片上看得见的东西

清单写了 hosts，设置页就多一行“联网”，把每条 host 原样打出来（`https://api.example.com`、`*.x.dev`、`127.0.0.1:8080`）。不可达只有两种原因，写在后面：`· 未启用` / `· 没答应联网`。

这一行的意义是**可核对的隐私承诺**：用户读到的域名，就是代理会放行的域名，没有第二处配置。

### 30.6 这一段的验证

- `cargo test`：**208 passed / 0 failed**（新增 7 条）
  - `an_allowed_host_is_reached_and_the_call_is_audited_without_its_query`：起一个真 TCP mock server，GET 拿到 200 与 body；服务器看到的请求行带查询串，**审计行不含**查询串
  - `a_host_outside_the_allowlist_is_refused_before_any_socket_opens`：`127.0.0.1:9` 不在白名单 → 拒绝并留痕
  - `the_grant_and_the_switch_are_both_required`：关着拒（“not enabled”）、开着但没授权也拒（“not granted”）
  - `methods_headers_and_schemes_have_a_closed_list`：TRACE / `ftp://` / `file://` 全拒；`Host:` 头属于宿主，不许包自己设
  - `a_redirect_is_returned_not_followed`：302 原样返回，不跟
  - `the_minute_budget_stops_the_sixty_first_call`：第 61 次被限流，`forget` 之后恢复
  - `the_csp_shuts_the_frames_own_network_and_leaves_its_code_alone`：CSP 里必须 `connect-src 'none'`
- `npx tsc --noEmit` 零错误；`npm run build` 通过（`index-CJnUAQsn.js` 422.57 kB）

### 30.7 已知边界

- **只有视图（iframe 页面）能调，wasm guest 还不能。** 沙箱的立场是“零 host import”，给 guest 加一个同步的 `net_request` 要改沙箱本身；这一卡先用 `cc_http.request` 这条已经存在的桥。`wit/plugin.wit` 里也还没有 net 接口。
- **没有流式、没有上传分片、没有 cookie jar。** 请求-响应一次搞定，最大响应 1 MiB，超了截断。
- **不跟跳转**，所以需要跳转的站点（很多短链）要包自己再发一次。
- `http://` 明文也放行（本机 mock、局域网 webhook 需要它）。要不要“只准 https”是下一张卡可以单独说的开关。



## 31. 卡 19：房间在会话里，账本在用户手里

### 31.1 起因

卡 14 把房间做成了注册表，卡 17 把卸载做成了默认动作，卡 18 把出口收成了一道门。三件事都对，但都住在**设置页**里。用户住在会话窗口里。

一句外部评审说得很准：*独家能力住在设置页 = 看不见等于不存在*。C-Chat 真正独家的东西是"你的扩展能通到朋友"（实时房间 + P2P），而它被折叠在两级点击之后。

### 31.2 房间进头部

`ChatWindow.tsx` 复用已有的 `listExtensions()` 结果，把"启用 **且** `reachable`"的房间展平成 `{ ext, room, view? }`，在画布按钮后渲染最多 **4 个** `◉ 房间名` 胶囊，`title` 是 `包名 · 房间标题 · N座`。

点击的行为分两种：

- 这个包有 `canvas` 容器视图 → `setCanvasPick('extId:viewId')` + 打开画布，房间就长在会话旁边；
- 没有 → 一条 toast（`extensions.roomNoCanvas`）。**不开一个空画布假装有内容。**

同时补了 `canvasPick` 与 `canvasShown = canvasViews.find(pick) ?? canvasViews[0]`，把画布面板原先硬编码 `canvasViews[0]` 的地方（`key`、`extensionId`、`viewId`、`src`、`title`、`rooms`、`services`）全部改成 `canvasShown`。这一改顺手修掉一个真 bug：点第二个画布视图时，iframe 的 `key` 没变，React 不会重挂，页面还是旧的那一个。

### 31.3 账本读回给人看

宿主一直在写 `plugin_audit`（安装、启用、停用、每一项授权、每一次 `net-request`），但那张表只有开发者用 DB 工具能看见。卡 19 把它读回来：

```rust
pub struct AuditLine { pub at: String, pub action: String, pub detail: String }
pub fn recent_audit(db, id, limit) -> Result<Vec<AuditLine>, String>
```

- `manifest::valid_id` 先校验 id（和别处同一把尺子）；
- `limit.clamp(1, 50)`——页面上是 5 行，接口不给人要 10 万行；
- `SELECT at, action, detail FROM plugin_audit WHERE plugin_id = ?1 ORDER BY id DESC LIMIT ?2`。

前端在卡片底部加一行安静的小字按钮「它最近做了什么 / 收起记录」，展开是等宽小字列表，空态写「还没有记录。它每次被允许或被拒绝，宿主都会记一行。」

**为什么是"最近"而不是"全部"**：审计表只增不删（卡 17 卸载时也保留），一屏塞不下全部，也不该让人在设置页里翻流水账。

### 31.4 这一段的验证

- `cargo test`：**209 passed / 0 failed**（新增 1 条）
  - `the_ledger_is_readable_newest_first_and_only_for_one_package`：新在前、只本包、`limit=0` 得 1 条、`limit=100000` 得 3 条、`../cc.notes` 被拒
- `npx tsc --noEmit` 零错误
- 真机：`D:\cchat-target\debug\main.exe`（78 MB）在验收环境 `CCHAT_HOME=%TEMP%\cchat-smoke-c10` 启动，窗口标题 `C-Chat`

### 31.5 已知边界

- **头部只放 4 个房间**。放 8 个就把会话标题挤没了；多出来的在设置页里仍然全在。
- **胶囊只说"有房间"，不说"有几个"。** 座数和标题在 `title` 里，鼠标停一下才看得到。
- 账本是**读**，不是导出。没有分页、没有筛选、没有 CSV——需要导出是另一件事。

## 32. 卡 20：把桥冻下来，把校验交给命令行

### 32.1 两张牌，一张是给作者的

卡 14–19 之后，宿主能做的事已经多到"看代码才知道"的程度：`cc:init`、`cc:storage.*`、`cc:net.*`、`cc:chat.*`、`cc:http.*`、`cc:log`、`cc:ready`、`cc:resize`。这些全散在 `ExtensionFrame.tsx` 的 if/else 里，靠注释说明。

对一个想写扩展的陌生人，这等于"你要么读我的 TSX，要么猜"。开放性不是功能数量，是**别人能不能只看一份文件就把事做成**。

### 32.2 `docs/BRIDGE.md`：写下来就是承诺

契约文件冻结 **v1**，内容包括：

- 传输（不透明源 iframe、`postMessage` + `'*'`、宿主按 `event.source` 认人）；
- 时序（载入 → `cc:init` → `cc:ready` → 请求 → 卸载自动 leave）；
- 两个方向的**每一条消息**、每个字段、每个可选性；
- 上限总表、权限与可达性对照；
- `rid` 规则、`error` 的语义；
- **§10 什么算破坏性变更**（改名/改形状/收紧上限/改拒绝前提/推新类型消息）；
- **§12 v1 明确不做**（wasm guest 无桥、无 DOM、无流式、无 cookie jar、无跨包消息）。

同时在 `cc:init` 里加了 `bridge: 1`（`ExtensionFrame.tsx` 的 `BRIDGE_VERSION`）。这是**加法**：老包忽略它，新包能据此降级。

判断标准写在文件开头：**"你写的包如果按这份文件跑不通，那是主机的 bug。"** 这句话是这份文件的全部价值。

### 32.3 `--validate-extension`：让拒绝发生在安装之前

```
c-chat --validate-extension <包目录> [--json] [--report <file>]
```

实现是 `ext/check.rs`，接在 `main()` 的最前面——**在任何窗口、数据库、单实例锁之前**就返回，所以它能在无头机器上跑，也能在应用已经开着的时候跑。

设计上的三个取舍：

1. **调用安装器同一套 `Manifest::parse`**，不重写一遍校验。校验器如果自己长出一套规则，它就会和安装器漂移，然后作者被两份互相矛盾的报告折磨。为此把 `install.rs` 的 `MAX_MANIFEST_BYTES` 从私有改成 `pub`，一个上限两个读的人。
2. **只读**。打开文件只读，不写包、不碰数据库。能改东西的校验器就是第二个安装器。
3. **只查清单证明不了的部分**：声明的入口在不在文件夹里、是不是符号链接（安装器拒绝符号链接）、主题色规范化后是什么、房间几座、`http.hosts` 到底几条。

输出给人看也给人读：

```
C-Chat extension check · /path/to/cc.notes
  cc.notes 1.0.0 (Notes)
  [ok] manifest parses: `cc.notes`
  [ok] 1 view entry present
  [ok] permissions: storage, http
  [ok] outbound hosts (1/8): https://api.example.com
verdict: the host would accept this package
```

退出码 `0 / 1 / 2`（收 / 拒 / 参数错）。`--json` 输出同一批事实（`ok` + `lines[].level`），**字段名同样是承诺**，构建脚本会读它。

Windows 上有一个真实的坑：release 版是 `windows_subsystem = "windows"` 的 GUI 程序，没有自己的控制台，`println!` 会掉进虚空——一个"跑完什么都不显示"的校验器比没有更糟。处理办法是 `AttachConsole(ATTACH_PARENT_PROCESS)` 挂回启动它的那个控制台（`kernel32`，不引新依赖），并且 `--report` 永远能落地成文件。

### 32.4 `host.min_version` 的诚实

它一直只是**声明**：`Manifest::parse` 校验它是合法 semver，然后没人再读它。卡 20 没有偷偷把它变成闸门——升级到 0.10 就把所有声明了 `min_version: 0.11` 的包锁在门外，不是"更安全"，是"更脆"。

校验器做的事是把它和当前版本比一下，然后说人话：

```
[note] asks for host >= 0.10.0 but this build is 0.9.0; the host does not refuse on this today
```

要让宿主真的据此拒绝，是另一张卡，需要先想清楚升级路径。

### 32.5 这一段的验证

`ext/check.rs` 自带 9 条测试：

- `a_complete_package_passes_and_names_its_parts`
- `a_missing_entry_is_the_installers_own_wording`
- `a_broken_manifest_stops_at_the_first_truth`
- `a_folder_that_is_not_a_package_is_refused_not_panicked`
- `a_symlinked_entry_is_refused_because_the_installer_refuses_it`（仅 unix）
- `the_cli_stays_silent_until_it_is_asked`（空参数 / `--minimized` / `--json` 单独出现都不能变成错误弹窗）
- `the_cli_reads_both_spellings_and_reports_the_verdict_in_its_exit_code`
- `a_validate_flag_without_a_folder_is_a_usage_error_not_a_window`
- `json_and_file_output_carry_the_same_verdict`

### 32.6 一次真实事故：Gitee 上的仓库曾经编不过

这一卡开工时，仓库是从 Gitee 全新克隆的。克隆下来 `cargo` 立刻会停在：

```
error[E0583]: file not found for module `net`
```

原因：卡 18 的 `ext/net.rs`（635 行）**从来没进过 git**。它在 Windows 工作区里存在，所以本机能编、能测、能推；但它一直是 untracked，`git push` 只推了 `mod net;` 这一行声明。

`git status` 里它躺在 `?? c-chat/src-tauri/src/ext/net.rs`，旁边是一堆同样没进仓库的私有笔记（`BUILD_PLAN.md` 等）。

补一个提交 `1d30b70 fix: track ext/net.rs, …` 之后，全新克隆才真的能编。**教训写在这里而不是 commit 消息里**：本机能编不等于仓库能编，"从零克隆一次"必须进每一张卡的验收清单。

### 32.7 已知边界

- **只校验文件夹，不校验 `.ccext` 压缩包。** zip 那条路有自己的安全检查（成员名、符号链接、体积），要复用得先把"读 zip 里的清单"从安装流程里拆出来，留到分发那一卡。
- **没有 mock 主机。** 仓库里没有模拟宿主这类东西（曾以为有），契约的自检靠"debug 版应用 + 最小包 + 存盘即见"。
- **契约只覆盖页面桥，不覆盖 wasm。** guest 是零 host import，`cc:*` 它一条也用不了。
- `--json` 的形状冻结了，但**没有版本号字段**。要改它，请同时给一个新字段而不是改旧的。

## 33. 卡 21：第一扇门 —— `notify`

### 33.1 为什么先开这一扇

三扇待开的门里，`notify` 最小、最常用、也最容易讲清楚风险：**它只往外出，不往回带**。弹一条系统通知，用户看一眼就没了——不写盘、不读回、别的程序也查不到。相比之下，`clipboard:write` 会把内容留在剪贴板里（任何程序都能读），`files:picked` 会碰到真实文件路径。所以顺序是：先让"最小的一扇"跑通，把写法立住，后两扇照着抄。

它同时回答了一个更值钱的问题：**一扇门怎么开才算开对了？** 后面两扇会完全照这个模板走。

### 33.2 四条锁

1. **权限 + 开关，两样都要。** `notify` 进了 `KNOWN_PERMISSIONS`（现在 6 项），风险等级 `Low`，梯子在 L1（自己的抽屉那一档，默认 `allow`）。但"默认为 allow"只对**已声明**它的包生效；包没声明就没有，包没启用就一律拒。
2. **标题不属于包。** 视图只能给正文，标题永远是包自己的名字。这条锁掉的是最容易想到的伪装：一条通知长得像"某人给你发了消息"、像 C-Chat 自己、或者像另一个扩展。
3. **一条不能变成一串。** 3 秒间隔、5 条/分钟、200 字。想说的长，请回你的视图里说。
4. **账本记数不记话。** 审计行写 `"12 chars shown as `闹钟便签`"`，不写正文。用户在通知里看到的那句话，宿主不该再留副本——这是和聊天那条 `chat:send` 故意不同的地方：聊天是聊天记录的一部分，通知不是。

### 33.3 落地的位置

- `src-tauri/src/ext/notify.rs`（新文件）：`prepare()` 负责清洗与标题，`take_slot()` 负责限额，`send()` 把两者串起来调 `tauri_plugin_notification`。拆成三段是为了**前两段能测**——通知本身要有桌面会话，规则不需要。
- `permissions/mod.rs`：`notify` 进 `KNOWN_PERMISSIONS`，`risk_of → Low`；守卫测试的清单长度从 5 改成 6。
- `ext/mod.rs`：`services_for` 在授权允许时给出 `notify`（`cc:init.services` 里就有它，视图可以据此降级）；停用和卸载都调 `notify::forget`。
- `commands/ext.rs` + `main.rs`：`ext_notify` 注册进 `generate_handler!`。
- 前端：`api.extNotify`、`ExtensionFrame` 的 `cc:notify` → `cc:notify.result`；文案 `permName.notify` / `permDesc.notify`（"弹一条系统通知"）。
- 桥接契约：`docs/BRIDGE.md` §4.8 加了这条消息，上限表和权限表同步。这是**加法**，`bridge` 仍然是 `1`。
- 样例：`examples/cc.sample.notify`（一个文本框 + 一个按钮 + 依赖 `services` 的降级提示），不依赖构建，30 秒能看懂门怎么用。

### 33.4 已知边界

- **没有点击回调。** 点通知只是把窗口带到前面（系统行为），扩展收不到"用户点了"。要做得对，得先有"扩展能开自己的窗口/页签"——那是另一张卡。
- **Windows 上要用户允许。** 系统层面关掉了通知，`show()` 会失败，视图会收到 `ok:false` 和系统给的理由；宿主不替系统做决定。
- **Linux 上可能默默无声。** 没有通知服务（headless、极简 WM）时会报错；VM 上的自动化验收因此只能验规则，不能验"真的弹出来了"。

### 33.5 这一段的验证（第一次在 Linux 上跑完整套）

这一卡顺便把"云主机能不能自己验收"这件事办成了。以前所有编译都回本机的 Windows 上做，云电脑只能写不能验；现在云主机装齐了 `rust 1.100` + `libwebkit2gtk-4.1-dev` 等系统库，能自己跑完整套：

- `cargo test`：**222 passed / 0 failed**，**0 警告**（卡 21 新增 4 条 notify 测试，另修了权限守卫测试里 `notify` 的"未实现"清单）
- `npx tsc --noEmit`：零错误
- `npm run build`：通过（`index-hthNOxbg.js` 424.97 kB）
- `main --validate-extension examples/cc.sample.notify` → 退出码 0；对着一个入口缺失/非法的包跑，退出码 1 并点名是哪一条
- 代价写在明处：**首次全量编译约 40 分钟**（2 核），之后增量 1 分钟左右；`/home/user/cc-target` 占了约 1 GB

**没有验的**：通知真的弹出来。云主机没有桌面会话，`show()` 只会在有桌面的机器上才有意义——这条留给真机。

踩到的一个坑也记下来：`generate_context!()` 要求 `../dist` 存在，云主机上没有前端产物时它会以 `proc macro panicked` 的形式报错，看起来像代码错。先 `npm run build` 再 `cargo test`。

## 34. 卡 22：第二扇门 —— `clipboard:write`

### 34.1 为什么它比 `notify` 危险得多

通知是"看一眼就没了"的东西：不写盘、不读回、别的程序也查不到。剪贴板正相反——**写进去的东西会一直躺在那儿，直到有人粘贴**，而且这台上任何程序都能读。最经典的坏事不是"多了一段字"，而是**静默换词**：用户复制一个收款地址，剪贴板里悄悄变成另一个；用户以为复制的是自己刚写的那行命令，粘进终端跑起来的是别人的。

所以这一扇门的重点不在"要不要允许"，而在**"允许之后怎么让它不能悄悄干坏事"**。

### 34.2 五条锁

1. **权限 + 开关，两样都要。** `clipboard:write` 进 `KNOWN_PERMISSIONS`（现 7 项），风险 `Medium`，梯子在 **L3**（"你的一整类"，默认 `ask`）。
2. **不是 L2，也不是 L1。** 这一条改过一次，原因是测试撞出来的：梯子守卫要求 `Medium` 只能落在 L3。想清楚之后这次"被测试逼着改"是对的——L2 是"你**点名**的那一个文件"，而剪贴板是"你**碰巧复制过的任何东西**"，是一整类，不是一个点。顺带留下一个刻意的不对称：**写**在 L3，**读**（`clipboard:read`）仍在 L4 且仍然关着——写是能被收回的一推，读是把用户复制过的东西看一遍，那是监视。
3. **每次都被看见。** 写成功时宿主在应用里弹一条提示：「扩展改写了剪贴板（N 字），60 秒后自动恢复」。静默换词之所以可怕，靠的就是没人知道它换过。
4. **60 秒自己收回，而且只收回自己的。** 到点后宿主再看一眼剪贴板：**只有内容仍然完全等于它写进去的那段**，才把原来的内容放回去；中间任何人（用户、别的包、别的程序）写过什么，就一概不动。再加一个全局版本号 `generation`，后写的覆盖先写的收回任务——两次写入不会互相踩。
5. **账本记字数，不记正文。** 审计行是 `"10 chars, taken back in 60s unless changed"`。写进剪贴板的话，别的程序能读，宿主自己没必要再存一份。

限额：**8000 字**（是粘贴，不是传文件）、**1 秒一条**、**10 次/分钟**；控制字符丢掉，换行和制表符保留，首尾空白裁掉。顺手关掉的还有"读"：没有 `cc:clipboard.get`，包永远不知道剪贴板里原来是什么。

### 34.3 落地的位置

- `src-tauri/src/ext/clipboard.rs`（新文件，约 380 行）：`Board` trait（`get`/`set`/`clear`）+ `System` 实现（`arboard`）+ `clean_text()` + `take_slot()` + `write()` + `should_take_back()` + `schedule_take_back()`。拆 trait 是为了**规则能在没有桌面会话的机器上测**，也为了测试不去碰跑测试那台机器的真剪贴板。
- `Cargo.toml`：`arboard = "3"`。纯 Rust，Linux 侧走 X11，不给构建再加一个系统库。
- `permissions/mod.rs`：`KNOWN` 加 `clipboard:write`、`risk_of → Medium`、`DEFINED` 里从 L2 挪到 L3；守卫测试长度 6 → 7。
- `ext/mod.rs`：`pub mod clipboard`；`services_for` 在授权允许时给出 `clipboard`；停用/卸载都调 `clipboard::forget`。`ext/runtime.rs` 的 `forget_all` 也带上它。
- `commands/ext.rs` + `main.rs`：`ext_clipboard_write` 返回字数（让前端能说"改了 N 字"），注册进 `generate_handler!`。
- 前端：`api.extClipboardWrite`、`ExtensionFrame` 的 `cc:clipboard.set` → `cc:clipboard.result`，成功后用全局 `showToast` 告诉用户；文案 `permName.clipboardWrite` =「改你的剪贴板」、`permDesc.clipboardWrite`、`extensions.clipboardWritten`。
- 桥接契约：`docs/BRIDGE.md` §4.9、上限表、权限表、`services` 列表。**加法**，`bridge` 仍然是 `1`。
- 样例：`examples/cc.sample.clipboard`（一个文本框 + 一个按钮 + 没授权时的降级提示），`main --validate-extension examples/cc.sample.clipboard` 退出码 0。

### 34.4 已知边界

- **看不见"谁在什么时候粘贴"。** 收回只是把旧内容放回去，包收不到任何回调，也拿不到用户是否粘贴过。
- **收回是"尽力而为"。** 平台剪贴板可能在宿主读它之前就已经被别的程序改过（比如剪贴板管理器）；那种情况下按设计**不收回**，宁可留一段包写的字，也不去覆盖别人的东西。
- **无桌面会话时写入直接失败。** 云主机上 `arboard` 拿不到 X11/Wayland，`cc:clipboard.set` 会回 `ok:false` 并带上系统的理由；规则部分不依赖它，所以测试照跑。
- **还没有"图片剪贴板"。** 只有文本。

### 34.5 这一段的验证

- `cargo test`：**228 passed / 0 failed**，**0 警告**（卡 22 新增 6 条：清洗、间隔、分钟上限、收回判据、替换/还原、以及一条真的走数据库的门禁测试）
- `npx tsc --noEmit`：零错误
- `npm run build`：通过（`index-eXaaSgfq.js` 425.98 kB）
- `main --validate-extension examples/cc.sample.clipboard` → 退出码 0，`[ok] permissions: clipboard:write`

**踩到的两个坑，都值得记**：

1. 云主机的**根文件系统被重置过一次**（`/home/user` 还在，`/usr` 回到了基础镜像）：链接时突然报 `unable to find library -lgdk-3 / -lwebkit2gtk-4.1`，看起来像代码坏了，其实是开发版系统库没了。把同一串 `apt-get install` 再装一遍即恢复，`/home/user/cc-target` 的缓存仍然有效，只重链不重编。
2. 门禁测试第一版写错了顺序：**启用**要求每个声明过的权限都已被回答（`allow` 或 `deny`），默认的 `ask` 不算回答，所以"先启用、再授权"会被 `answer these permission questions first` 挡下。正确顺序是**先答 `deny`、再启用、验拒绝、再改 `allow`、验写入**。这条规则本身是对的——没有运行时弹窗时，一个 `ask` 就是个谎。

## 35. 卡 23：第三扇门 —— `files:read:picked`

### 35.1 大东西不能整个给

"文件"是包能伸手碰到的东西里最大的一个。v2 从一开始就没打算给"一个文件夹"——给文件夹等于给路径，给路径等于给"我下次直接来"，那这扇门就再也关不上了。

所以这一扇门的形状是**句柄**，不是路径：

1. 包发 `cc:file.pick`，宿主弹**系统原生的选文件对话框**（不是网页里仿的），标题里写着是谁在问；
2. 用户选了，宿主把路径留在自己这边，只回 `handle`、文件名、大小；
3. 包拿 `handle` 发 `cc:file.read` 才读得到内容；
4. 包被关掉/卸载/应用重启，所有 handle 作废。

**包永远不会知道文件在哪。** 它没法"顺便读一下旁边那个"，也没法记住位置明天再来。

### 35.2 五条锁

1. **权限 + 开关 + 每一次选。** `files:read:picked` 进 `KNOWN_PERMISSIONS`（现 8 项），风险 `Medium`，梯子 **L2**（"只碰你点名的"）。但允许了这个权限，也只是"允许它来问你"；真正能读到什么，取决于用户当场选了什么。
2. **门禁在对话框之前。** 没允许的包连对话框都弹不出来——不能让一个包用"系统窗口"当骚扰手段。这一条在测试里是单独一条断言（`the_switch_and_the_grant_come_before_the_pick`）。
3. **16 个 handle、30 次读取/分钟、1 MiB 一次、8 MiB 一分钟。** 选的时候 >64 MiB 当场拒；读的时候 >1 MiB 拒。只认 UTF-8 文本，二进制给一句 `not a text file`。
4. **取消不是错误。** `ok:false, cancelled:true`，视图该安静。把"用户点了取消"当成失败弹红字，是最招人烦的界面错误之一。
5. **账本记字节数和文件名，不记内容。** `"2048 bytes from \`名单.csv\`"`——名字是为了让用户在审计列表里认出"它读的是哪一份"，内容是用户的东西，宿主不留。

### 35.3 顺带改了梯子的守卫（这次是规则错了，不是代码错了）

加这个权限时，原来的守卫红了：它要求 `(Low, L1)` / `(Medium, L3)` / `(High, L4)` 一一对应。可**风险**回答"多糟"，**档位**回答"多远"，这是两个轴，硬绑成一个双射是把两件事混成一件。最直接的证据就是 `files:read:picked`：它就该落在 L2，它的风险就是 Medium（读错一个文件不算灾难，也不算没事），可这个组合在原规则里根本不存在。

改成单向约束：**越往外，风险不许更低**。L1 ≥ Low、L2/L3 ≥ Medium、L4 ≥ High。改完 8 项全部通过，语义也比原来诚实——卡 22 那次"被测试逼着把 clipboard 从 L2 挪到 L3"其实是我把规则当成了物理定律，正确的做法是改规则。

### 35.4 落地的位置

- `src-tauri/src/ext/files.rs`（新文件，约 400 行）：`Shelf`（每个包一张，`handle → 路径/名字/大小`）+ `Meter`（30 次/分钟、8 MiB/分钟）+ `pick()` + `read()` + `forget()`/`forget_all()`。`describe()` 负责"能给视图看的那几个字段"，测试断言它的 JSON 里**不含路径**。
- `commands/ext.rs`：`ext_file_pick`（先 `check_door`，再 `spawn_blocking` 里跑 `blocking_pick_file`，避免在 UI 线程上开模态框）与 `ext_file_read`；两个都注册进 `main.rs`。
- `ext/mod.rs` / `ext/runtime.rs`：`services_for` 在允许时给出 `files`；停用、卸载、`forget_all` 都清句柄。
- 前端：`api.extFilePick` / `api.extFileRead`，`ExtensionFrame` 的 `cc:file.*` → `cc:file.result`；文案 `permName.filesReadPicked` =「读你选的文件」、`permDesc.filesReadPicked`。
- 桥接契约：`docs/BRIDGE.md` §4.10 + 上限表 + 权限表 + `services` 列表。**加法**，`bridge` 仍然是 `1`。
- 样例：`examples/cc.sample.fileread`（一个按钮 → 选文件 → 读前 2000 字），`main --validate-extension` 退出码 0。

### 35.5 这一段的验证

- `cargo test`：**235 passed / 0 failed**，**0 警告**（卡 23 新增 7 条：句柄不带路径、门禁先于对话框、未知句柄/目录、非文本、关包即失效、16 个上限、读取限频）
- `npx tsc --noEmit`：零错误；`npm run build`：通过
- `main --validate-extension examples/cc.sample.fileread` → 退出码 0

**踩到的坑**：测试第一版把六个用例都塞进同一个包 id，句柄表是进程级全局的，于是并行跑的时候互相把对方的 shelf 清空，`the_shelf_has_a_bottom` 单独跑过、一起跑就红。修法是每个用例用自己的包 id（`cc.files.<tag>`），`Drop` 里顺手 `forget`。教训很朴素：**全局状态 + 相同 key = 偶发红灯**，写第一版时就该分开。

**没验的**：真的弹出系统对话框。云主机没有桌面会话，`blocking_pick_file` 只能返回错误；对话框本身还是要到有桌面的机器上点一次。

## 36. 卡 24：第三扇门的另一半 —— `files:write:picked`

### 36.1 写比读多一个"会不会毁东西"

读错一个文件是麻烦，写错一个文件是损失。所以这一扇门在形状上和读完全对称（用户当场指定一个文件，包永远拿不到路径），但在每一处能收紧的地方都收紧了：

1. **位置由用户在「另存为」里选**，`suggestedName` 只是默认文件名（去掉斜杠和控制字符，≤80 字）。
2. **覆盖由系统问。** 目标已存在时，原生对话框先弹"要不要替换"——宿主动手时，用户已经答过一次了。宿主自己不偷偷覆盖任何东西，也不做"先备份再覆盖"这种自以为聪明的动作。
3. **原子落盘。** 先写同目录下的 `.<名字>.cc-tmp-<pid>`，再 `rename` 盖过去。中途崩掉只会留下旧文件，不会留下半截新文件；测试里专门断言临时文件不残留。
4. **拒绝三类目标**：目录、只读文件、**符号链接**（写穿软链接等于把内容写到用户没指的地方）。
5. **2 MB / 10 次每分钟。** 比读更紧：读一页和反复覆盖一个文件，不是同一种请求。
6. 记账 `"42 bytes into \`便签.txt\`"`，不记内容。

### 36.2 落地的位置

- `ext/files.rs` 扩写：`check_write_door()` + `save()` + 独立的写额度表（和读的额度分开记，互不挤占）。
- `commands/ext.rs`：`ext_file_save`（先 `check_write_door`，再在 `spawn_blocking` 里跑 `blocking_save_file`）。
- `permissions/mod.rs`：`files:write:picked` 进 `KNOWN`（现 9 项）、`Medium`、L2；"未实现"清单只剩 12 项，守卫长度 8 → 9。
- 前端：`api.extFileSave`、`ExtensionFrame` 的 `cc:file.save`；文案 `permName.filesWritePicked` =「往你选的位置写文件」。
- 桥接：`docs/BRIDGE.md` §4.11，上限表把"文件"拆成"文件读/文件写"两行。
- 样例：`examples/cc.sample.filesave`（文本框 + 「另存为…」+ 默认文件名），`--validate-extension` 退出码 0。

### 36.3 已知边界

- **不建目录、不改权限、不做"追加".** 目标目录不存在直接失败——创建目录是文件系统的另一整套语义（还有"建在哪"的歧义），这扇门不掺。
- **不做"覆盖前备份".** 备份文件名、备份放哪、留几份，都是产品决策；用户已经有系统级回收站/版本控制，宿主不替他决定。
- **取消仍然不是错误**：`ok:false, cancelled:true`。
- **磁盘满/只读盘** 只有系统给的错误原话，宿主不翻译。

### 36.4 这一段的验证

- `cargo test`：**239 passed / 0 failed**，**0 警告**（卡 24 新增 4 条：落盘且不残留临时文件、替换已有文件、拒绝目录与超长、写额度）
- `npx tsc --noEmit` 零错误；`npm run build` 通过（`index-BN-WStIA.js` 427.59 kB）
- `main --validate-extension examples/cc.sample.filesave` → 退出码 0

**没验的**：真的弹出「另存为」并覆盖成功。云主机没有桌面会话，这条和读那边的对话框一样，留到有桌面的机器上点一次。

### 36.5 三扇门到这里的状态

`notify`（卡 21）、`clipboard:write`（卡 22）、`files:read:picked`（卡 23）、`files:write:picked`（卡 24）——四扇都通了，`KNOWN_PERMISSIONS` 从 4 项长到 9 项。剩下 12 项仍只在阶梯表里：`files:*:common`（L3）、`read:messages:*` 子类型（L3）、`files:*:any` / `clipboard:read` / `send:messages:*` 子类型（L4）。

这些不是"没来得及"，是**故意没开**：它们的共同点是"不看用户指哪、直接给一整类或任何地方"。开它们的正确顺序是先有配额与审计之外的东西——比如按目录的规则、按会话的可见性——那是另一层设计，不该被"把清单填满"的冲动推着走。

## 37. 卡 25：一整个文件夹，但要用户一个个交

### 37.1 为什么这一张最难

前四扇门（notify / clipboard / picked read / picked write）都是"一次一件事"：一次通知、一次剪贴板写入、一个用户点名的文件。到了文件夹，"一次"就不成立了——包要列目录、要往下走、要反复读。而**只要包能说出一条路径，平台就开始为路径的每一种解释负责**：`..` 算不算？绝对路径算不算？相对路径里藏个软链接算不算？这一张卡的大部分力气花在这三个问号上。

### 37.2 四条锁

1. **权限只是"可以问"，用户交文件夹才叫"可以读"。** `files:read:common` 进 `KNOWN_PERMISSIONS`（现 10 项）、`Medium`、L3。但**允许了权限=什么都读不到**：还得在设置里把具体的文件夹一个个加进来（`extension_folders` 表，一行一个，最多 8 个）。这一条是这一卡的核心——权限回答"能不能问"，行回答"能读哪"。
2. **存的是真实路径，判的是前缀。** 加进来时 `canonicalize` 后存；每次请求都把它解出来再 `canonicalize`，并要求结果仍以这个根开头。`..`、绝对路径、指向外面的软链接，三种都在这一步被同一条规则挡住——比字符串比较可靠，也比黑名单干净。
3. **包只知道代号。** 行 id 映射成 `d1`、`d2`…；同一串代号换个包什么都不指（测试 `a_package_cannot_borrow_another_packages_folder`）。
4. **列与读都有界。** 一层最多 500 条、不列隐藏项、不列软链接；读只读纯文本 ≤1 MiB，和"你选的文件"共用每分钟 30 次 / 8 MiB 的额度——**阅读额度不因为来源不同而翻倍**。

### 37.3 顺手改了文件夹的生命周期（想清楚才改的）

句柄（卡 23）是"关掉就没"，因为它们是运行时状态。文件夹行是**用户的决定**，所以：**关掉扩展不清空**，只有**卸载**才删（`uninstall` 里 `folders::forget`）。关掉再打开，用户不用重新交一遍；但关着的时候照样读不到——`services_for` 与 `check_read_door` 都看开关。

### 37.4 落地的位置

- `db/mod.rs`：迁移 `015_extension_folders`（`id / plugin_id / folder / mode / added_at`，`UNIQUE(plugin_id, folder, mode)`）。
- `ext/folders.rs`（新文件，约 430 行）：`list` / `add` / `remove` / `list_dir` / `read_file`，以及 `resolve_inside()` 这个唯一的路由判定点。
- `commands/ext.rs`：`ext_folder_list` / `ext_folder_add`（原生目录选择器）/ `ext_folder_remove` / `ext_dir_list` / `ext_dir_read`。
- 前端：`api.extFolder*` + `FolderGrants.tsx`（只在权限为 `allow` 时出现在扩展卡片里：列表 + 「添加文件夹…」+「收回」）；`ExtensionFrame` 的 `cc:dir.*`。
- 桥接：`docs/BRIDGE.md` §4.12、上限表、权限表。**加法**，`bridge` 仍然是 `1`。
- 样例：`examples/cc.sample.folder`（代号输入框 + 列出 + 点开读），`--validate-extension` 退出码 0。

### 37.5 这一段的验证

- `cargo test`：**246 passed / 0 failed**，**0 警告**（卡 25 新增 7 条：权限不等于行、围栏挡住 `..`/绝对路径/穿越、软链接出不去、收回即失效、跨包借不到、8 个与 500 条的上限、开关与授权先于一切）
- `npx tsc --noEmit` 零错误；`npm run build` 通过
- `main --validate-extension examples/cc.sample.folder` → 退出码 0

**这轮又踩了一次同一个坑**：云主机的根文件系统第二次被重置，`-lgdk-3` 之类又消失了，重装系统库后缓存仍然有效。这条已经不算"意外"，而是这台机器的特性——**编译前先 `pkg-config --modversion webkit2gtk-4.1`**，比读一整屏链接错误便宜。

**没验的**：原生目录选择器真的弹出来、以及"用户在设置里交了一个文件夹之后样例包真的列出内容"——都要在有桌面的机器上点一遍。这一条现在有三处欠账（通知、两个对话框、目录选择器），该在回本地机那一次一起还。

### 37.6 门开到这里的样子

10 项可声明、11 项仍只在阶梯表里。剩下的是两类：**"任何地方"**（`files:*:any`、`clipboard:read`）和**"消息的细分"**（`read:messages:*`、`send:messages:*`）。前者的问题是"没有边界可画"，后者的问题是"要先有按会话的可见性规则"。两张都不是靠再加几行限额能答的，所以停在这里是对的：**平台的可信度不取决于清单有多长，而取决于已开的每一扇门都能说清边界在哪。**

### 38 卡 26：`files:write:common`——能改你交进来的文件夹

**一句话**：文件夹的授权不是"能看"就顺带"能改"。写入是另一把钥匙，而且是一格一格给的。

#### 38.1 为什么不是"读了就能写"

读一个文件夹的风险是"它看到了什么"，写一个文件夹的风险是"它能不能替你毁掉什么"。同一个目录，这两件事的后果不对称：看见一份合同和覆盖一份合同，不是同一个量级。所以 `files:read:common` 和 `files:write:common` 是两个独立的问题，用户答了一次不等于答了另一次。

#### 38.2 一行一个文件夹，`mode` 就地升级

不做第二张表。`extension_folders` 那一行多了一个 `mode`（`read` / `write`）：

- 用户先交 `~/文档` 只读，代号 `d1`；后来允许写入，**还是 `d1`**，只是那一行从 `read` 变成 `write`。
- 包里不会出现"同一个文件夹两个代号"，用户也不会看到两行同一个路径。
- **降级不做**：`write → read` 被拒绝（`this folder is already writable; take it back first`）。理由很直白——降级是"悄悄收窄"，用户会以为它还读得到。要收窄就「收回」，再交一次只读。**能一眼看懂的权限变化，比能精确表达的变化更值钱。**

升级的动作本身要有"人说的那一句"：前端不直接改行，而是再弹一次原生目录选择器，让用户**把同一个文件夹再选一遍**；选的不是同一个就报 `that is a different folder`。这样"允许写入"永远是一次亲手确认，而不是一个开关。

#### 38.3 `write_file` 的五道关

1. **开关**：包已启用 + `files:write:common` 是 `allow`。
2. **行**：那个代号对应的行必须是 `write`，否则 `that folder was handed over read-only`。
3. **围栏**：解析**父目录**（允许新建文件），每一步都必须落在文件夹内；目标若是目录、软链接、只读文件，拒绝。
4. **体量**：只写文本，≤ 2 MiB。
5. **频率**：和"另存为"共用 10 次/分钟（`ext::files::mint_write`），写入字节也进同一份额度。

落盘是**同目录临时文件 + rename**（`.<name>.cc-tmp-<pid>`）。中途崩，旧文件依然完整；失败时临时文件会被清掉。审计只记"多少字节写进了哪个文件名"，不记内容。

#### 38.4 落地的位置

- `ext/folders.rs`：`check_write_door`、`add` 的升级语义、`write_file`、`MAX_WRITE_BYTES`。
- `ext/files.rs`：`meter_write`（对 `folders` 公开的额度入口）。
- `permissions/mod.rs`：`KNOWN_PERMISSIONS` 10 → **11**，`files:write:common` 从"未实现"数组移出，风险仍是 Medium。
- `commands/ext.rs`：`ext_dir_write`、`ext_folder_make_writable`（重选同一文件夹）；`main.rs` 注册。
- 前端：`api.extDirWrite` / `api.extFolderMakeWritable`；`ExtensionFrame` 的 `cc:dir.write`；`FolderGrants` 每行加「只读 / 可写」标记与「允许写入」，写门关着时按钮不出现。
- 桥接：`docs/BRIDGE.md` §4.13。**加法**，`bridge` 仍然是 `1`。
- 样例：`examples/cc.sample.folderwrite`（列出 → 在 `d1` 里写一个 `note-<时间>.txt` → 读回）。

#### 38.5 这一段的验证

- `cargo test`：**248 passed / 0 failed / 0 警告**（卡 26 新增 2 条：同一行升级且不重复、升级后能写且不留临时文件；写入遵守同一道围栏，空路径/目录路径/超长一律不落盘）
- `npx tsc --noEmit` 零错误；`npm run build` 通过
- `main --validate-extension examples/cc.sample.folderwrite` → 退出码 0

#### 38.6 门开到这里的样子

11 项可声明、10 项仍只在阶梯表里。文件这一侧**到顶了**：再往外只剩 `files:*:any`（"任何地方"），那要的不是限额，而是一个"用户凭什么信任一个不需要边界的包"的答案。所以文件这条线在这里收口，下一张卡转去消息的细分。

### 39 卡 27：`read:messages:text`——把屏幕上的这段对话借给它看

**一句话**：扩展第一次能读到消息内容，但只读到"你此刻打开的这个会话里的文字"。

#### 39.1 为什么先做文字，且只做当前会话

「读消息」听起来是一个权限，实际是三个不同的东西：读**当前会话**、读**任意会话的历史**、读**所有会话的检索**。第三个是整本聊天记录的导出，第二个是"翻别人抽屉"，第一个才是一个侧边栏工具真正需要的：它就在这段话旁边。

所以这一卡只开最小的那一个：**宿主告诉它当前会话是哪个，它不能自己挑**。`chat::send` 早就是这么做的，这一卡把同一个判断抄了一遍而不是抽成公共函数——两扇门的边界各自独立，改一扇不会悄悄改另一扇。

#### 39.2 旧名字不是新名字的别名

阶梯表里写着 `read:messages`（= `:text`），那是**声明层的等价**：存量包不需要改名才能继续装。但语义上两者不是一回事——`read:messages` 从卡 4 起就承诺"只收 `message:new` 事件，读不到历史记录"，界面上也是这么写的。

如果直接让旧名打开历史，所有当年点了"允许"的用户会在不知情的情况下多授权一件事。所以 `read:messages:text` 是一个**独立的问题**，用户要重新答。`permissions::tests` 里那条守卫测试也据此把两者分开列。

#### 39.3 窗口的尺寸

| 项 | 值 | 为什么 |
|---|---|---|
| 条数 | 最新 **30** | 侧边栏再长也看不完；再多就是第二客户端 |
| 合计 | **4000 字** | 一屏能读完的量，也是"不是数据集"的边界 |
| 单条 | **1000 字** | 发送侧本来限 500，这里防的是导入或历史行 |
| 频率 | **1 秒一次 / 10 次每分钟** | 循环拉取没有意义，人也不会滚这么快 |

返回按时间正序，`from` 是显示名（自己写的记作 `我`），没有 peer id——视图拿不到任何一个可以拿去寻址的标识。

#### 39.4 落地的位置

- `ext/messages.rs`（新文件，约 360 行）：`read`、`check_door`、`check_conversation`、`clip`、三条测试。
- `ext/mod.rs`：`services_for` 增 `messages`；开关与卸载时 `messages::forget`。
- `permissions/mod.rs`：`KNOWN_PERMISSIONS` 11 → **12**，`read:messages:text` 从"未实现"移出，风险 Medium。
- `commands/ext.rs`：`ext_messages_read`；`main.rs` 注册。
- 前端：`api.extMessagesRead`；`ExtensionFrame` 的 `cc:messages.read` → `cc:messages.result`；权限文案 `readMessagesText`。
- 桥接：`docs/BRIDGE.md` §4.14。**加法**，`bridge` 仍然是 `1`。
- 样例：`examples/cc.sample.reader`（一个按钮，列出当前会话最近的文字）。

#### 39.5 这一段的验证

- `cargo test`：**251 passed / 0 failed / 0 警告**（卡 27 新增 3 条：只给本会话的文字、图片与别的会话看不到；旧权限名不打开历史；30 条与 4000 字的窗口、撤回行不可见、关掉即失效）
- `npx tsc --noEmit` 零错误；`npm run build` 通过
- `main --validate-extension examples/cc.sample.reader` → 退出码 0

#### 39.6 门开到这里的样子

12 项可声明、9 项仍只在阶梯表里。文件这条线收口了，消息这条线还剩两类：**媒体的细分**（`read:messages:media` 要接 `files:read:picked` 那套句柄，否则"读图"等于把图片路径交出去）和**发送的细分**（`send:messages:*`，要先回答"为什么让一个包发图片"）。这两类都不是加限额能答的，所以停在这里。

### 40 卡 28：`read:messages:media`——看聊天里已经画出来的那几张图

**一句话**：它能看见这个会话里出现过的图片缩略图，看不见原图，也读不到任何文件内容。

#### 40.1 为什么是缩略图，不是文件

"让扩展显示聊天里的图片"有两种做法：

1. 把文件路径或文件句柄交给它，它自己读原图；
2. 把聊天窗口**已经画出来的那张缩略图**交给它。

第一种其实是把 `files:read:picked` 偷偷塞进 `read:messages:media`，用户没机会拒绝，而且路径一旦给出，包的权限就从"看这段聊天"变成"读这台机器上某些文件"。第二种的能力上限被聊天记录本身框死：缩略图是接收时就被限到 64 KiB base64 的东西，存进库的也就这么多。

所以这里只给缩略图。原图的路仍然只有一条——用户自己用 `cc:file.pick` 选文件。

#### 40.2 文件消息只给名字

`kind = 'file'` 的条目 `thumb` 恒为 `null`。理由：对任意字节做预览是另一个承诺，而"这段时间里有人发了个 PDF，叫这个名字"已经够侧边栏用了。

#### 40.3 窗口

| 项 | 值 |
|---|---|
| 条数 | 最新 **20** 条媒体消息 |
| 缩略图总量 | **256 KiB** base64 / 次 |
| 单张 | 沿用库里的 **64 KiB** 上限 |
| 频率 | 与文字读取共用 1 秒 / 10 次每分钟 |

#### 40.4 落地的位置

- `ext/messages.rs`：`ReadMedia`、`check_media_door`、`read_media`、`MAX_MEDIA` / `MAX_MEDIA_B64`。
- `ext/mod.rs`：`services_for` 里 `read:messages:media` 也点亮 `messages`。
- `permissions/mod.rs`：`KNOWN_PERMISSIONS` 12 → **13**，从"未实现"移出，风险 Medium。
- `commands/ext.rs`：`ext_messages_media`；`main.rs` 注册。
- 前端：`api.extMessagesMedia`；`cc:messages.media` → `cc:messages.result`（`media` 字段）；权限文案 `readMessagesMedia`。
- 桥接：`docs/BRIDGE.md` §4.15。**加法**，`bridge` 仍然是 `1`。
- 样例：`examples/cc.sample.gallery`（一排缩略图 + 文件名）。

#### 40.5 这一段的验证

- `cargo test`：**252 passed / 0 failed / 0 警告**（卡 28 新增 1 条：文字权限不打开图片、文件不给缩略图、新到旧排序、无缩略图的图仍是条目）
- `npx tsc --noEmit` 零错误；`npm run build` 通过
- `main --validate-extension examples/cc.sample.gallery` → 退出码 0

#### 40.6 门开到这里的样子

13 项可声明、8 项仍只在阶梯表里。剩下的是**发送的细分**（`send:messages:{text,media,custom}`）、**"任何地方"**（`files:*:any`、`clipboard:read`）和**自定义消息**（`read:messages:custom`）。发送的细分其实是"承认已经有的能力并给它一个更小的名字"，值得做；自定义消息要先有信封协议。下一张做 `send:messages:text`。

### 41 卡 29：`send:messages:text`——给已经有的能力一个更准的名字

**一句话**：`cc:chat.send` 一直只能发一行文字。那就让清单也能这么写。

#### 41.1 为什么不是新能力

`send:messages` 从卡 6 起的行为是固定的：一行文字、带扩展名、500 字、2 秒间隔、20 条/分钟、只能发到视图所在的会话。它从来没有发过图片，也没发过文件。名字比能力宽，用户读到的承诺就比事实大——所以补一个 `send:messages:text`，把"只发文字"写进名字里。

#### 41.2 两个名字，一套判断

- `ext::chat::check_service`：`send:messages:text` 或 `send:messages` 任一为 `allow` 就开门。
- `ext::mod::services_for`：同上，任一为 `allow` 就点亮 `chat`。
- 拒绝时的错误改成新名字（`permission `send:messages:text` is not allowed`），因为新包看到的就是它。

旧名字不删：存量包和大量测试都在用，而且旧名**不比新名宽**——不存在"降级"或"暗中扩权"。这一点和卡 27 的 `read:messages` 正好相反：那一个旧名比新名窄（只承诺事件），所以不能互换；这一个旧名和新名一样宽，所以可以并存。

#### 41.3 落地的位置

- `ext/chat.rs`：`check_service` 认两个名字。
- `ext/mod.rs`：`services_for` 同上；`services_report_what_the_user_actually_opened` 补了一段"只声明 `:text` 也能点亮 chat"。
- `permissions/mod.rs`：`KNOWN_PERMISSIONS` 13 → **14**，`send:messages:text` 从"未实现"移出，风险 **High**（L4 的下限）。
- 前端：权限文案 `sendMessagesText`。
- 桥接：`docs/BRIDGE.md` §4.14.1。**加法**，`bridge` 仍然是 `1`。
- 样例不需要新的：`cc:chat.send` 的用法没变。

#### 41.4 这一段的验证

- `cargo test`：**252 passed / 0 failed / 0 警告**（卡 29 把 `services` 那条测试扩成三段：拒绝时为空的 `services`、允许后点亮 `chat`）
- `npx tsc --noEmit` 零错误；`npm run build` 通过

#### 41.5 门开到这里的样子

14 项可声明、7 项仍只在阶梯表里。剩下的是**媒体与自定义的发送**（`send:messages:media` / `:custom`，要先回答"为什么让一个包发图片"和"自定义信封长什么样"）、**自定义的读取**（`read:messages:custom`）、**"任何地方"**（`files:*:any`、`clipboard:read`）。

到这里，平台里"能装、能读、能写、能发"的每一件事都有了一个说得出边界、且边界不宽于事实的名字。下一张要跨过的是"任何地方"，而它不是一个限额问题。

### 42 卡 30：`clipboard:read`——一次一票，读完作废

**一句话**：读剪贴板这件事，权限只让它"能问"，真正的许可是用户按的那一下，而且只管一次。

#### 42.1 为什么不能做成常开

剪贴板是一个人最容易泄密的地方：密码、验证码、地址、别人的手机号、刚复制的病历。常开的读权限等于"从此你复制的每一样东西都可能被它看见"，而用户在两年前点过一次"允许"。这样的权限即使写着默认 `ask`，实际也是不诚实的。

所以这一扇门拆成了两半：

- **权限 `clipboard:read`**：让包可以在清单里声明"我需要读剪贴板"，让设置在启用前问一次。它本身**不产生任何读取能力**。
- **票**：用户在设置里按「允许读一次」，生成一张 **60 秒、只能用一次** 的票。`cc:clipboard.get` 花掉它，第二次没有票。

#### 42.2 三个细节

1. **拒绝不动票。** 顺序是"开关 → 权限 → 票 → 板"。权限没答 `allow` 时连票都不查，所以用户先前那一按不会因为一次被拒的调用而白白消耗。
2. **票在读之前就花掉。** `read` 先把票删掉再碰剪贴板，这样即使读的过程中出事，也不会留下"还能再读一次"的窗口。
3. **截断不报错。** 超过 8000 字取前 8000 字并置 `truncated`，账本记 `8000 chars`——不记内容，也不让一次长复制变成一次失败。

#### 42.3 落地的位置

- `ext/clipboard.rs`：`READ_TICKET`、`mint_read`、`ReadOut`、`read`、`forget` 里清票。
- `ext/mod.rs`：`services_for` 里 `clipboard:read` 也点亮 `clipboard`。
- `permissions/mod.rs`：`KNOWN_PERMISSIONS` 14 → **15**，`clipboard:read` 从"未实现"移出，风险 **High**。
- `commands/ext.rs`：`ext_clipboard_allow_read`（mint，返回秒数）、`ext_clipboard_read`（花票）；`main.rs` 注册。
- 前端：`ClipboardGrant.tsx`（只在权限为 `allow` 时出现：一个按钮 + 倒计时）；`api.extClipboardAllowRead` / `extClipboardRead`；`cc:clipboard.get` 走已有的 `cc:clipboard.result`。
- 桥接：`docs/BRIDGE.md` §4.12.1。**加法**，`bridge` 仍然是 `1`。
- 样例：`examples/cc.sample.clipread`。

#### 42.4 这一段的验证

- `cargo test`：**253 passed / 0 failed / 0 警告**（卡 30 新增 1 条：拒绝不动票、没票不读、一票一读、过期票不算票、超长截断且账本只记字数）
- `npx tsc --noEmit` 零错误；`npm run build` 通过
- `main --validate-extension examples/cc.sample.clipread` → 退出码 0

**没验的**：真机上点「允许读一次」之后真的读到系统剪贴板——云主机没有桌面会话，`arboard` 只能报"不可用"。这条和前面四项欠账一起，回本地机时验。

#### 42.5 门开到这里的样子

15 项可声明、6 项仍只在阶梯表里：`read:messages:custom`、`send:messages:{media,custom}`、`files:read:any`、`files:write:any`。

剩下的三类里，`files:*:any` 是唯一一类**没有边界可画**的：它要的不是限额，是"用户凭什么信任一个拒绝说清范围的包"。这一卡的答案是"不信"——文件这一侧到此为止，想碰具体文件就让人选、让人交文件夹。自定义消息则要先有信封协议（卡 22 之后一直记着的那件事），不是加一行权限能到的。

### 43 卡 31：`send:messages:media`——把用户选的那张图发出去

**一句话**：扩展能往会话里发图片了，但图片来源只能是用户在系统对话框里亲手选中的那一张。

#### 43.1 为什么必须从"选中的文件"起步

如果允许包自己带路径，发图就等于把 `files:read:any` 混进来了——包可以说"我只是想发图"，然后把任意文件发出去。所以这条路的入口是**已有的句柄**：`cc:file.pick` 让用户选，句柄只在宿主手里，`cc:chat.sendMedia` 只收句柄。包从头到尾不知道路径。

这样带来两个自然的好处：

1. 用户每一次发图，都亲手选过一次文件——没有"悄悄发出去"。
2. 句柄的 16 个上限、64 MB 选取上限、关包即失效，全部自动继承。

#### 43.2 没有文字参数

图片气泡不带 caption。看起来少了个功能，实际是省掉一个诚实性漏洞：文字消息的气泡会把包名放在最前面（`〔Notes〕…`），图片气泡没有地方放这行字。如果给图片加一个包自己控制的 caption，就会出现"看起来像人发的图 + 包自己写的字"这种归属模糊的泡泡。要说话，就说一条文字消息；要让图说话，就只发图。

#### 43.3 限额

| 项 | 值 |
|---|---|
| 类型 | png / jpg / jpeg / webp / gif / bmp |
| 单张 | **8 MB** |
| 间隔 | **5 秒** |
| 每分钟 | **6 张** |
| 句柄 | 沿用卡 23 的 16 个 |

账本记 `chat:send-media`：字节数 + 会话类型 + 会话 id，**不记文件名**。

#### 43.4 落地的位置

- `ext/files.rs`：`path_of`（宿主自用，返回路径/名字/大小，永不外传）。
- `files/mod.rs`：`is_image_name` 提为 `pub(crate)`。
- `ext/chat.rs`：`MEDIA_*` 常量、`vet_media`（可测的判定）、`send_media`（走 `files::send_file` / `send_group_file`，气泡与缩略图由已有链路生成）。
- `permissions/mod.rs`：`KNOWN_PERMISSIONS` 15 → **16**，`send:messages:media` 从"未实现"移出，风险 **High**。
- `ext/mod.rs`：`services_for` 里媒体发送也点亮 `chat`。
- `commands/ext.rs`：`ext_chat_send_media`；`main.rs` 注册。
- 前端：`api.extChatSendMedia`；`cc:chat.sendMedia` 复用 `cc:chat.result`；权限文案 `sendMessagesMedia`。
- 桥接：`docs/BRIDGE.md` §4.15.1。**加法**，`bridge` 仍然是 `1`。
- 样例：`examples/cc.sample.photosend`（选图 → 发图）。

#### 43.5 这一段的验证

- `cargo test`：**254 passed / 0 failed / 0 警告**（卡 31 新增 1 条：权限未开时不看句柄、别人的句柄不认、非图片拒收、图片通过且路径不出宿主）
- `npx tsc --noEmit` 零错误；`npm run build` 通过
- `main --validate-extension examples/cc.sample.photosend` → 退出码 0

#### 43.6 门开到这里的样子

16 项可声明、5 项仍只在阶梯表里：`read:messages:custom`、`send:messages:custom`、`files:read:any`、`files:write:any`。

三件事没做，而且都不是加限额能到的：自定义消息要信封协议（双方都装才渲染、没装显示占位、禁止伪装内置类型）；`files:*:any` 要回答"凭什么信任一个拒绝说清范围的包"。这一卡之后，**"一个扩展能对聊天做的事"已经是完整的**：读文字、读图、发文字、发图，每一件都有边界、有账本、有样例。

### 44 卡 32：四个名字不会开——把"没有"说成一句能听懂的拒绝

**一句话**：梯子上还剩四个名字没有门。它们不是还没排上，是**不打算开**。这一卡做的是把这件事写进代码和报错里，而不是留在文档的句子里。

#### 44.1 从"未知"里分出来

在这之前，作者写 `files:read:any` 得到的回答是 `unknown permission`（后面跟一长串合法名字）。这条回答对拼错一个字母的人是对的，对真正想要"任意路径"的人是**错的**：他写的是一个宿主认真设计过、认真决定不开的名字。把两者混在一句话里，等于假装这个决定不存在。

现在：

```
[FAIL] permission `files:read:any` is not available: any file on the disk is not
       a boundary this host can draw — ask for files:read:picked (the user picks)
       or files:read:common (the user hands over a folder)
```

拒绝里带着下一步该写什么。拼错的名字仍然是 `unknown permission`。

#### 44.2 四个名字，四种"画不出边界"

| 名字 | 为什么不开 |
|---|---|
| `files:read:any` | "磁盘上的任何文件"不是一条能画的线。要么用户手点（`picked`），要么用户交一个文件夹（`common`）。允许"任意"就等于允许读密钥、读别人的聊天库 |
| `files:write:any` | 同上，写比读更狠：一个包可以在启动目录里放一个自启动项 |
| `read:messages:custom` | 宿主没定义过的消息类型，只有双方都装了这个包才画得出来。现在读它，读到的东西在别人的界面上是一句占位符 |
| `send:messages:custom` | 发出去同样：没装的对方会看到一个渲染不出来的气泡。先用内置类型把话说完，比让别人的聊天里出现"未知内容"更诚实 |

后两个不是永久拒绝，是**要等信封协议**：一个类型 id、一个双方都认的版本、一段"装了就画、没装就显示一行说明"的退路。在那之前放行，只是把不兼容丢给收消息的人。

#### 44.3 代码里怎么防它自己回头

- `permissions::CLOSED_PERMISSIONS`：四个名字 + 一句给人看的原因；`closed_reason()` 是唯一入口。
- `manifest.rs`：可声明清单不认的名字，先问 `closed_reason`，有原因就报原因，没有才是 `unknown`。
- 一条守卫测试把这件事钉死：**每个已定义的名字，要么"开着"、要么"关着且有原因"，不能两头不占、也不能两头都占**。以后有人往梯子上加名字却忘了开门或忘了写原因，测试直接红。

#### 44.4 验证

- `cargo test`：**255 passed / 0 failed / 0 警告**（新增 1 条守卫 + 1 条"关闭的名字给原因、拼错的名字不给"）
- `main --validate-extension` 造一个声明 `files:read:any` 的包：`[FAIL]` 一行，内容如上，退出码非 0
- 全 12 个样例包复验仍全 0

---

## 45 协同开发：把桌面协作放进 L4 通用门里

**一句话**：`cc.collab` 能做“共享屏幕 + 访客受控键鼠 + 会话/AI 助手协同”，靠的不是给插件开后门，而是宿主新增两扇通用动词：`screen:capture`（取主屏 JPEG）与 `input:control`（批量注入键鼠）。任何包都能按同一套规则申请，不针对某个插件特制。

### 45.1 两扇门的边界

| 权限 | 层级 / 风险 | 默认 | 服务名 | 它能做什么 | 它绝不能做什么 |
|---|---|---|---|---|---|
| `screen:capture` | L4 / High | `deny` | `screen` | 在活跃共享会话里读取一帧主屏 JPEG（钳制宽 480–1600、质量 25–75、≥180 ms/帧、≤1.6 MiB） | 未开始共享、未启用、未声明或被拒时一律失败；控制不了窗口/多屏/特定程序 |
| `input:control` | L4 / Critical | `deny` | `input` | 在租约 token 下注入一小批鼠标键盘事件（≤32 事件/批、≤1200 字文本、≤20 批/秒） | 不能自己发租约、不能越过占用中的租约、不能注入拖拽/多屏坐标/未列入的键 |

### 45.2 为什么放开权限仍然不够

远程控制是插件能申请的最危险能力，所以“允许权限”只解开第一层锁：

1. **每次开始共享 / 每次授权控制**，宿主都强制走 `ask_once`：只提供“本次允许/拒绝”，没有“总是允许”。即使权限状态已是 `allow` 也一样。
2. **共享是会话不是常开**：最长 30 分钟；重新开始共享会清掉旧租约；租约默认 120 秒、上限 300 秒，同一时间只能有一个控制者。
3. **宿主控制条在 iframe 外**：`ExtensionFrame` 直接轮询后端状态并渲染红色条（停止共享/收回控制），插件页面无法隐藏、伪造或绕过。
4. **多个独立清理点**：关闭视图、停用插件、收回权限、账号切换/删除、共享或租约到期都会清空运行态；`desktop::forget_all` 挂在账号切换与删除的 teardown 上。
5. **紧急停止角**：归一化坐标 `x ≤ 0.008 && y ≤ 0.008` 的输入会先吊销租约、写审计并拒绝注入该批（连那一下点击都不会落下去）。
6. **审计可查**：`desktop-share-start/stop`、`desktop-control-grant/revoke/denied`、`desktop-input` 全部写进 `plugin_audit`；输入批次审计每秒最多一条，**绝不记录敲入的文字内容**。
7. **平台门禁**：目前只有 Windows 用 GDI + `SendInput` 原生 FFI 实现；其他平台明确报“不支持”，不会假装成功。宿主没有为了这个插件拉入新的运行时依赖。

### 45.3 插件侧怎么协作

- `cc.collab` 清单声明 `storage`、`ui:canvas`、`access:network`、`read:messages:text`、`send:messages:text`、`clipboard:write`、`notify`、`screen:capture`、`input:control`，住在一个 `collab` 实时房间（max 16）。
- 12 位邀请码派生会话 id 与校验 tag（FNV），房间里的 `presence/join/req/lease/revoke/end/scr/input` 帧都按它过滤；画面切成 ≤1350 字符且整帧 JSON ≤2048 字节的分块，经已有好友实时房间传输，不经过第三方服务器。
- 会话协同走宿主已有 `cc:messages.read` / `cc:chat.send`：邀请码和说明发进当前群聊或与 AI 助手的会话；AI 助手像普通成员一样读消息、回消息，**插件不会把键鼠控制暴露给 AI**。
- 插件核心纯函数与打包后的视图各有一组 Node 测试（分块/重组/坐标/租约门控 + JSDOM 假宿主串起开始共享、嘉宾加入、申请控制、注入转发）。

### 45.4 这一段的验证

- `cargo check`：0 警告；`cargo test`：全量通过（含权限守卫与桌面模块单测）。
- `npm run build`（tsc + vite）通过。
- `node --test c-chat/plugins/cc.collab/test/core.test.mjs test/ui.test.mjs`：9/9 通过。
- 产物：`cc.collab-0.1.0.ccext`，随 Windows release 构建一起交付。
