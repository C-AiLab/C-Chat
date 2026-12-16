# CONFIG_PORTABILITY.md — `.ccconfig` 配置导出/导入（B1 实现）

- 实现：`src-tauri/src/config_portability.rs` + 前端 `src/components/ConfigPortability.tsx`
- 设计定稿：仓库根 `CONFIG_PORTABILITY_DESIGN.md`（B0）。本文档是面向使用者与后续维护者的实现说明书。
- 一句话：`.ccconfig` 迁的是**环境**（设置 + 插件清单与三态授权 + UI 偏好）；**身份与内容**（密钥、聊天记录、好友/群）走既有的 `.ccdata` 加密备份，两者绝不混装。

## 1. 包格式

`*.ccconfig` 是一个 ZIP，**条目白名单恰好三条以内**：

| 条目 | 说明 |
|---|---|
| `manifest.json` | 永远明文。结构信封（见下） |
| `payload.json` | 默认方案的明文载荷 |
| `payload.bin` | 可选加密信封（勾选口令时替代 `payload.json`） |

多一个条目、两个 payload 并存、重名条目、目录条目 → **整包拒绝**。这是防夹带的第一道门（D1）。

### manifest.json（严格模式）

```json
{ "format_version": 1,
  "generator": "c-chat/0.9.0",
  "encrypted": false,
  "sections": [
    { "name": "ui_prefs",        "schema_version": 1, "sha256": "…" },
    { "name": "profile_settings","schema_version": 1, "sha256": "…" },
    { "name": "plugins",         "schema_version": 1, "sha256": "…" } ],
  "payload_sha256": "…" }
```

- serde 上带 `deny_unknown_fields`：**信封必须严格**——未知字段、缺字段、类型错误一律整包拒绝。信封是结构信任锚；载荷侧才谈宽容（见 §2）。
- `sections[].sha256` 覆盖对应节的**规范化 JSON**（对象键排序、紧凑分隔），因此校验与导出方的字段书写顺序无关，节内任何篡改（含对未知字段的篡改）都会被察觉。
- `payload_sha256` 覆盖 `payload.json` 的原始字节（加密包在解密之后校验）。

### payload（宽容读 / 严格写）

三个节，每节自带 `schema_version`：

- `ui_prefs`：`prefs` 为白名单键值（见 §3）。
- `profile_settings`：`settings` 为白名单键值。
- `plugins`：`plugins[]` 每行 `id / version / tier / ext_kind / state / manifest_json / grants{权限: allow|ask|deny}`。`manifest_json` 原样携带，**导入侧重新 `Manifest::parse` + `validate`，从不信任导出侧的校验结论**（D4）。

载荷节结构**不加** `deny_unknown_fields`（B0 D5）：新版写入的额外字段，旧版 serde 丢弃后照常读出已知部分——宽容读；导出端只写已定义字段——严格写。

**严格/宽容的边界（B1.1 澄清）**：`deny_unknown_fields` 只加在 `manifest.json`（信封）上——目的有二，防篡改与防误声明，未知字段一律整包拒绝；三个 payload 节**不加**——目的是向前兼容，旧版本读新版本包时 serde 丢弃节内不认识的字段，不认识的整节由 §2 的节门跳过并报告。两半合起来即"信封严格、载荷宽容"，与 B0 D5（宽容读/严格写）不冲突：D5 约定的是载荷侧的读写策略，信封从来都是结构信任锚。另注意宽容不等于盲区：节哈希按节内**全部**字段（含旧版本不认识的字段）的规范化 JSON 计算，节内任何未知字段的篡改仍会被察觉。

### 加密信封（可选，D2）

```
magic "CCCFG" | ver(1) | salt16 | nonce12 | payload_len u64 ‖ AES-256-GCM( Argon2id(口令, salt), payload.json )
```

与 `.ccdata` 完全同款原语（`crate::backup::derive_config_key`，Argon2id 默认参数 + AES-256-GCM），仅 magic 与语义不同（配置包不绑定账户）。口令只存在于内存，导出/导入完成即焚，**绝不落盘**。错误口令 → 明确报错、零写入。

加密包每次导出字节不同是预期（salt/nonce 随机），解密后内容一致——校验"两包是否同一配置"要看解密后的 `payload.json`，不要 diff 密文字节（对照：明文包的确定性导出见 §6 `export_payload_bytes_are_deterministic`）。

## 2. 兼容策略（版本与迁移链）

读包顺序（`parse_package`）：

1. `format_version == 0` → 拒绝；**大于当前支持的版本 → 整包拒绝并报"来自更新版本，请先升级 C-Chat"**。
2. zip 条目白名单 → manifest 严格解析 → 加密一致性（`encrypted` 标志 vs 实际条目）→ 解密（如需）→ `payload_sha256` 整体校验。
3. **节的完整性先于一切变换**：逐节按声明交叉核对 + 哈希校验（按"原样写入"的字节算，迁移发生之前）。
4. 节级 `schema_version` 门：
   - 高于当前 → **跳过该节并报告**（部分导入，UI 明确列出）；
   - 低于当前 → 走 `SectionMigration` 迁移链升级后再读；
   - 未知节名（如 v1.1 预留的 `plugin_storage`）→ 跳过并报告；
   - 本机认识的节出现在载荷里却不在 manifest 声明 → 拒绝（无法验证完整性的数据不让进门）。
5. `format_version` 低于当前 → 走 `FormatMigration` 迁移链逐步升到当前版本。
6. 宽容 typed 解析 → 逐行插件校验（坏行跳过 + 警告，不毁整包）。

**迁移链现状**：v1 是最老版本，生产链为空数组——框架先行，v1.1+ 注册步骤即可生效，无需改读包代码。两条链都是纯函数表（`fn(&mut Value) -> Result`），测试通过注入假想的 v2 读端与节迁移步骤证明管线贯通（见 §6）。

**同 schema_version 加字段的契约**：新版若在同一 `schema_version` 内给某节新增字段，旧版可读（宽容读）但该节哈希仍按原始字节校验——成立；若改**已有**字段语义则必须升 `schema_version`。

## 3. 白名单（红线在这里落地）

导出/导入两侧都只认识白名单，越界键直接丢弃并警告：

| 节 | 白名单 |
|---|---|
| `profile_settings` | `privacy_mode`、`relay_addr`、`language` |
| `ui_prefs` | `cchat-lang`、`cchat-dark`、`cchat-theme-color`、`cchat-texture`、`cchat-notify-content`、`cchat-muted-chats` |

**永不进包**（§3 红线逐条对应实现）：`identity.key`/`x25519.key`/群密钥（不读）、`messages`/`file_transfers`（不读）、`plugin_audit`/`ext_fingerprints`（不读；指纹必须随重装重算）、`compliance_accepted`（白名单外——合规确认逐机发生，导入后 UI 提示"需重新确认"）、`dev_mode`（开发者模式仅限本机本账号，settings 白名单外）、`profiles.json`/`.active`（D8：不导 Profile 结构）、未读角标、票据。

**插件本体与 KV**：只导清单不打包（防"从导入包执行任意代码"）；各插件 `storage.db` v1 不导（B0 §9-1 拍板，`plugin_storage` 节位已预留）。

## 4. 安全边界（为什么密钥不导）

1. **密钥永不进配置包**。身份迁移的唯一正道是 `.ccdata`（强加密 + 口令）。配置包定位"低敏可分享"——混入密钥等于制造身份窃取向量。包内任何字段都不构成身份凭据。
2. **导入包是数据不是代码**。manifest/payload 是 JSON（或其密文）；宿主不从包内加载、执行、落位任何可执行内容；zip 条目白名单三枚，多一枚即拒。
3. **L4 仪式不可被导入短路**（红线③）：tier-4 条目无论包内状态是什么，导入后一律 `state=disabled`、`fault_note="config-import: re-authorization required (L4 ritual)"`；授权行只是**记录还原**（恢复的是 allow/ask/deny 三态记录，激活时仍走 Ask/密码票据门）；`ext_fingerprints` 不迁移，包在本机也无指纹 → 激活必被拒，必须重装 `.ccext` 当场重算指纹 + 走完整密码票据仪式。
4. **导入不自动授权**：恢复的授权映射仍受确认面板的逐项覆盖勾选约束（默认跳过已存在插件）。
5. **原子性**（D9）：`preview`（零写入，token 仅内存，15 分钟过期）→ `apply`（单条 `BEGIN IMMEDIATE` 事务，任一语句失败整体回滚；事务里同时写 settings/plugins/plugin_grants + `plugin_audit` 审计行）。
6. **多 Profile 隔离**（D7）：导入目标必须注册在 profiles 注册表；非活跃账户直接开它自己的 data.db，其他账户的库一个字节不碰（测试断言逐表相等）。

## 5. 手动恢复方式

- **明文包可以直接看**：`.ccconfig` 就是 zip——`unzip -p xxx.ccconfig manifest.json` 看清单，`unzip -p xxx.ccconfig payload.json | jq` 逐节检查。这是"默认不加密"的直接收益：迁移出问题可以先肉眼诊断。
- **没有 UI 也能恢复**（如只迁设置）：明文包里 `payload.json → profile_settings.settings` 的三个键，手工 `INSERT OR REPLACE INTO settings` 即可；插件清单行同理（`plugins`/`plugin_grants` 表，参照 §1 列名）。加密包没有口令则无法恢复——这正是可选加密的语义。
- **想撤销一次导入**：v1 没有自动快照（配置包语义就是覆盖迁移）；靠 `.ccdata` 备份或重新导出旧机器的 `.ccconfig` 再导回来。
- **插件显示"待安装"红灯**：包内清单行已恢复但本机 `plugins/<id>/` 没有包体 → 从原渠道重装（tier-1 `.ccplugin` 直接装；tier-4 `.ccext` 走完整仪式）。

## 6. 测试覆盖（`cargo test --bin main`，模块 `config_portability::tests`）

| 测试 | 覆盖 |
|---|---|
| `export_import_roundtrip_restores_state` | 往返一致：3 设置 + 2 tier-1 + 1 tier-4 → 清空 → 导入 → 逐项断言；合规不导出、密钥不出现、tier-1 状态/授权完全还原 |
| `format_migration_chain_v1_read_by_v2` | v1 包 + 注入 1→2 步骤的"v2 读端" → 迁移生效（值被改写）；同包 v1 读端不受影响 |
| `newer_format_package_is_rejected` | 手工构造 `format_version: 2` 的包 → v1 读端明确报"newer" |
| `section_schema_migration_and_skip` | 节 schema 1→2 迁移生效；schema 2 的节被 v1 读端跳过并报告（部分导入） |
| `corrupt_packages_are_rejected` | 截断 zip、manifest 缺字段、manifest 未知字段、额外条目、双 payload 并存、节哈希不符、整体哈希不符、已声明节缺失、未知节跳过 |
| `encrypted_package_and_wrong_password` | 加密往返；错误口令/未给口令分别明确报错；密文不含明文痕迹 |
| `cross_profile_import_does_not_leak` | CCHAT_HOME 隔离环境：A 导出 → 导入 B → A 三表逐字节未变；账户解析只认注册表 |
| `apply_failure_rolls_back_everything` | 注入违反 CHECK 约束的授权行 → 事务整体回滚，现状逐项相等 |
| `invalid_plugin_rows_are_skipped_not_fatal` | 未声明权限的伪授权/版本不一致/非法 state → 该行拒绝 + 警告，整包仍可导入；包内 `compliance_accepted` 被白名单丢弃 |
| `duplicate_plugin_ids_reject_all_entries` | 重复 id → 全部条目拒收 |
| `preview_summary_reports_conflicts_and_notes` | 冲突/新增分流、版本不一致标记、待安装清单、L4 清单、合规提示、默认跳过已存在 |
| `cross_profile_import_positive_roundtrip` | B1.1：**正向**断言——A 导出 → 导入 B，B 的设置/插件行/授权逐项等于导出源（L4 按红线③落 disabled+重授权注）；**反向**断言——A 三表逐字节未变 |
| `export_payload_bytes_are_deterministic` | B1.1：同一状态连续导出两次，两包的 `payload.json` 与 `manifest.json` 条目字节一致（BTreeMap 确定性序列化的直接证据）；加密信封按设计两两不同（每次新 salt/nonce） |
| `preview_tokens_live_in_memory_and_expire` | B1.1：预览 token 仅存进程内存 map，15 分钟 TTL 惰性清理（`prune_stale`），消费即移除（一次性语义） |

另：`db::tests` 中有事务助手的行为级测试；`backup` 模块的 Argon2id/AES-GCM 原语测试继续覆盖加密信封的密码学部分。

## 7. 命令面（IPC）

| 命令 | 语义 |
|---|---|
| `export_config(ui_prefs_json, dest_path, password?)` | 前端收集 ui_prefs（Rust 侧再过一遍白名单）→ 组包 → `write_atomic` 落盘 |
| `preview_config_import(path, password?, target_account_id?)` | 解析 + 校验 + 冲突计算，**零写入**，返回一次性 token + 摘要 |
| `apply_config_import(token, overwrite_plugin_ids)` | 消费 token（一次性）→ 单事务应用 → 返回 ui_prefs 供前端回写 localStorage + 需重新确认清单 |
| `cancel_config_import(token)` | 丢弃预览 |

前端流程（`ConfigPortability.tsx`）：预览面板展示"将导入什么"（设置逐项 old→new 对比、插件冲突勾选、L4/合规/跳过节计数）并明示预览有效期 15 分钟 → 确认导入 → done 屏醒目显示"**请重启 C-Chat 使配置生效**"（privacy/中继有变化时附加说明），仅保留"关闭"一个动作——给用户唯一的明确下一步，不提供任何"继续导入"入口（生效方式详见 §8）。

## 8. 导入生效方式（B1.1 补齐的验证盲区）

apply 成功之后各部分**何时生效**，逐项如下（"即时"指当前进程内立刻可见，"重启"指需要重启 C-Chat）：

| 生效对象 | 生效方式 | 机制（代码锚点） |
|---|---|---|
| 设置 `privacy_mode` / `relay_addr` | **重启** | 值在网络端点启动时快照（`network/mod.rs` 的 `PrivacyGuard::from_db` 与 `resolve_relay_mode`），进程内不重读；apply 返回 `restart_hint=true`，前端据此在 done 屏附加说明 |
| 设置 `language` | 即时 | 每次原生命令调度时读取（`plugins/mod.rs::execute_native`） |
| 插件 DB 行（清单/三态授权/状态/审计） | 即时落库 | `apply_plan` 单事务写 `plugins`/`plugin_grants`/`plugin_audit` |
| 插件卡片与授权面板显示 | 即时刷新 | apply 命令尾部 `emit_registry_changed()` → 前端 `PluginsSettings`/权限中心监听 `plugin-registry-changed` 重拉 `plugin_list` |
| 插件运行时（wasm 实例装载/卸载） | **重启** | 导入不触碰运行时：不调用 `enable_from_db`/`remove_runtime`。导入标记 enabled 的插件在下次启动由 `load_startup_plugins` 装载；导入前在跑的插件也不会被热停用。用户在卡片上手动开关一次可等价达成同样结果 |
| ui_prefs（七键 localStorage） | 前端即时写回 + **重启生效** | apply 返回白名单键值，`ConfigPortability.tsx` 写入 localStorage；但 Zustand store 仅在创建时读 localStorage（`appStore.ts` 初始状态），当前会话内界面不随之变化 |

结论是**重启路径**：done 屏据此固定显示重启提示，只保留"关闭"。不选热重载是审慎决定——热加载导入标记 enabled 的插件等于让导入包自动获得运行时，与"导入不自动授权"的确认面板哲学相悖；ui_prefs 全量热同步则要重放七个偏好到 store 与 i18n，收益仅限于免一次重启。

## 9. 预览 token 生命周期

| 阶段 | 行为 |
|---|---|
| 存储 | **仅进程内存**（`PENDING: OnceLock<Mutex<BTreeMap>>`），绝不落盘——无文件可清理，进程退出即消失，也因此无需任何启动时清理逻辑 |
| 产生 | `preview_config_import` 解析成功时生成（UUID v4） |
| 有效期 | 15 分钟（`TOKEN_TTL`）；过期条目在下一次任意 preview/apply/cancel 调用时惰性清理（`prune_stale`） |
| 消费 | 一次性：apply 从 map 移除后才执行（成功失败都不返还）；cancel 显式移除；同一 token 不能应用两次 |
| 过期后 | apply 返回 `unknown or expired import token — run the preview again`，前端转为本地化提示并引导重新选择文件 |
| 附带性质 | token 里存的是解析后的 payload 快照：预览与 apply 之间磁盘上的包文件被篡改也不影响 apply 用的是预览时校验过的内容 |

## 10. 已知限制

- 前端面板未在真实 Tauri 应用中点击验证，命令层为薄封装，核心逻辑经自由函数直测。
