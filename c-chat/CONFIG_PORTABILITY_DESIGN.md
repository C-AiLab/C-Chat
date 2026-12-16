# CONFIG_PORTABILITY_DESIGN.md — 配置导出/导入设计方案（B0）

- 日期：2026-11-19 · 基于 `c-chat` @ `ec82bbb` 的源码盘点（B0 侦察）
- 定位一句话：**换机一键重建"环境"（设置 + 插件清单与授权 + UI 偏好）；不迁"身份"与"内容"**——那两样已有专属通道（`.ccdata` 加密账户备份 / 端到端加密社交图谱）。
- 本文档是 B1 实现前的设计定稿草案，§9 列出 4 个待确认决策点。

---

## 1. 现状底座：已有什么、缺什么

代码库已有一条完整的"导出/导入"线，但语义是**单账户全量加密备份**：

- `export_backup`/`restore_backup`/`cancel_restore`/`finish_restore`（`src-tauri/src/commands/mod.rs:919-959`）
- `.ccdata` 格式（`src-tauri/src/backup/mod.rs:29-38,74-190`）：Argon2id(口令,salt)+AES-256-GCM 加密的 zip，v2 头绑定 account_id，恢复走 staging+重启交换，**包含整个活跃 Profile 目录（含两把私钥、群密钥、全部聊天记录 DB）**。

**缺口**（= 本功能要补的）：`.ccdata` 不含——全局插件目录（包本体+各插件 storage.db）、任何账户的启用/授权状态之外的部分也含不了（它只备份"当前活跃"账户）、WebView localStorage（UI 主题/语言/免打扰/未读，实际落在 WebView2 用户数据目录而非 `.cchat-data`——`appStore.ts:206-208` 的注释与 Tauri v2 实际行为不符，已盘点确认全仓无 webview `data_directory` 定制）、`profiles.json`/`.active`。即：用户换机后即使逐账户 `.ccdata` 迁移，**插件要逐个重装重授权、界面偏好全丢**。

**关系矩阵**：

| | `.ccdata` 账户备份（已有） | `.ccconfig` 配置导出（本设计） |
|---|---|---|
| 身份密钥 | ✅ 加密携带 | ❌ 绝不携带 |
| 聊天记录 | ✅ | ❌ |
| 好友/群/邀请码 | ✅ | ❌ |
| 设置项（Rust settings 表） | ✅（整库带走） | ✅ 白名单 |
| UI 偏好（localStorage） | ❌ | ✅ 白名单 |
| 插件清单/启用/三态授权 | ❌（在账户 DB 但仅限当前账户，且**不含**全局包目录） | ✅（跨账户共享的全局目录由清单驱动重装） |
| 加密 | 强制（口令） | 默认不加密，可选口令加密 |
| 产物敏感性 | 高（含私钥） | 低（无密钥无内容） |

## 2. 持久化状态盘点结论（B0 侦察摘要）

存储位置地图（完整 12 维度盘点见侦察记录，此处仅列与本设计相关的裁定）：

```
<exe>/.cchat-data/
├─ profiles.json / .active / ext_health.json / logs/        【全局】
├─ plugins/ <id>/（包本体 + storage.db 每插件 KV）【全局，跨账户共享】
│   └─ _staging*/ inbox/
└─ profiles/<account>/
    ├─ data.db     【按 Profile】users/friends/groups/messages/settings/
    │              plugins/plugin_grants/ext_fingerprints/plugin_audit/…
    ├─ identity.key / x25519.key / extensions/(黑名单等)
    └─ …
WebView2 用户数据目录（按 identifier，非 .cchat-data）   【全局】localStorage
```

关键作用域事实：
- 插件**包本体与 storage.db 是全局的**（跨账户共享，`main.rs:832-836`）；**启用状态与三态授权在每账户 data.db**（`plugins`/`plugin_grants` 表，db/mod.rs:311-327）。
- 前端 localStorage 只能由前端读写（Rust 侧不可达）→ 导出/导入的 ui_prefs 节必须由前端收集/回写（§6 架构）。
- `ext_fingerprints`（安装时 SHA-256 指纹，db/mod.rs:348-356）**不迁移**：重装本体时重新计算，导入包里的指纹既无意义也不该被信任。
- 临界授权票据（`privileged.rs:122-217`）只在内存、5 分钟 TTL，天然不参与导出。

## 3. 可导出 / 不可导出裁定（红线）

**导出（三节 payload）**

| 节 | 内容 | 作用域 | 来源 |
|---|---|---|---|
| `ui_prefs` | localStorage 白名单：`cchat-lang`、`cchat-dark`、`cchat-theme-color`、`cchat-texture`、`cchat-notify-content`、`cchat-muted-chats`（`cchat-dev-mode` 已移出：开发者模式仅限本机本账号，存 settings.dev_mode，不进包） | 全局（WebView） | 前端收集（`appStore.ts:239-242,262,271`） |
| `profile_settings` | settings 表白名单：`privacy_mode`、`relay_addr`、`language` | 目标 Profile | Rust 读 data.db（user/mod.rs:219-234） |
| `plugins` | tier1+tier4 清单：id/version/tier/ext_kind/state/manifest_json/三态授权（含 critical） | 目标 Profile | Rust 读 plugins+plugin_grants 表 |

**不导出（红线，逐项理由）**

| 项 | 理由 |
|---|---|
| `identity.key`（ed25519 种子）、`x25519.key` | 身份=peer_id 之源。配置包定位低敏可分享，混入密钥等于制造身份窃取向量；需要带身份迁移 → `.ccdata`（强加密+口令不落盘） |
| `groups.secret`（群对称密钥） | 同上；且离开账户 DB 单独导出无意义 |
| `users.password_hash` | 凭据材料；目标机器账户口令独立 |
| `messages` 内容 / `file_transfers` | 隐私+体积；与 `.ccdata` 定位重叠 |
| `pending_deliveries`、`known_addresses` | 机器与网络状态相关，导出无意义 |
| `plugin_audit`、`ext_fingerprints` | 审计日志不跨机；指纹必须随重装重算（信任锚在本机安装仪式） |
| `safety_shown_*`、`xpub_*` | 好友会话状态与对端公钥缓存，账户绑定（不随配置走） |
| `compliance_accepted` | 法律合规确认应逐机发生（待确认点 §9-4） |
| `cchat-unread-<peerId>` | 未读角标属账户会话状态，非偏好 |
| 插件包本体（wasm/dist/原生库）、各插件 storage.db | §4 专节 |
| `profiles.json`、`.active`、Profile 元数据 | §5-D8：不导身份结构，杜绝"半身份"假象 |
| `ext_health.json`、黑名单、票据 | 安全台账与运行时状态，不迁移 |

## 4. 插件本体：只导清单，不打包（红线②）

- **体积**：包本体可数十 MB（一个图形类扩展的前端资源就有数百 KB，再随包带一份原生库）。
- **安全**：仓库无代码签名体系，完整性靠"安装时 SHA-256 指纹 + 激活时重验"。若导出包携带可执行体并允许导入侧直接落位，等于绕过 `ext_confirm_install` 的密码票据门与指纹仪式，**从导入包执行任意代码**——直接违反红线"不执行导入包里的任意代码"。L4 原生 DLL 尤其不可。
- **结论**：导出 = 清单（装过什么、版本、启用状态、三态授权）。导入后：
  - 本机已有同 id 本体 → 恢复其 state 与授权（经确认面板）；
  - 本机没有 → 落一条 `state=disabled`、`fault_note="config-import: awaiting package"` 的清单行，`plugin_list` 现有 on-disk 重校验（mod.rs:1163-1170）会如实显示红灯"待安装"；用户从原渠道重新安装（tier4 仍走完整密码票据仪式，指纹当场重算）。
  - 各插件 storage.db（游戏进度、机器人配置）：**v1 不导**（§9-1 待确认；sections 机制已为 v1.1 的 `plugin_storage` 节预留扩展位）。

## 5. 设计决策（D1-D10）

- **D1 格式**：单文件 `*.ccconfig` = ZIP，固定条目三枚以内：`manifest.json` + `payload.json`（明文方案）或 `payload.bin`（加密信封）。**出现任何额外条目 → 拒绝整包**（严格白名单，防夹带）。
- **D2 可选加密**：默认明文（内容低敏：无密钥、无消息）；UI 提供"使用口令加密"。加密信封复用 `.ccdata` 同款原语：`magic "CCCFG" | ver(1) | salt16 | nonce12 | payload_len u64 ‖ AES-256-GCM(Argon2id(口令,salt), payload.json)`。口令仅存内存，导出/导入完成即焚，绝不落盘。
- **D3 manifest.json**：
  ```json
  { "format_version": 1,
    "generator": "c-chat/0.9.0",
    "encrypted": false,
    "sections": [
      { "name": "ui_prefs",       "schema_version": 1, "sha256": "…" },
      { "name": "profile_settings","schema_version": 1, "sha256": "…" },
      { "name": "plugins",        "schema_version": 1, "sha256": "…" } ],
    "payload_sha256": "…" }
  ```
  导入时逐节校验 sha256（防单节损坏/篡改），`payload_sha256` 校验整体。
- **D4 payload 节形状**：每节自带 `schema_version`；`plugins[].grants` 为 `{权限名: "allow"|"ask"|"deny"}` 映射；`manifest_json` 原样携带（导入侧重新 `validate()`，**不信任导出侧的校验结论**）。
- **D5 跨版本兼容**：`format_version` 高于当前支持 → 整包拒绝 + 明确报错"来自更新版本的 C-Chat，请先升级"。节级 `schema_version` 高于当前 → 跳过该节、报告"部分导入"。低于当前 → 迁移函数链 `migrate_section(name, from, value) -> value`（B1 落 v1 桩 + 单测框架）。未知字段：**宽容读**（serde 节结构不加 `deny_unknown_fields`，前向兼容——新版多写的字段旧版可读已知部分）+ **严格写**（导出端只写已定义字段）；`manifest.json` 自身的关键字段缺失/类型错 → 整包拒绝。
- **D6 导入冲突**：
  - 同 id 插件已存在：默认**跳过**（保留本机现状）；确认面板逐项可勾"覆盖状态与授权"；版本不一致额外提示（不自动升降级）。
  - 设置项：配置迁移语义 = 覆盖，但面板先展示 diff（旧值 → 新值）。
  - Profile 同名冲突：不存在——v1 不创建/不修改任何 Profile 结构（D8）。
  - localStorage：白名单 key 直接覆盖。
- **D7 Profile 隔离**：导入面板选择**目标 Profile**（默认当前活跃账户）。`profile_settings` 与 `plugins`/`plugin_grants` 全部写入该账户的 data.db；其余账户 DB 不被触碰。`ui_prefs` 写 WebView localStorage（按其现状本就是全局层——`cchat-muted-chats` 等键现有代码即不分账户，本设计如实沿用，不放大也不缩小现状语义）。
- **D8 不导 Profile 结构**：不带密钥的账户元数据（用户名/头像）是"半身份"（同名同头像但 peer_id 不同），导入只会制造身份混淆。多账户迁移的正确姿势 = 逐账户 `.ccdata`。
- **D9 原子性**（复用启动事务思路）：导入分两步命令——
  1. `preview_config_import(path, password?) -> ImportPreview`：解包到尺寸/条目受限的 staging → manifest/节哈希校验 →（解密）→ payload 全量解析 + 冲突计算，返回"将导入什么"（面板数据源）。**此步零写入**。
  2. `apply_config_import(token, choices)`：token 为一次性内存票据（同插件安装 staging 风格）；在一个 SQLite 事务内 upsert settings / plugins / plugin_grants，任一失败整体回滚；成功后前端回写 localStorage（幂等，失败可重试不影响 DB 原子性）。
  - 任何校验失败 → 现有配置零改动。
- **D10 导出流程**：前端收集 `ui_prefs` → `export_config(ui_prefs_json, path, password?)`：Rust 读活跃 Profile 的两节白名单 → 组包（固定字段顺序序列化、条目内 key 排序，保证同状态导出内容确定）→ 可选加密 → 原子写（tmp+rename，复用 `write_atomic` 思路 main.rs:335-340）。

## 6. 实现落点（B1 蓝图，本轮不写代码）

- Rust：`src-tauri/src/backup/config_portability.rs`（或独立 `config_portability/mod.rs`）：schema（serde + `format_version`）、导出组包、导入校验/预览/应用、迁移函数链。注册命令：`export_config` / `preview_config_import` / `apply_config_import` / `cancel_config_import`。
- 前端：`SettingsModal` 增加"导出配置 / 导入配置"入口（与既有"导出备份"文案明确区分）；导入确认面板（三节摘要 + 冲突清单 + 覆盖勾选）；完成提示（即时生效项 / 需重启或重连生效项如 `relay_addr`）。i18n 双语（zh-CN / en-US）。
- 复用面：`.ccdata` 的 Argon2id+AES-GCM 原语、`write_atomic`、staging+token 模式、插件安装器的 zip 防护（条目数/总量/zip-slip 检查，mod.rs:59-62,266-272 同款参数照搬）。

## 7. 安全边界（B2 文档将原文展开）

1. 密钥永不进配置包：身份迁移的唯一正道是 `.ccdata`（强加密）。导出配置包里的任何字段都不构成身份凭据。
2. 导入包是**数据不是代码**：manifest/payload 均为 JSON（或其密文）；宿主不从包内加载、执行、落位任何可执行内容；zip 条目白名单三枚，多一枚即拒。
3. 插件本体必须重装：tier4 安装仪式（指纹+密码票据）不可被导入流程短路；`ext_fingerprints` 不迁移。
4. 导入不自动授权：恢复的授权只是记录还原，仍受用户在确认面板上的显式勾选约束；critical 权限行恢复后行为不变（激活时仍走 Ask/票据门）。
5. 口令（可选加密）仅在内存，导出导入完成后即焚；错误口令 → 明确报错、零写入。

## 8. 测试计划（B1 验收）

1. **往返一致**：构造状态（含 2 个 tier1 + 1 个 tier4 插件、若干设置、UI 偏好）→ 导出 → 清空（settings 白名单键、plugins/plugin_grants 表、localStorage）→ 导入 → 逐项断言相等。
2. **恶意/损坏矩阵**：截断 zip、坏 CRC、manifest 缺字段、`format_version=999`、节 sha256 不符、节 schema_version 超前（跳过+报告）、未知字段（宽容+告警）、额外 zip 条目（拒整包）、伪 `plugins[].grants` 含未声明权限（导入侧按 manifest_json 重校验拒绝该插件行）。
3. **跨 Profile 不越界**：导出 A → 导入到 B → 断言 A 的 data.db 逐表未变。
4. **加密路径**：错误口令报错零写入；正确口令成功；全程无口令落盘（无新增持久化文件）。
5. **回滚**：apply 阶段注入失败（如表约束）→ 事务整体回滚，现状逐项相等。

## 9. 待确认决策点（请拍板）

| # | 决策点 | 本方案倾向 | 备选 |
|---|--------|-----------|------|
| 1 | 插件 storage.db（KV 数据，含游戏进度） | v1 不导，sections 预留 `plugin_storage` 扩展位 | v1 就做逐插件可选勾选导出（范围+1 天） |
| 2 | Profile 结构/元数据 | 不导（D8），多账户走逐账户 `.ccdata` | 导"账户名列表"纯展示信息（易造成半身份误解，不推荐） |
| 3 | 默认不加密+可选口令加密 | 采纳（内容低敏） | 默认强制加密（更保守，牺牲"可随手检查包内容"） |
| 4 | `compliance_accepted` 是否随包 | 不导，逐机重新确认 | 随包导（换机少点一次） |

---
*本方案为 B0 产物，未改动任何业务代码。§9 确认后进入 B1 实现。*
