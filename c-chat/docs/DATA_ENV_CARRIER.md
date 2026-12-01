# 卡 1：`.ccdata` 容器收纳 `.ccconfig`（环境包作为可选成员）

状态：已实现（后端闭环 + 前端开关）。
相关文件：`src-tauri/src/backup/mod.rs`、`src-tauri/src/config_portability.rs`、
`src-tauri/src/commands/mod.rs`、`src/components/SettingsModal.tsx`。

## 1 问题

原来有两套导出，用户要记两件事：`.ccdata` 是数据，`.ccconfig` 是环境（设置项 +
界面偏好 + 插件清单/授权）。换机时要导两次、传两个文件，还容易漏。目标是
**一个文件带走全部**，但环境包不能被强制塞进去（有人只想搬数据）。

## 2 结论：成员检测，不动头部格式

早期设计文档里写的是"`FORMAT_VERSION` 1 → 2"。实现时核对代码发现版本号早已是 2
（`FORMAT_VERSION_WITH_ACCOUNT`：头部携带账号 id），1 是"无账号元数据"的历史版本。
所以升版本这件事**不成立**——但它本来也不需要：

- 环境包以 zip 成员 `env/config.ccconfig` 的形式存在，**有没有这个成员是自描述的**，
  不需要头部再开一个 flag 位。
- 于是头部保持 v2：老版本应用读到新备份，照样能恢复数据，只是把该成员当普通文件
  丢弃/忽略，不会失败。
- 反向（旧备份进新应用）天然兼容：没有成员 = 没有第二步。

结论：**格式零改动，能力新增**。少了一次版本迁移，也少了一整类"跨版本读不了"的坑。

## 3 为什么包内是明文

`.ccdata` 的外层已经是 `AES-256-GCM(Argon2id(pw, salt))` 覆盖整个 zip。若再把
`.ccconfig` 用同一个密码封一层 `CCCFG` 信封，结果是：同一个密码要解两次、Argon2id
跑两遍，安全边界一点没多。所以成员固定写成**明文 payload**（`manifest.json` +
`payload.json`），加密责任只归容器。

## 4 导出

`export_backup(dest_path, password, include_env?, ui_prefs_json?)`：

- `include_env` 默认 `false`。为 `true` 时用**同一份 DB 快照**在内存里现做环境包
  （`config_portability::build_env_package`），再交给
  `backup::create_backup_with_env` 写进 zip。
- `ui_prefs_json` 来自前端 localStorage 白名单（`collectUiPrefs()`，与
  `UI_PREF_KEYS` 逐项对应）；缺省按 `{}` 处理，是一份合法包。
- 上限 24 MiB（对齐 `config_portability::MAX_FILE`），空包直接拒。

## 5 恢复：两步，且成员绝不落进数据目录

恢复是两件独立的事，不能合成一步（否则用户"只想恢复聊天记录"也会被改设置）：

1. **数据**：和解密、校验、原子换目录完全沿用原路径（`restore_backup` →
   `apply_pending_restore`）。唯一新增动作是换目录**之前**把 `env/config.ccconfig`
   从 staging 里挪走（`park_staged_env`），停到
   `%TEMP%/cchat-restore-env.ccconfig`。
   - 挪走后若 `env/` 空了就删目录，保证换目录不会在真实 profile 里复活一个空 `env/`。
   - 数据目录里如果本来就有同名文件，打包时会被跳过并告警（`env/` 是保留命名空间）。
2. **环境**：重启后前端调 `pending_restore_env` 拿到这个路径，交给既有的
   `preview_config_import` 走正常预览/应用流程。用户不同意就什么都不发生；
   `cancel_restore` 会把停放的包一起删掉（拒绝了恢复，就不该还能导入它的环境）。

`env/` 命名对所有数据目录路径都保留，不再分配给别的内容。

## 6 安全性质

- 包里这份 `.ccconfig` **不走特权通道**：它进的是和用户手动拖入文件完全相同的那道门
  （zip 白名单三成员、`deny_unknown_fields` 清单、分节 sha256、schema 迁移链、行级校验）。
  备份被篡改 → 外层 GCM 先失败；外层完好但环境包被换 → 分节哈希失败。
- 明文成员不泄露密码学秘密：不含 keys / messages / fingerprints / audit，
  红线条款（`compliance_accepted` 不导出、tier4 降级为 `disabled`）原样生效。
- 停放文件在系统临时目录，权限随系统；导入前不落地到 profile。

## 7 验收点

- `backup::tests::env_package_rides_inside_backup_and_never_lands_in_the_data_folder`：
  成员写入正确、数据目录里的同名文件被跳过、恢复后 staging 里没有成员、停放字节一致。
- `backup::tests::backup_without_env_carries_no_member_and_parks_nothing`：默认路径零影响。
- `backup::tests::oversized_env_package_is_refused_at_pack_time`：空包与超限包被拒。
- `config_portability::tests::embedded_env_package_is_plaintext_and_parses`：
  内嵌包能过正常包门（三节齐全、非加密信封、无警告）。

## 8 未做（明确留给后续卡）

- 恢复完成后的"是否导入这份环境"提示 UI（后端 `pending_restore_env` 已就绪，缺一个
  弹层；与卡 6 的开盒体验一起做，避免现在先长出一个临时对话框）。
- `.ccconfig` 侧反向嵌入：把 `.ccdata` 塞进 `.ccconfig` 没有意义（数据远大于环境），
  不做。
