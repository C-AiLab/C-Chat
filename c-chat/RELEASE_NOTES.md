# C-Chat v0.9.0 Release Notes

## 版本信息

- **版本号**: v0.9.0（双线统一版）
- **Gitee tag**: `v0.9.0`
- **发布日期**: 2026-11-13
- **产品定位**: 免安装便携版（绿色版），解压即用，不生成安装包

## 本版概述

v0.9.0 将两条并行开发线完整合并为一条主线：

- **master 线**（隐私模式与网络加固）
- **多账户 / 插件系统线**（沙箱插件、@提及、撤回、折叠与 P1/P2 体验批次）

合并后单一代码库同时包含双方全部能力，后端 `cargo check` 0 错 0 警、
Rust 测试 **96 / 96 通过**、前端 `tsc + vite build` 干净。

## master 线并入（隐私模式与加固）

- **隐私模式**：设置中一键开启"永不使用 N0 公共中继"。入站 QUIC 连接在
  TLS/ALPN 握手前按中继路径过滤（`RouterBuilder::incoming_filter`），
  握手后二次防御（应用层关闭码 `0x43505256`），出站被拒时前端给出
  专属"对方隐私模式拒绝中继连接"提示，而非笼统的连接失败。
- **中继策略重构**：普通模式 = N0 公共中继 + 自定义中继并集；隐私模式 =
  仅自定义中继（无则纯 P2P/LAN，永不回退 N0）；非法地址在隐私模式下
  直接禁用全部中继并提示，绝不静默回退公共服务器。
- **投递状态机**：消息增加 `delivery_state`（pending / sent / failed），
  发送失败气泡显示红色 ❗ 可点击重试；群消息以成员回执确认投递。
- **文件传输加固**：传输可重试 / 可中止；断线队列自动冲刷。
- **优雅关机**：退出前关闭 router 与 endpoint，对端看到干净 QUIC 关闭。
- **卸载器修复**：卸载时清除 `cchat://` 协议注册（Windows）。
- **单实例**：二次启动聚焦已有窗口。

## 多账户 / 插件线并入

- **多账户**：账户注册 / 热切换（teardown → done 全流程遮罩）、
  `.active` 标记与 `profiles.json` 注册表、账户头像与昵称。
- **插件系统 tier 1/4**（历史文档曾称 L1–L4，口径以代码为准——tier 2/3
  不存在，见 ARCHITECTURE.md「tier 语义澄清」节）：wasmtime 沙箱、两步安装、
  三态权限（allow/ask/deny）与风险分级、特权扩展（原生库宿主进程隔离）、
  安全模式与紧急停用。
- **@提及**：`@昵称` / `@所有人`，高优先级通知绕过群免打扰。
- **消息撤回**：2 分钟窗口，跨 P2P 乱序投递最终一致。
- **消息折叠**：多选折叠连续刷屏消息，历史仍完整保留。
- **P1 体验**：日期分割线、发送失败重试、关于页、标题栏未读角标。
- **P2 体验**：未读数跨会话持久化、真实三色网络状态灯（在线绿 /
  连接中黄闪 / 离线红）、最小化时任务栏闪烁提醒、右键菜单复制文本。
- **邀请码**：群邀请码签发 / 撤销 / 过期管理，入群握手限速防滥用。
- **开发者遥测**（dev 模式）：消息传输路径 / 加密 / 延迟面板。

## 安全状态

- 后端单元 + 集成测试 **96 / 96 通过**（含隐私守卫真机中继测试）
- `cargo check` **0 错误 0 警告**；`tsc` **0 错误**
- 中继地址白名单校验（http/https + 非空主机），杜绝任意 scheme 注入

## 升级说明

- 从旧版本直接覆盖升级即可，数据库自动迁移（001 → 012）
- 隐私模式开关位于 设置 → 网络隐私，重启应用后生效

---

## v0.9.0 之后（已入库，未发版）

以下能力已合入 main 分支，随下一个版本发布：

- **可复现构建配方 v1**：官方 Windows 产物可从源码逐字节重建——工具链钉死（rustc 1.100.0 / cargo-xwin 0.23.1 / clang-cl 19.1.7 / Windows SDK 10.0.26100 / Node 24.22.3）、路径 remap、PE 时间戳与 stub GUID 规范化；同机跨路径双构建与 fresh clone 复现已实测通过。入口：`scripts/setup_build_env.sh` → `scripts/build_windows.sh`，验证：`scripts/repro_verify.sh`（详见 [docs/REPRODUCIBLE_BUILD.md](./docs/REPRODUCIBLE_BUILD.md)）。
- **配置迁移 `.ccconfig`**：导出/导入应用环境（设置、UI 偏好、插件清单与三态授权）；信封严格、载荷宽容，可选口令加密（Argon2id + AES-256-GCM），原子应用（详见 [docs/CONFIG_PORTABILITY.md](./docs/CONFIG_PORTABILITY.md)）。
- **插件开发文档与示例**：[docs/plugin-dev/](./docs/plugin-dev/)（8 章 + 3 附录，tier 1 / tier 4 全覆盖，行号引用可循）；最小可编译 tier 1 插件 [examples/hello/](./examples/hello/)；经无上下文读者视角验证修订。
- **「示例射击扩展」示例扩展打包**：`scripts/build-game-ext.sh` 将 `plugins/cc-game-demo/` 打包为 `.ccext`。

### 交付构建记录（2026-11-21，配方 v1）

- 构建提交：`19b908a`（`SOURCE_DATE_EPOCH` 与 PE TimeDateStamp 绑定其提交时间 `1795235837`，实测一致）
- 产物：`main.exe`（Windows x64 GUI，29,335,040 字节；PE32+ / 9 sections；rust-lld stub GUID 已规范化为配方常数 `453c8360…`）
- SHA-256：`2f3c9b587e394731733cc465f04e7d5fa4476feb5c96464837d2b8e38097ae47`
- 工具链：rustc 1.100.0 / cargo-xwin 0.23.1 / clang-cl 19.1.7 (22+b1) / Windows SDK 10.0.26100 / Node 24.22.3（preflight E01-E07 全过）
- Registry：rsproxy.cn sparse（可用性开关，内容同源，Cargo.lock 校验不受影响；构建机对 crates.io 直连的 HTTP/2 路由退化至 23.3s/请求，实测记录在案）
- 路径断言：机器本地路径 `0` 命中；虚拟根 `/cargo/registry` 377 处、`/cchat/tgt` 5 处（remap 生效）
- 同批交付：`cc.game.demo-0.3.0.ccext`（示例射击扩展，SHA-256 `4e6fcfbf747ed77014ba0ad949277308ed0248d48a3650237fdb8e3078bee4b6`）
- 复现口径：checkout `19b908a` → `scripts/setup_build_env.sh` → `scripts/build_windows.sh`；registry 需同源 rsproxy（跨源名差异属"已知限制"第 1 条的阶段 2 范畴）
