<div align="center">

# C-Chat

**去中心化端到端加密即时通讯 · Decentralized End-to-End Encrypted Messenger**

基于 **iroh** 的 P2P 通信桌面应用，支持端到端加密聊天、群组管理、文件传输与中继打洞。

A P2P desktop messaging app built on **iroh**, featuring end-to-end encrypted chat, group management, file transfer and relay-based NAT traversal.

[简体中文](#简体中文) · [English](#english)

</div>

---

## 简体中文

### 项目简介
C-Chat 是一款完全去中心化的点对点（P2P）即时通讯桌面应用。没有中心服务器，不保存、不监控、不分析任何用户通信内容。所有消息在发送前加密，只有通信双方能够解密。

### 核心特性
- **端到端加密（E2E）**：基于 X25519 密钥交换派生共享密钥，使用 **AES-256-GCM** 认证加密消息负载。
- **去中心化 P2P 网络**：基于 **iroh**（QUIC，TLS-Ring 加密握手），内置 N0 公共中继与 NAT 打洞，支持 mDNS 局域网发现与 DNS 节点发现。
- **中继打洞（NAT Traversal）**：内置 N0 公共中继（零配置）+ 自动打洞穿越，无需自建或手动配置中继服务器。
- **身份验证**：Ed25519 身份密钥生成全局唯一 Peer ID；6 位安全验证码用于端外防伪。
- **好友系统**：好友请求/接受/拒绝、在线状态、好友管理与移除。
- **群组管理**：创建/加入/解散群组、邀请码（限时限次）、角色管理（群主/管理员/成员）、所有权移交、历史同步策略、成员移除。
- **消息回执**：已发送 / 已送达 / 已读 状态，离线消息自动排队重发。
- **文件传输**：点对点直接收发文件，支持进度、取消与重试。
- **数据备份 / 恢复**：一键导出加密备份（`.ccdata`，AES-256-GCM + Argon2id），可跨设备恢复全部数据。
- **配置迁移（`.ccconfig`）**：一键导出/导入应用环境——设置、UI 偏好、插件清单与三态授权；可选口令加密（Argon2id + AES-256-GCM），导入原子应用、失败零写入。迁的是“环境”，身份与聊天数据仍走 `.ccdata`，两者绝不混装。见 [docs/CONFIG_PORTABILITY.md](./docs/CONFIG_PORTABILITY.md)。
- **插件与扩展**：tier-1 WASM 沙箱插件（`.ccplugin`，无 WASI、fuel/epoch 双限流）与 tier-4 特权扩展（`.ccext`，原生库子进程 + UI 接管 + 密码票据仪式）。开发指南见 [docs/plugin-dev/](./docs/plugin-dev/)，最小可编译示例在 [examples/hello/](./examples/hello/)。
- **示例扩展「示例射击扩展」（Sample Shooter）**：2D 搜打撤战术射击（联机），tier 4 扩展——UI 接管由 `hyper.json` 白名单约束，组网完全复用 C-Chat 端到端通道（小队邀请卡片、实时帧同步均走聊天消息），无自建服务器。源码在 `plugins/cc-game-demo/`，`scripts/build-game-ext.sh` 一键打包为 `.ccext`。
- **隐私本地化**：所有数据保存在本机隐藏目录，绝不联网上传。

### 技术栈
| 层 | 技术 |
| --- | --- |
| 桌面框架 | Tauri 2 (Rust + WebView2) |
| 前端 | React 18 + TypeScript + Vite + TailwindCSS |
| P2P 网络 | iroh (QUIC + TLS-Ring, N0 公共中继, NAT 打洞, mDNS/DNS 发现) |
| 加密 | X25519 / Ed25519 / AES-256-GCM / SHA-256 |
| 存储 | SQLite (WAL) + 本地密钥文件 |
| 备份 | Argon2id + AES-256-GCM + ZIP |

### 项目结构
```
├── src/                  # 前端 (React + TypeScript)
│   ├── components/       # UI 组件
│   ├── pages/            # 页面 (Login/Setup/Main)
│   ├── stores/           # 状态管理 (Zustand)
│   ├── i18n/             # 国际化 (中文/英文)
│   └── lib/              # API 封装
├── src-tauri/            # 后端 (Rust / Tauri)
│   └── src/
│       ├── crypto/       # 端到端加密 (X25519/AES-GCM)
│       ├── network/      # 网络层 (iroh / QUIC + 中继 + 打洞)
│       ├── groups/       # 群组逻辑
│       ├── messaging/    # 消息存储
│       ├── friends/      # 好友管理
│       ├── files/        # 文件传输
│       ├── backup/       # 备份 / 恢复
│       └── db/           # SQLite 封装
├── uninstaller/          # 卸载程序
└── scripts/              # 构建脚本
```

### 环境要求
- Rust (stable) + Cargo
- Node.js 18+
- Windows / macOS / Linux
- WebView2 运行时

### 构建运行
```bash
# 安装前端依赖
npm install

# 启动开发模式 (vite dev server + tauri dev)
npm run tauri dev

# 构建生产版本
npm run tauri build

# Windows 官方产物（Linux 交叉编译，可复现配方 v1）
scripts/setup_build_env.sh    # 装配钉死工具链（rustc 1.100.0 / cargo-xwin 0.23.1 / clang-cl 19.1.7 / SDK 10.0.26100）
scripts/build_windows.sh      # 产出 main.exe 并打印 SHA-256
```

> 说明：应用数据保存在可执行文件同目录下的隐藏 `.cchat-data` 文件夹（含身份密钥、聊天历史、SQLite 数据库），属于个人隐私，不纳入版本控制。

### 运行测试
```bash
# 后端单元测试与网络集成测试
cd src-tauri && cargo test
```

### 可复现构建（Reproducible Builds）
官方发布的 Windows 产物可以用源码逐字节验证：同一份源码 + 同一套钉死工具链（配方 **v1**）→ 同一个 SHA-256。

- 产物 SHA-256：`df184d395cb801740a682fad40debf833e9c91340e54b883ee7eecfcf1e982d0`（对应提交 `cc9a353`——配方 v1 首个公示提交，本节由其引入；哈希与提交时间绑定，amend 会改变哈希，见 [docs/REPRODUCIBLE_BUILD.md](./docs/REPRODUCIBLE_BUILD.md) 第 3 节）
- 验证命令：`scripts/repro_verify.sh <官方main.exe>`（环境装配：`scripts/setup_build_env.sh`；本地重建：`scripts/repro_build.sh`；本地侧一律干净重建，无跳过捷径，`--resume` 仅断点续跑）
- 已验证（A3.1）：fresh `git clone` 到全新路径、checkout `cc9a353` 后按文档三命令重建，产物与公示 SHA-256 逐字节一致（含第二次干净重建 `repro_verify.sh` PASS、路径断言 0 命中）
- 完整文档（依赖版本表、入口无关性、哈希绑定规则、不一致报告方式）：[docs/REPRODUCIBLE_BUILD.md](./docs/REPRODUCIBLE_BUILD.md)
- 已知限制一句话：同机跨路径与 fresh clone 一致已证，跨机一致受 registry 源名差异阻塞（阶段 2）；rust-lld stub GUID 为链接后规范化处理，patch 后功能验证待 Windows 实机。

### 许可证
本项目基于 [MIT License](./LICENSE) 开源。

---

## English

### About
C-Chat is a fully decentralized peer-to-peer (P2P) instant messaging desktop application. There is no central server: the project does not store, monitor or analyze any user communication. Every message is encrypted before being sent and can only be decrypted by the communicating parties.

### Key Features
- **End-to-End Encryption (E2E)**: X25519 key exchange derives a shared secret; message payloads are authenticated-encrypted with **AES-256-GCM**.
- **Decentralized P2P**: Built on **iroh** (QUIC with TLS-Ring handshake), with built-in N0 public relays and NAT hole punching, plus mDNS LAN discovery and DNS-based discovery.
- **NAT Traversal**: Built-in N0 public relays (zero-config) and automatic hole punching — no self-hosted or manually configured relay servers needed.
- **Identity**: Ed25519 identity key produces a globally unique Peer ID; a 6-digit safety code enables out-of-band verification.
- **Friends**: request/accept/reject, online status, friend management and removal.
- **Groups**: create/join/disband, invite codes (time- and usage-limited), roles (owner/admin/member), ownership transfer, history-sync policy, member removal.
- **Receipts**: sent / delivered / read states; offline messages are queued and auto-retried.
- **File Transfer**: direct peer-to-peer file sending with progress, cancel and retry.
- **Backup / Restore**: export an encrypted backup (`.ccdata`, AES-256-GCM + Argon2id) and restore across devices.
- **Config Portability (`.ccconfig`)**: one-click export/import of your environment — settings, UI preferences, the plugin list with three-state grants; optional passphrase encryption (Argon2id + AES-256-GCM), atomic apply, zero writes on failure. It carries the *environment* only — identity and chat history still travel via the `.ccdata` backup, never mixed. See [docs/CONFIG_PORTABILITY.md](./docs/CONFIG_PORTABILITY.md) (Chinese).
- **Plugins & Extensions**: tier-1 WASM-sandboxed plugins (`.ccplugin`, no WASI, fuel/epoch caps) and tier-4 privileged extensions (`.ccext`, native libs in a subprocess + UI takeover + password-ticket ceremony). See the dev guide at [docs/plugin-dev/](./docs/plugin-dev/) (Chinese) and the minimal compilable example in [examples/hello/](./examples/hello/).
- **Sample extension "Sample Shooter" (示例射击扩展)**: a 2D tactical extraction shooter (online) as a tier-4 extension — UI takeover bounded by the `hyper.json` whitelist, all networking riding the C-Chat E2E channel (squad-invite cards and realtime frame sync as chat messages), no bundled server. Source at `plugins/cc-game-demo/`; `scripts/build-game-ext.sh` packages it into a `.ccext`.
- **Local Privacy**: all data stays in a hidden local folder — never uploaded.

### Tech Stack
| Layer | Technology |
| --- | --- |
| Desktop | Tauri 2 (Rust + WebView2) |
| Frontend | React 18 + TypeScript + Vite + TailwindCSS |
| P2P | iroh (QUIC + TLS-Ring, N0 public relay, hole punching, mDNS/DNS discovery) |
| Crypto | X25519 / Ed25519 / AES-256-GCM / SHA-256 |
| Storage | SQLite (WAL) + local key files |
| Backup | Argon2id + AES-256-GCM + ZIP |

### Project Layout
```
├── src/                  # Frontend (React + TypeScript)
│   ├── components/       # UI components
│   ├── pages/            # Pages (Login/Setup/Main)
│   ├── stores/           # State (Zustand)
│   ├── i18n/             # i18n (Chinese/English)
│   └── lib/              # API wrappers
├── src-tauri/            # Backend (Rust / Tauri)
│   └── src/
│       ├── crypto/       # E2E encryption (X25519/AES-GCM)
│       ├── network/      # Network layer (iroh / QUIC + relay + hole punching)
│       ├── groups/       # Group logic
│       ├── messaging/    # Message storage
│       ├── friends/      # Friend management
│       ├── files/        # File transfer
│       ├── backup/       # Backup / restore
│       └── db/           # SQLite wrapper
├── uninstaller/          # Uninstaller
└── scripts/              # Build scripts
```

### Requirements
- Rust (stable) + Cargo
- Node.js 18+
- Windows / macOS / Linux
- WebView2 runtime

### Build & Run
```bash
# Install frontend dependencies
npm install

# Development mode (vite dev server + tauri dev)
npm run tauri dev

# Production build
npm run tauri build

# Official Windows artifact (cross-compiled from Linux, reproducible recipe v1)
scripts/setup_build_env.sh    # assemble the pinned toolchain (rustc 1.100.0 / cargo-xwin 0.23.1 / clang-cl 19.1.7 / SDK 10.0.26100)
scripts/build_windows.sh      # produces main.exe and prints its SHA-256
```

> Note: user data is stored in a hidden `.cchat-data` folder next to the executable (identity keys, chat history, SQLite database). It is private and excluded from version control.

### Tests
```bash
# Backend unit + network integration tests
cd src-tauri && cargo test
```

### Reproducible Builds
Official Windows artifacts are byte-for-byte verifiable: same source + same pinned toolchain (recipe **v1**) → same SHA-256.

- Artifact SHA-256: `df184d395cb801740a682fad40debf833e9c91340e54b883ee7eecfcf1e982d0` (for the commit that introduced this section; see §3 of [docs/REPRODUCIBLE_BUILD.md](./docs/REPRODUCIBLE_BUILD.md))
- Verify command: `scripts/repro_verify.sh <official main.exe>` (environment setup: `scripts/setup_build_env.sh`; local rebuild: `scripts/repro_build.sh`)
- Full documentation (dependency version table, mismatch reporting): [docs/REPRODUCIBLE_BUILD.md](./docs/REPRODUCIBLE_BUILD.md) (Chinese)
- Known limitations in one line: same-machine cross-path reproducibility proven; cross-machine is blocked on registry source-name differences (stage 2); the rust-lld stub GUID is normalized post-link, and functional verification of the patched artifact on real Windows is still pending.

### License
Released under the [MIT License](./LICENSE).
