// C-Chat Plugin System Architecture Design — main generator (part 1: chapters 1-5)
const L = require("./plugin_doc_lib.js");
const {
  Document, Packer, Paragraph, TextRun, PageBreak, Header, Footer, PageNumber, NumberFormat,
  SectionType, AlignmentType, HeadingLevel, TableOfContents,
  P, buildCoverR2, h1, h2, h3, body, r, codeInline, codeBlock, caption, cell, tbl, bullet, fs,
} = L;

const CH = []; // body children

// ═══════════════ 1 设计目标与总体原则 ═══════════════
CH.push(h1("1  设计目标与总体原则"));
CH.push(h2("1.1  愿景与定位"));
CH.push(body("C-Chat 的核心能力——iroh/QUIC 点对点通信、多账户隔离、端到端加密、群组协作与文件传输——在 v0.9 已趋于稳定。插件系统的目标是把 C-Chat 从一个聊天软件升级为一个可扩展的平台：用户通过安装插件获得复杂场景能力（群投票、群接龙、自定义主题、AI 助手等），而核心团队不必把这些功能全部纳入主干维护。平台化的本质是冻结内核、开放能力：内核只提供消息、存储、渲染三类原语，业务形态由插件生态决定。"));
CH.push(body("本设计遵循渐进式策略。当前阶段只做预埋（Phase 0）：在消息管道、事件系统与前端渲染层留下极小的接入点，不引入任何重量级依赖，不改变任何现有数据流。真正的插件运行时（wasmtime）在 Phase 1 才进入主干。这样保证插件系统从第一天起就不拖慢、不威胁已经稳定的核心。"));
CH.push(h2("1.2  参考模型"));
CH.push(body("直接参考两类成熟模型。VS Code 的启示是扩展宿主（Extension Host）与贡献点（Contribution Point）分离：扩展进程永远不能直接触碰编辑器内部状态，只能通过声明式清单与受限 API 表达意图。Obsidian 的启示是极简清单驱动：一个 manifest.json 加一个入口文件即可成插件，安装与分发的摩擦被压到最低。C-Chat 取两者折中：采用 VS Code 级别的安全边界，但只实现 Obsidian 级别的清单复杂度——一个 plugin.json、一个入口 WASM、三组声明（权限、事件、插槽），不再多。"));
CH.push(h2("1.3  硬约束"));
CH.push(body("以下四条约束是本设计的最高优先级，任何与它们冲突的功能无论多有吸引力都不进入 v1：", { after: 60, keepNext: true }));
CH.push(caption("表 1  插件系统四条硬约束", "tab"));
CH.push(tbl(
  ["约束", "可验证标准"],
  [
    ["零静态成本", "未安装任何插件时，启动耗时、常驻内存、安装包体积的增量必须为 0；PluginHost 空转路径只有一次空 HashMap 查询与一个分支判断"],
    ["安全边界", "插件在物理上无法接触：SQLite 数据库文件与句柄、ed25519/X25519 私钥、E2E 会话密钥、其他账户的数据目录。安全边界由沙箱指令集保证，而非靠代码约定"],
    ["性能预算", "插件事件处理与消息主路径完全解耦：插件死循环、崩溃、缓慢，均不影响消息收发；插件队列满时丢弃插件事件而非反压核心"],
    ["E2EE 兼容", "插件产生的消息走与人工消息完全相同的加密、签名、传输、落库路径，不引入任何明文旁路；对端未装插件时仍能收到可显示的降级占位"],
  ],
  [22, 78]
));
CH.push(h2("1.4  非目标（v1 明确不做）"));
CH.push(body("为了守住上面的约束，v1 明确排除以下能力：插件间直接通信（点对点消息已够用）；在线插件市场（v1 以 .ccplugin 文件手动分发）；插件修改核心 UI 布局（只开放三个受限插槽）；插件自定义网络协议（网络权限推迟到 Phase 3 并受域名白名单约束）；插件的热更新静默推送（所有版本变更必须经过用户重新确认权限）。这些排除项都会在路线图中标注引入时机，避免社区产生错误预期。"));

// ═══════════════ 2 运行环境选型 ═══════════════
CH.push(h1("2  运行环境选型：WASM 与受限 JS 的对比"));
CH.push(h2("2.1  两个候选方案"));
CH.push(body([
  r("方案 A：WebAssembly 沙箱。插件编译为 "),
  codeInline(".wasm"),
  r(" 字节码，在 Rust 宿主进程内嵌的 wasmtime 运行时中执行。插件语言可以是 Rust、C、Go 或 AssemblyScript（TypeScript 的语法子集）。"),
]));
CH.push(body([
  r("方案 B：受限 JS 沙箱。插件直接用 JavaScript/TypeScript 编写，由嵌入 Rust 的 V8 引擎（deno_core，Deno 的核心嵌入库）执行，宿主能力通过 ops（宿主函数）注入。"),
]));
CH.push(h2("2.2  九维对比"));
CH.push(caption("表 2  运行时方案对比", "tab"));
CH.push(tbl(
  ["维度", "A：WASM + wasmtime", "B：V8 + deno_core"],
  [
    ["二进制体积增量", ["约 +4~6 MB", "（最小 feature 集）"], ["约 +30~50 MB", "（V8 静态链接）"]],
    ["隔离边界", "线性内存硬边界，越界即陷入（trap），物理不可逃逸", "Isolate 堆隔离，依赖沙箱配置正确性与 V8 自身漏洞面"],
    ["默认能力面", "零能力：无文件、网络、时钟、环境变量，一切经宿主注入", "V8 上下文默认能力较大，需逐项裁剪并持续审计"],
    ["死循环防护", "fuel metering：确定性指令计数上限，可复现、可测试", "interrupt handler：需 watchdog 线程配合，触发时序不确定"],
    ["崩溃语义", "trap 一律返回 Err，宿主进程不可能被带崩", "V8 fatal error（深度 OOM 等）历史上会 abort 宿主进程"],
    ["冷启动", "约 1~10 ms（可预编译缓存）", "约 5~20 ms（Isolate 创建 + snapshot）"],
    ["插件语言", "Rust / C / Go / AssemblyScript", "JavaScript / TypeScript（原生）"],
    ["开发体验", "中：需编译工具链，由官方 SDK 与模板弥补", "高：前端开发者零门槛"],
    ["生态成熟度", "Bytecode Alliance 维护，Rust 原生 API", "Deno 生产验证，社区活跃"],
  ],
  [18, 41, 41],
  { zebra: true }
));
CH.push(h2("2.3  关键分析"));
CH.push(body([
  r("体积是第一否决项。", { bold: true }),
  r("C-Chat 作为 Tauri 桌面应用，当前发布包体积约 15~20 MB。引入 V8 意味着安装包直接翻二到三倍，这与\u201c极度轻量、不能拖慢核心\u201d的产品定位正面冲突；而 wasmtime 以最小 feature 集（仅 cranelift 编译器、运行时与 std，排除 wat、component-model、watig 等可选件）引入，在 release + LTO + strip 配置下增量约 4~6 MB，可接受。"),
]));
CH.push(body([
  r("安全边界是第二否决项。", { bold: true }),
  r("C-Chat 的安全模型建立在\u201c私钥永不出内存\u201d之上：ed25519 身份密钥与 X25519 会话密钥都活在宿主进程栈上。WASM 的线性内存模型从指令集层面保证插件代码只能访问自己的沙箱内存——不是\u201c约定不读\u201d，而是\u201c物理读不到\u201d。关闭全部 WASI 接口后，插件连系统时钟都无法获取，除非宿主显式注入。V8 虽有 Isolate 隔离，但其 JIT 与解析器历史漏洞面大得多，且隔离有效性依赖快照、外部引用等配置的持续正确性，作为密钥宿主的同进程邻居风险偏高。"),
]));
CH.push(body([
  r("崩溃确定性是第三否决项。", { bold: true }),
  r("wasmtime 的设计契约是任何插件侧异常（越界、除零、栈溢出、fuel 耗尽、epoch 超时）都表现为一次普通的 Err 返回值，宿主捕获后可以选择熔断该插件。V8 的 fatal error 路径存在 abort 整个进程的历史案例。对\u201c插件崩溃时主程序不崩溃\u201d这一验收标准，前者可以写成单元测试，后者只能靠经验缓解。"),
]));
CH.push(h2("2.4  推荐结论与开发体验补救"));
CH.push(body([
  r("推荐方案 A：wasmtime 作为唯一插件运行时。", { bold: true }),
  r("体积、零能力安全模型、崩溃确定性三条理由的权重高于 JS 原生开发体验这一单项优势。针对开发体验，提供两条官方路径补偿：其一是 cchat-plugin-sdk（Rust crate，提供事件宏、宿主 API 绑定与类型定义，cargo build --target wasm32-wasip1 一条命令出插件）；其二是 AssemblyScript 项目模板（TypeScript 语法子集直接编译 WASM），面向不想碰 Rust 的插件作者。"),
]));
CH.push(body([
  r("同时预留第三条路：QuickJS-ng（约 +600 KB 的纯 C 嵌入式 JS 引擎）可作为未来\u201c轻脚本插件\u201d的次级运行时。本设计的宿主接口（host_call 单入口、事件 JSON、声明式 UI）刻意做成运行时无关，Phase 3 若引入 QuickJS 不需要改动任何通信协议，只需增加一个执行器适配层。"),
]));

// ═══════════════ 3 plugin.json 设计 ═══════════════
CH.push(h1("3  插件清单 plugin.json 设计"));
CH.push(h2("3.1  完整示例"));
CH.push(body("以下是一个群投票插件的完整清单示例，涵盖 v1 全部字段。刻意保持极简：核心字段九个，其余都是可选：", { after: 60, keepNext: true }));
CH.push(...codeBlock([
  '{',
  '  "manifest_version": 1,',
  '  "id": "group-vote",',
  '  "name": "群投票",',
  '  "version": "0.1.0",',
  '  "description": "在群聊中发起实时投票，自动统计并渲染结果",',
  '  "author": { "name": "Alice", "url": "https://example.com" },',
  '  "min_host_version": "0.10.0",',
  '  "entry": "main.wasm",',
  '  "permissions": [',
  '    "read:messages",',
  '    "send:messages",',
  '    "render:ui",',
  '    "storage:local"',
  '  ],',
  '  "events": ["message:received", "ui:action"],',
  '  "ui": { "slots": ["message_attachment"] },',
  '  "activation": { "on": ["event:message:received"] },',
  '  "locale": { "default": "zh-CN", "path": "locale" }',
  '}',
]));
CH.push(h2("3.2  字段说明"));
CH.push(caption("表 3  plugin.json 字段规范", "tab"));
CH.push(tbl(
  ["字段", "必填", "说明"],
  [
    ["manifest_version", "是", "清单格式版本，当前固定为 1；宿主按此路由解析逻辑"],
    ["id", "是", "全局唯一标识，规则 ^[a-z0-9][a-z0-9-]{1,63}$；同时用作消息命名空间与存储隔离键"],
    ["name / version", "是", "显示名与 semver 版本；version 参与升级权限比对"],
    ["description", "是", "一句话说明，展示于安装确认弹窗与插件列表"],
    ["author", "否", "作者署名与主页，纯展示"],
    ["min_host_version", "是", "宿主版本门控：低于此版本的 C-Chat 拒绝安装并提示升级"],
    ["entry", "是", "入口文件相对路径，必须是包内的 .wasm 文件"],
    ["permissions", "是", "申请的权限数组，见 3.3；空数组合法（纯被动展示型插件）"],
    ["events", "是", "订阅的系统事件数组，见 3.4；声明的事件所需权限必须包含于 permissions"],
    ["ui.slots", "否", "申请的渲染插槽；未声明 render:ui 权限时此字段被忽略"],
    ["activation.on", "否", "懒激活触发器：默认 event:*，即首个匹配事件到达才实例化 WASM，降低常驻成本"],
    ["locale", "否", "插件自带 i18n 资源目录，格式与宿主 zh-CN.json 一致"],
  ],
  [22, 8, 70],
  { monoCols: [0] }
));
CH.push(h2("3.3  权限模型（v1 全量八项）"));
CH.push(body("权限采用 resource:action 命名。风险分级决定安装弹窗中的视觉强度（绿/黄/红），分级依据是数据外泄面与行为不可逆性：", { after: 60, keepNext: true }));
CH.push(caption("表 4  v1 权限枚举与风险分级", "tab"));
CH.push(tbl(
  ["权限", "风险", "授予后插件可以做什么", "硬限制"],
  [
    ["read:messages", "低", "订阅所授权聊天的新消息事件（明文内容）", "仅订阅后到达的消息；不回溯历史"],
    ["send:messages", "中", "在 plugin:{id}/ 命名空间发送自定义消息", "强制前缀，不可伪造系统消息类型"],
    ["render:ui", "低", "在声明的插槽输出声明式 UI", "白名单节点渲染，无任意代码执行"],
    ["storage:local", "低", "读写插件私有键值存储", "按插件 ID 行级隔离，配额 1 MB"],
    ["read:profile", "低", "读取本人公开档案（昵称、头像、PeerID）", "不含任何密钥材料"],
    ["read:contacts", "中", "读取好友与群成员公开信息", "不含备注等私有标注"],
    ["access:network", "高", "经宿主代理的 HTTPS 请求", "Phase 3 提供；域名白名单二次确认"],
    ["manage:groups", "高", "预留：群管理类操作（踢人/改公告）", "v1 不实现，仅占位防清单格式变更"],
  ],
  [20, 8, 42, 30],
  { monoCols: [0] }
));
CH.push(h2("3.4  事件枚举（v1）"));
CH.push(caption("表 5  宿主可广播事件", "tab"));
CH.push(tbl(
  ["事件", "载荷要点", "所需权限"],
  [
    ["message:received", "chat_id、chat_type、content_type、content、sender 摘要", "read:messages"],
    ["message:sent", "同上（插件自己发出的也广播，便于状态机收敛）", "read:messages"],
    ["ui:action", "message_id、action、payload（用户点击插件卡片按钮）", "render:ui"],
    ["group:member_joined / group:member_left", "group_id、peer 摘要", "read:contacts"],
    ["friend:added / friend:removed", "peer 摘要", "read:contacts"],
    ["plugin:installed / plugin:enabled / plugin:disabled", "插件 ID 与版本", "无"],
    ["timer:tick", "到期回调句柄（对应 host 的 set_timer）", "无"],
  ],
  [30, 46, 24],
  { monoCols: [0] }
));
CH.push(h2("3.5  一致性校验与包格式"));
CH.push(body("安装时宿主对清单做静态校验，任何一条不过即拒绝安装（而非带病运行）："));
CH.push(bullet([codeInline("events→permissions 闭包"), r("：清单中每个事件要求的权限，必须出现在 permissions 数组中；防止插件订阅消息事件却只声明渲染权限。")]));
CH.push(bullet([codeInline("入口存在性"), r("：entry 指向的 .wasm 必须存在于包内且体积 ≤ 20 MB。")]));
CH.push(bullet([codeInline("id 与版本"), r("：id 匹配命名规则且与已装插件不冲突；version 是合法 semver。")]));
CH.push(bullet([codeInline("静态权限扫描"), r("：反汇编 WASM 导入段（import section），提取插件实际引用的 host_call 方法集合，反查所需权限并再次比对声明——声明了却没用到的权限在安装弹窗中标注\u201c未观察到使用\u201d，用到却未声明的直接拒绝。")]));
CH.push(body([
  r("分发包格式 .ccplugin 本质是一个 zip："),
  codeInline("plugin.json + main.wasm + assets/ + locale/"),
  r("。复用 C-Chat 已有的 zip 依赖解包，包内路径遍历（zip slip）防护沿用 backup 模块已有的校验逻辑。包内额外预留 signature 字段（v1 不校验、Phase 3 启用 minisign 风格签名），避免未来格式不兼容。"),
]));

// ═══════════════ 4 核心通信机制 ═══════════════
CH.push(h1("4  核心通信机制：三条链路"));
CH.push(h2("4.1  总体架构"));
CH.push(body("所有交互收敛为一个原则：插件代码只存在于 Rust 进程的沙箱内，WebView 里永远只有 JSON。整体数据流如下图：", { after: 60, keepNext: true }));
CH.push(...codeBlock([
  '+----------------------- Tauri main process (Rust) -----------------------+',
  '|                                                                        |',
  '|  iroh net --> messaging (decrypt/verify/persist) --> emit NEW_MESSAGE   |',
  '|                          |  (1) async, fire-and-forget                 |',
  '|                          v                                             |',
  '|              PluginEventBus  [bounded mpsc, cap 1024]                  |',
  '|                          |  (2) single dispatcher task                 |',
  '|                          v                                             |',
  '|   +--------------------- PluginHost (wasmtime) -------------------+    |',
  '|   |  instances: HashMap<PluginId, PluginInstance>                 |    |',
  '|   |  PluginInstance { manifest, Store<PluginState>,               |    |',
  '|   |                    subscriptions, fuel budget, api_gate }    |    |',
  '|   |  wasm imports: host_call(method, params) --> ApiGate          |    |',
  '|   +---------|------------------------------^----------------------+    |',
  '|        (3) gated core APIs             (4) ui.render(slot, json)        |',
  '|            send_message / storage / ...        |                        |',
  '|                                                 v                        |',
  '|                            emit PLUGIN_UI_UPDATE (5)                     |',
  '+------------------------|---------------------------|--------------------+',
  '        (6) cmd plugin_ui_action      (7) event plugin-ui-update',
  '+------------------------v---------------------------v--------------------+',
  '|  React WebView: PluginCardRenderer(JSON DSL) -- zero plugin code       |',
  '+--------------------------------------------------------------------------+',
]));
CH.push(caption("图 1  插件系统总体架构：插件字节码与 UI 代码均不进入前端"));
CH.push(h2("4.2  链路 A：后端到插件（事件总线）"));
CH.push(body([
  r("锚点是 "),
  codeInline("messaging/mod.rs"),
  r(" 中两处 "),
  codeInline("emit_event(app, events::NEW_MESSAGE, &row)"),
  r("（直聊与群聊的收消息落库点）。在这两行之后追加一次总线发射——fire-and-forget、永不 await、永不阻塞主路径。总线实现为容量 1024 的有界 mpsc：队列已满时丢弃本次事件并记 warning（宁可丢插件事件，绝不反压消息管道）。"),
]));
CH.push(body("单个 dispatcher 任务串行消费队列，对每个事件做三步投递：按 manifest.events 过滤目标插件；对事件载荷做数据最小化裁剪（剔除文件绝对路径、内部数据库行号等宿主私有字段）；调用插件实例导出的 on_event 函数并扣减 fuel 预算。串行设计让插件天然无并发问题，单个慢插件的代价只是队列积压与最终丢弃，不影响其他插件与核心。"));
CH.push(h2("4.3  链路 B：插件到后端（宿主 API）"));
CH.push(body([
  r("不做 WebSocket 上的 JSON-RPC 服务——插件就在同进程沙箱里，直接用 wasmtime 的 import 函数机制暴露唯一入口："),
  codeInline("host_call(method: &str, params_json: &str) -> Result<&str, Error>"),
  r("。单入口的好处是权限审计只需维护一张方法表；所有调用同步完成（本地操作延迟微秒级），每个方法在 ApiGate 处先做权限校验，未授权立即返回结构化错误。"),
]));
CH.push(caption("表 6  v1 宿主 API 面", "tab"));
CH.push(tbl(
  ["方法", "权限", "行为"],
  [
    ["send_message", "send:messages", "在 plugin:{id}/ 命名空间发消息；复用 insert_message 与既有加密/签名/传输路径"],
    ["get_chat_info", "read:contacts", "返回聊天对象公开信息（不含密钥、不含私有备注）"],
    ["storage.get / set / delete", "storage:local", "插件私有 KV，SQLite plugin_storage 表按 plugin_id 行级隔离，1 MB 配额"],
    ["ui.render", "render:ui", "将声明式 UI JSON 推送到指定插槽，宿主校验后转发前端"],
    ["set_timer", "无", "注册一次性定时器，到期产生 timer:tick 事件（沙箱内无时钟访问权）"],
    ["log", "无", "写宿主 tracing，自动附加 plugin_id 字段，便于按插件过滤日志"],
  ],
  [24, 20, 56],
  { monoCols: [0] }
));
CH.push(body([
  r("命名空间隔离是安全关键：send_message 强制把 content_type 改写为 "),
  codeInline("plugin:{id}/kind"),
  r(" 形式（如 plugin:group-vote/ballot）。前半段来自宿主的插件 ID，插件无法伪造；后半段是插件自定义子类型。前端据此路由渲染，也据此防止任何插件冒充系统 text/image/file 消息。"),
]));
CH.push(h2("4.4  链路 C：插件到前端（声明式 UI）"));
CH.push(body([
  r("插件不能向主 WebView 注入任何可执行代码——这是 XSS 与崩溃面的共同来源。替代方案是声明式 UI JSON（类 Slack Block Kit 的受限 DSL）：插件调用 "),
  codeInline("ui.render"),
  r(" 提交节点树 JSON，宿主校验节点白名单与深度上限（32 层）后，经 Tauri 事件 plugin-ui-update 转发给前端；前端的 PluginCardRenderer 递归渲染白名单节点。用户点击卡片按钮时，前端不执行任何插件逻辑，只发起 invoke(plugin_ui_action)；该指令进入 Rust 后转为 ui:action 事件投递给插件；插件运算后再次 ui.render 更新卡片。闭环全部经过 Rust 审计点，前端自始至终只是 JSON 的渲染器。"),
]));
CH.push(body("以群投票为例的完整往返：用户输入 /vote 午餐？面条，披萨；斜杠命令事件到达插件；插件 send_message 发出投票卡片消息（E2EE 群发）；各成员端插件收到 message:received，渲染选项按钮；成员点击，plugin_ui_action 指令上行；插件本地记票并 ui.render 更新进度条；对端同样通过事件更新视图。全程插件代码没有一行离开 Rust 沙箱。"));

// ═══════════════ 5 前端渲染架构 ═══════════════
CH.push(h1("5  前端渲染架构"));
CH.push(h2("5.1  消息拦截"));
CH.push(body("现有 ChatWindow 按消息的 content_type 三分支渲染（text/image/file）。插件消息只需在最前面加一个前缀分支，现有分支零改动：", { after: 60, keepNext: true }));
CH.push(...codeBlock([
  '// ChatWindow.tsx -- 现有三分支之前插入一个分支',
  'function MessageBody({ msg }: { msg: ChatMessage }) {',
  '  if (msg.content_type.startsWith("plugin:")) {',
  '    return <PluginMessage msg={msg} />;',
  '  }',
  '  if (msg.content_type === "text") return <TextBubble ... />;',
  '  if (msg.content_type === "image") return <ImageBubble ... />;',
  '  if (msg.content_type === "file")  return <FileBubble ... />;',
  '  return null; // 现状：未知类型不渲染',
  '}',
  '',
  'function PluginMessage({ msg }: { msg: ChatMessage }) {',
  '  const plugin = usePluginRegistry(',
  '    (s) => s.byPrefix[msg.content_type.split("/")[0]]',
  '  );',
  '  // 插件已安装且启用：解析载荷并渲染声明式卡片',
  '  if (plugin?.enabled) {',
  '    try {',
  '      const payload = JSON.parse(msg.content);',
  '      return <PluginCard node={payload.ui} msgId={msg.id} />;',
  '    } catch { /* 载荷损坏 -> 降级占位 */ }',
  '  }',
  '  // 降级占位：未安装 / 已停用 / 载荷损坏',
  '  return <PluginPlaceholder type={msg.content_type} />;',
  '}',
]));
CH.push(h2("5.2  递归渲染器"));
CH.push(body("PluginCard 是一个纯函数组件：按 node.type 查白名单映射表渲染子节点，未知类型渲染中性占位块（绝不抛错）。按钮点击不携带任何回调逻辑，只发起 invoke：", { after: 60, keepNext: true }));
CH.push(...codeBlock([
  'const NODES = { card, text, image, button, input, select,',
  '                progress, row, column, divider }; // 白名单',
  '',
  'function PluginCard({ node, msgId }: NodeProps) {',
  '  const Render = NODES[node?.type as keyof typeof NODES];',
  '  if (!Render) return <UnknownNode type={node?.type} />;',
  '  return <Render node={node} msgId={msgId} />;',
  '}',
  '',
  'function button({ node, msgId }: NodeProps) {',
  '  return (',
  '    <button onClick={() => invoke("plugin_ui_action", {',
  '      msgId, action: node.action, payload: node.payload,',
  '    })}>',
  '      {node.label}',
  '    </button>',
  '  );',
  '}',
]));
CH.push(h2("5.3  UI DSL v1 节点清单"));
CH.push(caption("表 7  声明式 UI 节点（v1 共 10 个）", "tab"));
CH.push(tbl(
  ["节点", "关键属性", "用途示例"],
  [
    ["card", "title, children", "卡片容器（投票卡、接龙卡）"],
    ["text", "text, style(h1/h2/body/caption), color", "标题与正文"],
    ["image", "url(仅 data: 或已下载 blob 引用)", "插件示意图"],
    ["button", "label, action, payload, style", "投票选项按钮"],
    ["input", "id, placeholder, maxlength(≤200)", "接龙填空"],
    ["select", "id, options[]", "多选一"],
    ["progress", "label, value, max", "票数进度条"],
    ["row / column", "children, gap", "布局组合"],
    ["divider", "无", "分隔线"],
  ],
  [16, 40, 44],
  { monoCols: [0] }
));
CH.push(h2("5.4  降级策略与注册表"));
CH.push(body([
  r("降级是渲染架构的一等公民：对端未装插件时，消息体退化为一条灰色占位条\u201c【群投票】此消息来自插件，安装后可查看完整内容\u201d，点击跳转插件设置页。占位信息完全由 content_type 前缀与消息内自描述（插件发送时自动附带 name/描述快照）驱动，不依赖任何网络请求。"),
]));
CH.push(body([
  r("插件注册表是一个极小的 Zustand store："),
  codeInline("{ installed: PluginMeta[], byPrefix: Record<string, PluginMeta> }"),
  r("，随 Tauri 事件 plugin-list-changed 增量更新。未装任何插件时 byPrefix 为空对象，所有 plugin: 前缀消息统一走占位——静态成本为零，满足硬约束一。"),
]));

module.exports = { CH };
