// C-Chat Plugin System Architecture Design — main generator (part 2: chapters 6-10 + assembly)
const L = require("./plugin_doc_lib.js");
const {
  Document, Packer, Paragraph, TextRun, PageBreak, Header, Footer, PageNumber, NumberFormat,
  SectionType, AlignmentType, HeadingLevel, TableOfContents,
  P, buildCoverR2, h1, h2, h3, body, r, codeInline, codeBlock, caption, cell, tbl, bullet, fs,
} = L;
const { CH } = require("./plugin_doc_part1.js");

// ═══════════════ 6 Rust 加载器架构 ═══════════════
CH.push(h1("6  Rust 端加载器核心架构"));
CH.push(h2("6.1  模块布局"));
CH.push(body([
  r("新增顶层模块 "),
  codeInline("src-tauri/src/plugin/"),
  r("，与 messaging、groups 平级，包含五个文件：manifest.rs（清单与校验）、host.rs（PluginHost 与实例管理）、api.rs（ApiGate 与方法表）、bus.rs（事件总线与 dispatcher）、error.rs。对外只暴露两个入口：AppState 持有的 PluginHost 与 main.rs 注册的三条 Tauri command（plugin_install / plugin_ui_action / plugin_list）。"),
]));
CH.push(h2("6.2  核心 Trait 与结构"));
CH.push(body("以下为加载器的骨架定义（示意性伪代码，实现期允许字段微调但不得改变职责边界）：", { after: 60, keepNext: true }));
CH.push(...codeBlock([
  '// plugin/manifest.rs',
  'pub struct PluginManifest {          // serde 直接映射 plugin.json',
  '    pub id: PluginId,                // newtype: 校验过的合法 id',
  '    pub version: semver::Version,',
  '    pub permissions: HashSet<Permission>,',
  '    pub events: HashSet<EventType>,',
  '    pub entry: PathBuf,',
  '    /* name/description/min_host_version/ui/activation ... */',
  '}',
  '',
  '#[derive(Hash, Eq, PartialEq)]',
  'pub enum Permission {',
  '    ReadMessages, SendMessages, RenderUi, StorageLocal,',
  '    ReadProfile, ReadContacts, AccessNetwork, /* v1 预留 */',
  '}',
  '',
  '// plugin/bus.rs -- 事件与总线',
  'pub enum PluginEvent {',
  '    MessageReceived { chat_id: String, chat_type: String,',
  '                      content_type: String, content: String,',
  '                      sender: PeerDigest },   // 已脱敏的最小载荷',
  '    UiAction { plugin_id: PluginId, message_id: i64,',
  '               action: String, payload: String },',
  '    TimerTick { handle: u64 },',
  '    /* group/friend/plugin 生命周期事件 ... */',
  '}',
  '',
  'pub struct PluginEventBus {',
  '    tx: mpsc::Sender<PluginEvent>,  // 有界 1024，满则丢 + warn',
  '}',
  '',
  '// plugin/api.rs -- 权限门（每次调用的必经检查点）',
  'pub struct ApiGate { granted: HashSet<Permission> }',
  'impl ApiGate {',
  '    fn require(&self, p: Permission) -> Result<(), ApiError>;',
  '    pub fn host_call(&mut self, ctx: &mut Ctx,',
  '                     method: &str, params: &str) -> Result<String, ApiError> {',
  '        let api = METHOD_TABLE.get(method)?;',
  '        self.require(api.permission)?;      // 1. 权限硬门',
  '        (api.handler)(ctx, params)          // 2. 白名单处理函数',
  '    }',
  '}',
  '',
  '// plugin/host.rs -- 宿主',
  'pub struct PluginHost {',
  '    engine: wasmtime::Engine,             // 全局单例',
  '    linker: wasmtime::Linker<PluginState>,',
  '    plugins: HashMap<PluginId, PluginSlot>,',
  '    bus: PluginEventBus,',
  '    core: CoreApi,                        // 核心能力门面（弱引用 AppState）',
  '}',
  '',
  'enum PluginSlot {',
  '    Installed(PluginManifest),            // 未激活：只有清单，零内存',
  '    Active(PluginInstance),               // 懒激活后实例化',
  '    Tripped { until: Instant, count: u32 }, // 熔断冷却',
  '}',
  '',
  'pub struct PluginInstance {',
  '    manifest: PluginManifest,',
  '    store: wasmtime::Store<PluginState>,  // fuel/epoch/limiter 都挂在 store',
  '    on_event: wasmtime::TypedFunc<&str, ()>,',
  '}',
  '',
  'pub struct PluginState {',
  '    id: PluginId,',
  '    api: ApiGate,',
  '    fuel_per_event: u64,                  // 100_000_000',
  '    ui_out: Vec<UiUpdate>,                // ui.render 的暂存输出',
  '    tripped: u32,',
  '}',
  '',
  'impl PluginHost {',
  '    pub fn install(&mut self, pkg: &Path)',
  '        -> Result<InstallReport, PluginError>;  // 解包/校验/静态扫描',
  '    pub fn set_enabled(&mut self, id: &PluginId, on: bool);',
  '    pub fn uninstall(&mut self, id: &PluginId); // 级联清 plugin_storage',
  '    pub async fn run_dispatcher(&mut self,',
  '        mut rx: mpsc::Receiver<PluginEvent>);    // 单线程串行投递',
  '    fn dispatch(&mut self, ev: PluginEvent) {',
  '        for slot in self.plugins.values_mut() {',
  '            if !slot.subscribes(&ev) { continue; }',
  '            self.activate_if_lazy(slot);          // 首事件才 instantiate',
  '            self.call_with_budget(slot, &ev);     // fuel + epoch + 捕获 trap',
  '        }',
  '    }',
  '}',
]));
CH.push(h2("6.3  wasmtime 集成要点"));
CH.push(bullet([r("Engine 全局单例，Config 打开 "), codeInline("consume_fuel(true)"), r(" 与 "), codeInline("epoch_interruption(true)"), r("；禁用 WASI（不注册任何 WASI 接口到 Linker），插件因此没有任何默认系统调用。")]));
CH.push(bullet([r("每个插件独立 "), codeInline("Store<PluginState>"), r("，fuel 预算、epoch 期限、内存 limiter 均以 store 为边界，互不传染。")]));
CH.push(bullet([codeInline("TypedFunc"), r(" 缓存 on_event 签名，避免每次事件重查符号，宿主函数调用路径全程同步、无锁（dispatcher 单线程）。")]));
CH.push(bullet([r("预编译缓存：首次安装时 "), codeInline("engine.precompile_component()"), r(" 产物（.cwasm）落盘到插件数据目录，二次启动跳过编译，冷启动进入个位数毫秒。")]));
CH.push(h2("6.4  与 AppState 的关系（安全边界落地）"));
CH.push(body([
  r("CoreApi 是插件层接触核心状态的唯一通道，内部持有 "),
  codeInline("Weak<AppState>"),
  r(" 与 AppHandle，只实现 METHOD_TABLE 需要的少量方法（发送消息、读公开信息、私有存储）。AppState 上的敏感字段——iroh_secret、x_secret、sessions、db 句柄——在 plugin 模块中没有任何访问路径，从编译器层面保证\u201c插件读不到明文密钥\u201d不是一句口头承诺。plugin_storage 使用独立的 SQLite 连接指向同一数据库文件的独立表，杜绝插件通过任何 SQL 侧信道接触 messages/users 表。"),
]));

// ═══════════════ 7 权限与生命周期 ═══════════════
CH.push(h1("7  权限与生命周期管理"));
CH.push(h2("7.1  安装流程与权限弹窗"));
CH.push(body("安装走五步流水线，弹窗发生在静态校验全部通过之后（用户永远不必面对一个随后会被程序拒绝的确认框）："));
CH.push(bullet([r("第一步 解包："), r("校验 zip 完整性与路径遍历，读取 plugin.json。")]));
CH.push(bullet([r("第二步 清单校验："), r("3.5 节全部规则；失败返回结构化错误码供前端展示。")]));
CH.push(bullet([r("第三步 静态权限扫描："), r("提取 WASM 导入段实际使用的 host_call 方法，与声明权限双向比对。")]));
CH.push(bullet([r("第四步 用户确认："), r("前端渲染 InstallReport：插件名/版本/作者、权限清单（低绿/中黄/高红分组）、数据最小化说明（例如\u201c可读取您加入的群的新消息，无法读取历史消息\u201d）、以及未观察到使用的冗余权限标注。高危权限（access:network）要求二次点击确认。")]));
CH.push(bullet([r("第五步 落库启用："), r("写入 plugin_registry 表，默认进入 Installed 未激活态，等待首个订阅事件懒激活。")]));
CH.push(body("升级安装沿用同一流水线，并追加一条规则：新旧版本权限做差集，新增权限必须重新走确认弹窗；权限只增不减在无提示下静默通过，防止升级成为越权通道。"));
CH.push(h2("7.2  运行时强制"));
CH.push(body("权限不是提示而是硬门：ApiGate 在每次 host_call 前强制 require；事件总线在投递前按 manifest.events 与权限闭包双重过滤；ui.render 的节点树在宿主侧过白名单与深度上限。三处检查都不信任前端，也不信任插件缓存的状态。"));
CH.push(h2("7.3  崩溃隔离三件套与熔断"));
CH.push(caption("表 8  资源限制（均以单个插件实例为边界）", "tab"));
CH.push(tbl(
  ["机制", "默认值", "超限行为"],
  [
    ["fuel metering（确定性指令预算）", "每事件 1 亿条指令；host_call 每次补给 1 千万", "trap：OutOfFuel，返回 Err，插件进入熔断计数"],
    ["epoch interruption（抢占）", "后台线程每 10 ms 递增全局 epoch；每事件 deadline 5 秒", "trap：DeadlineExceeded，防止 fuel 尚未耗尽时的长系统调用挂死"],
    ["内存上限（ResourceLimiter）", "线性内存 64 MB", "trap：OutOfMemory，等价于插件 OOM"],
    ["熔断策略", "1 小时窗口内 3 次 trap", "自动禁用（Tripped），系统通知 + 设置页标记，用户可手动重新启用"],
  ],
  [30, 34, 36]
));
CH.push(body("三件套覆盖了插件失能的全部已知形态：死循环由 fuel 确定性截停（epoch 作为兜底）；内存炸弹由 limiter 物理封顶；宿主函数中的长等待（未来网络 API）由 epoch 抢占。任何一种 trap 都只是 dispatcher 循环里的一次 Err 分支，主进程与消息管道完全无感——这正是选择 wasmtime 的核心收益。"));
CH.push(h2("7.4  生命周期状态机"));
CH.push(...codeBlock([
  '                 install()            enable()',
  '  [file .ccplugin] ----> INSTALLED --------> ACTIVE',
  '                            ^    ^              |',
  '                            |    |   disable()  |  trip x3 (auto)',
  '                            |    +--------------+-----------+',
  '                            |        re-enable()            v',
  '                            +------------------------- TRIPPED',
  '                            |',
  '                            | uninstall()',
  '                            v',
  '                       (removed + plugin_storage purged)',
]));
CH.push(caption("图 2  插件生命周期状态机（消息记录永久保留，卸载只清代码与私有存储）"));
CH.push(body("卸载语义刻意保守：插件发出的消息是聊天记录的一部分，永久保留；渲染时因插件缺失退化为占位条。私有存储随卸载级联清除，并在确认弹窗中明示。"));
CH.push(h2("7.5  热重载（开发模式）"));
CH.push(body([
  r("设置页提供\u201c插件开发者模式\u201d开关（默认关闭）。开启后，宿主对开发者目录（设置项 dev_dir）做文件监听（notify crate）：plugin.json 或 *.wasm 变更即销毁旧实例、重建新实例——Store 销毁即彻底回收线性内存与 fuel 状态，是最干净的热重载原语。为保留调试上下文，dev 模式维护一个 50 条容量的环形事件缓冲，重建完成后按序重放给新实例（投递时跳过已处理过的事件 ID 需要插件自己幂等，文档中明确要求）。前端无需刷新：plugin-list-changed 事件触发注册表更新，卡片即时切换新旧渲染器。"),
]));

// ═══════════════ 8 依赖与体积预算 ═══════════════
CH.push(h1("8  依赖清单与体积预算"));
CH.push(h2("8.1  Cargo.toml 增量"));
CH.push(body("Phase 1 实施时在 src-tauri/Cargo.toml 追加以下依赖（Phase 0 零新增）。wasmtime 的 feature 集刻意最小化，明确排除 wat（文本格式解析）、component-model 与各高级组件：", { after: 60, keepNext: true }));
CH.push(...codeBlock([
  '[dependencies]',
  '# 插件沙箱运行时：fuel + epoch 自 v9 起可用，',
  '# 锁定实施时 crates.io 最新稳定大版本（示意为 34）',
  'wasmtime = { version = "34", default-features = false, features = [',
  '    "cranelift",        # Cranelift 编译后端（无 Winch/LLVM）',
  '    "std",',
  '    "runtime",',
  '    "parallel-compilation",',
  ']}',
  '',
  'semver  = "1"    # 清单版本门控（Phase 0 即可引入）',
  'notify  = "8"    # 开发模式热重载文件监听（Phase 2）',
  '',
  '# 复用现有依赖，不新增：',
  '#   serde_json -- 事件与 API 载荷序列化',
  '#   zip        -- .ccplugin 解包（backup 模块同款）',
  '#   tokio      -- dispatcher 任务与有界通道',
  '#   tracing    -- 插件日志与熔断告警',
]));
CH.push(h2("8.2  体积预算"));
CH.push(caption("表 9  安装包体积增量估算（release + LTO + strip + opt-level=z）", "tab"));
CH.push(tbl(
  ["项", "增量", "阶段"],
  [
    ["Phase 0 预埋（事件常量/前缀分支/占位组件/两张空表）", "0 MB", "确认后立即"],
    ["wasmtime（最小 feature 集）", "约 +4~6 MB", "Phase 1"],
    ["semver", "约 +0.05 MB", "Phase 0/1"],
    ["notify（热重载）", "约 +0.1 MB", "Phase 2"],
    ["示例插件 group-vote.wasm（Rust, opt=z）", "约 +0.1~0.3 MB（随包分发时）", "Phase 1"],
  ],
  [56, 24, 20]
));
CH.push(body("结论：完整 Phase 1 落地后总体积增量约 5~7 MB，相对当前发布包约 25%~35%，仍在轻量区间；只装 Phase 0 的版本零增量。所有插件运行时开销（Engine 约 10 MB 常驻堆）只在第一个插件激活时发生，卸载全部插件后随实例一并释放。"));

// ═══════════════ 9 路线图 ═══════════════
CH.push(h1("9  分阶段实施路线图"));
CH.push(caption("表 10  四个阶段的范围、依赖与验收", "tab"));
CH.push(tbl(
  ["阶段", "内容", "新增依赖", "验收标准"],
  [
    ["Phase 0 预埋（1~2 天）", "事件常量与骨架模块；messaging 两处总线锚点（no-op）；前端 plugin: 前缀分支 + 降级占位；设置页插件空板块；plugin_registry / plugin_storage 两张空表迁移", "无", "npm run build 与 cargo test 全绿；行为与 v0.9 完全一致（回归零差异）"],
    ["Phase 1 MVP（1~2 周）", "wasmtime 加载器；ApiGate 与方法表；事件总线 dispatcher；DSL 渲染器（10 节点）；私有存储；群投票示例插件", "wasmtime, semver", "示例插件完成一次全链路投票；拔插件不留脏数据；死循环插件被 fuel 截停且主程序无感"],
    ["Phase 2 开发者体验（1 周）", "热重载；cchat-plugin-sdk crate；AssemblyScript 模板；开发者模式设置与日志面板", "notify", "改一行插件代码到界面刷新 < 3 秒；外部开发者按模板独立产出可运行插件"],
    ["Phase 3 生态（按需）", "access:network 域名白名单代理；minisign 签名校验；插件索引文件格式（市场预研）；AI 助手示例", "reqwest(复用 iroh 栈可选), minisign-verify", "签名插件全链路可验证；网络请求逐域名可审计"],
  ],
  [16, 42, 14, 28]
));
CH.push(body([
  r("Phase 0 是本设计的落地点，具体动作清单："),
  r("（1）events.rs 增加 PLUGIN_UI_UPDATE、PLUGIN_LIST_CHANGED 两个常量；（2）新建 plugin/ 模块，PluginEvent 枚举与总线骨架先行，dispatcher 为 no-op；（3）messaging 两处 NEW_MESSAGE 发射后追加 bus.emit（当前恒为空操作，零开销）；（4）ChatWindow 增加 plugin: 前缀分支与 PluginPlaceholder 组件；（5）SettingsModal 增加\u201c插件\u201d空板块；（6）数据库迁移 v-next 增加两张空表。全部改动不触碰任何现有逻辑分支，可随时整体 revert。"),
]));

// ═══════════════ 10 待确认决策点 ═══════════════
CH.push(h1("10  待确认决策点"));
CH.push(body("以下六个决策点需要在动手前确认。每项给出本设计的默认建议，若您对某项有不同意见，指出编号即可，其余按建议执行：", { after: 60, keepNext: true }));
CH.push(caption("表 11  决策点清单与默认建议", "tab"));
CH.push(tbl(
  ["#", "决策点", "选项", "默认建议"],
  [
    ["D1", "运行时路线", "wasmtime 单轨 / wasmtime + QuickJS 双轨", "单轨起步：接口已按运行时无关设计，双轨留到有真实脚本插件需求时再评估"],
    ["D2", "权限粒度", "全局授权 / 进一步按聊天授权（仅某群可读）", "v1 全局粒度；表结构预留 chat 级授权列，避免早期复杂度"],
    ["D3", "DSL 节点范围", "10 节点起步 / 直接上更丰富的 20+ 节点", "10 节点：覆盖投票、接龙、AI 问答卡片；宁可初期手动补节点也不开表单类大口子"],
    ["D4", "Phase 0 范围", "仅事件骨架 / 全部六项预埋", "全部六项：一次迁移到位，后续阶段不再动数据库与消息管道"],
    ["D5", "分发方式", "手动 .ccplugin 文件 / 内置在线索引", "v1 手动文件 + 明文的安装校验；市场是 Phase 3 议题"],
    ["D6", "签名机制时机", "v1 只预留字段 / Phase 1 即启用 minisign", "v1 只预留字段：先让生态跑起来，签名在出现第三方分发场景时收紧"],
  ],
  [6, 16, 34, 44]
));
CH.push(body("确认以上决策点后，我将按第 9 章 Phase 0 清单开始实施：先提交 Rust 侧骨架与前端占位分支（含全部回归测试），再在您验收预埋层后进入 Phase 1 的 wasmtime 加载器。", { after: 200 }));

// ═══════════════ assembly ═══════════════
const pgSize = { width: 11906, height: 16838 };
const pgMargin = { top: 1440, bottom: 1440, left: 1701, right: 1417 };

function pageFooter() {
  return new Footer({
    children: [new Paragraph({
      alignment: AlignmentType.CENTER,
      children: [new TextRun({ children: [PageNumber.CURRENT], size: 18, color: "888888", font: { ascii: "Calibri" } })],
    })],
  });
}
function docHeader() {
  return new Header({
    children: [new Paragraph({
      alignment: AlignmentType.CENTER,
      children: [new TextRun({ text: "C-Chat 插件系统架构设计 · v0.1 评审稿", size: 16, color: "999999", font: { eastAsia: "Microsoft YaHei", ascii: "Calibri" } })],
    })],
  });
}

const doc = new Document({
  creator: "C-Space AI Project Lab",
  title: "C-Chat 插件系统架构设计 v0.1",
  styles: {
    default: {
      document: {
        run: { font: { ascii: "Times New Roman", eastAsia: "SimSun" }, size: 24, color: "000000" },
        paragraph: { spacing: { line: 312 } },
      },
      heading1: {
        run: { font: { ascii: "Arial", eastAsia: "SimHei" }, size: 32, bold: true, color: P.primary },
        paragraph: { spacing: { before: 400, after: 180, line: 312 }, outlineLevel: 0 },
      },
      heading2: {
        run: { font: { ascii: "Arial", eastAsia: "SimHei" }, size: 28, bold: true, color: P.primary },
        paragraph: { spacing: { before: 280, after: 130, line: 312 }, outlineLevel: 1 },
      },
      heading3: {
        run: { font: { ascii: "Arial", eastAsia: "SimHei" }, size: 24, bold: true, color: P.primary },
        paragraph: { spacing: { before: 220, after: 100, line: 312 }, outlineLevel: 2 },
      },
    },
  },
  sections: [
    // ── Section 1: cover (margin 0, no footer) ──
    {
      properties: { page: { size: pgSize, margin: { top: 0, bottom: 0, left: 0, right: 0 } } },
      children: buildCoverR2({
        palette: P,
        title: "C-Chat 插件系统架构设计",
        englishLabel: "PLUGIN SYSTEM DESIGN",
        subtitle: "Plugin Architecture Proposal · v0.1 评审稿",
        metaLines: [
          "文档状态：待评审（确认后进入 Phase 0 预埋）",
          "适用版本：C-Chat v0.10 预埋 / v1.0 完整实现",
          "2026 年 11 月 8 日",
        ],
        footerRight: "C-Space AI Project Lab · c-chat",
      }),
    },
    // ── Section 2: TOC (Roman) ──
    {
      properties: {
        type: SectionType.NEXT_PAGE,
        page: { size: pgSize, margin: pgMargin, pageNumbers: { start: 1, formatType: NumberFormat.UPPER_ROMAN } },
      },
      footers: { default: pageFooter() },
      children: [
        new Paragraph({
          alignment: AlignmentType.CENTER,
          spacing: { before: 480, after: 360 },
          children: [new TextRun({ text: "目  录", bold: true, size: 32, font: { eastAsia: "SimHei", ascii: "Times New Roman" }, color: "000000" })],
        }),
        new TableOfContents("Table of Contents", { hyperlink: true, headingStyleRange: "1-2" }),
        new Paragraph({
          spacing: { before: 200 },
          children: [new TextRun({
            text: "注：本目录由域代码生成。编辑文档后请在目录上点击右键并选择\u201c更新域\u201d，以刷新页码。",
            italics: true, size: 18, color: "888888", font: { eastAsia: "Microsoft YaHei", ascii: "Calibri" },
          })],
        }),
        // 正文位于独立的 NEXT_PAGE 分节，此处不再追加 PageBreak（避免空白页）
      ],
    },
    // ── Section 3: body (Arabic, start 1) ──
    {
      properties: {
        type: SectionType.NEXT_PAGE,
        page: { size: pgSize, margin: pgMargin, pageNumbers: { start: 1, formatType: NumberFormat.DECIMAL } },
      },
      headers: { default: docHeader() },
      footers: { default: pageFooter() },
      children: CH,
    },
  ],
});

Packer.toBuffer(doc).then(buf => {
  fs.writeFileSync("/home/z/my-project/download/C-Chat插件系统架构设计-v0.1.docx", buf);
  console.log("DOCX written:", buf.length, "bytes");
});
