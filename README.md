# C-Chat

[简体中文](#简体中文) | [English](#english)

## 简体中文

一个自带扩展平台的桌面聊天客户端：Tauri 2 + React 18 + Rust，点对点直连，不经过中心服务器。
这个仓库根目录放**项目说明、许可证和可以直接安装的产物**；应用本体在 [`c-chat/`](c-chat/)。

### 产物

| 文件 | 说明 |
|---|---|
| `artifacts/main.exe` | Windows（x86_64）可执行文件，双击运行；数据存在同目录 `.cchat-data/` |
| `artifacts/c-chat_0.9.0_amd64.deb` | Linux（Debian/Ubuntu，x86_64）安装包，`dpkg -i` 装完从应用菜单启动 |
| `artifacts/cc.chess-0.3.1.ccext` | 扩展包：群聊国际象棋。设置 → 扩展 → 安装扩展包，选它 |
| `artifacts/cc.glass-0.2.0.ccext` | 扩展包：液态玻璃材质试验台 |
| `artifacts/cc.collab-0.1.0.ccext` | 扩展包：协同开发（屏幕共享 + 逐次确认的受控键鼠 + 会话/AI 助手协同） |

各产物的来源、构建方式和校验值见 [`artifacts/README.md`](artifacts/README.md)。

### 目录

```
c-chat/                 应用本体（前端 + src-tauri）
  src/                  React 界面
  src-tauri/src/        Rust：网络、存储、扩展加载器（ext/）
  plugins/             自带扩展：cc.chess、cc.glass、cc.themes、cc.wallpaper、cc.collab
  docs/                 架构与扩展协议（BRIDGE.md 是宿主与扩展的契约）
scripts/                构建与打包脚本
  build-linux.sh        Linux 二进制 + .deb
  package-chess-plugin.sh  把 plugins/cc.chess 打成 .ccext
  bundle-collab-view.mjs   内联打包 plugins/cc.collab 的视图
  package-collab-plugin.py 把 plugins/cc.collab 打成 .ccext
  setup-linux-sysroot.sh   没有 root 时，用私有 sysroot 编译 GTK/WebKit 依赖
artifacts/              可直接安装的产物
```

### 跑起来

```bash
cd c-chat
npm install
npm run tauri dev            # 开发
npm run tauri build          # Windows 生产构建（产出 src-tauri/target/release/main.exe）
bash ../scripts/build-linux.sh --no-bundle   # 只出二进制
SKIP_APT=1 bash ../scripts/build-linux.sh    # 依赖已备好时出 .deb
```

Linux 上没有 root、装不了 `libwebkit2gtk-4.1-dev` 时，先跑
`bash scripts/setup-linux-sysroot.sh`，再按脚本头部注释设置
`PKG_CONFIG_SYSROOT_DIR` / `LIBRARY_PATH` 后编译。

### 扩展平台

扩展不是"能调用任意 API 的插件"，而是**一个沙箱网页 + 一份声明 + 一串宿主代办的请求**：

- 一个文件夹一个包，`manifest.json` 声明视图、权限、联机房间；
- 视图跑在 `sandbox="allow-scripts"` 的 iframe 里（opaque origin，读不到主窗口），
  资源只从 `ccasset` 协议来，CSP 里 `connect-src 'none'`，想联网必须走宿主；
- 每个权限是独立的三态开关（允许 / 询问 / 拒绝），风险等级按半径 L1–L4 由代码侧写死；
- 联机帧只发给已是好友、且正在同一房间的人，2KB/帧、不入消息表、不重放。
- 本机协作能力由宿主通用 L4 权限 `screen:capture` / `input:control` 承载：即使已允许，开始共享和每次授权控制仍逐次确认；最长共享 30 分钟、单次控制 2 分钟且同时只能一人；宿主在 iframe 外画红色控制条可随时停止/收回，并写审计。

写扩展看 [`c-chat/docs/BRIDGE.md`](c-chat/docs/BRIDGE.md)，示例看
[`c-chat/plugins/cc.chess`](c-chat/plugins/cc.chess)、[`c-chat/plugins/cc.themes`](c-chat/plugins/cc.themes) 和 [`c-chat/plugins/cc.collab`](c-chat/plugins/cc.collab)。

### 许可

MIT，见 [LICENSE](LICENSE)。

## English

A desktop instant-messaging client with a built-in extension platform, written in Tauri 2 + React 18 + Rust. Peers talk directly to each other; there is no central server.
This repository root holds the **project overview, license and ready-to-install artifacts**; the app itself lives in [`c-chat/`](c-chat/).

### Artifacts

| File | Description |
|---|---|
| `artifacts/main.exe` | Windows (x86_64) executable; double-click to run, data stays in `.cchat-data/` next to it |
| `artifacts/c-chat_0.9.0_amd64.deb` | Linux (Debian/Ubuntu, x86_64) package; install with `dpkg -i`, then launch from the app menu |
| `artifacts/cc.chess-0.3.1.ccext` | Extension: group-chat chess. Settings → Extensions → Install extension package |
| `artifacts/cc.glass-0.2.0.ccext` | Extension: liquid-glass material playground |
| `artifacts/cc.collab-0.1.0.ccext` | Extension: collaborative development (screen sharing, per-grant remote control, chat/AI assistant collaboration) |

See [`artifacts/README.md`](artifacts/README.md) for how each artifact is built and how it is verified.

### Layout

```
c-chat/                 The app (frontend + src-tauri)
  src/                  React UI
  src-tauri/src/        Rust: networking, storage, extension loader (ext/)
  plugins/              Bundled extensions: cc.chess, cc.glass, cc.themes, cc.wallpaper, cc.collab
  docs/                 Architecture and extension protocol (BRIDGE.md is the host/extension contract)
scripts/                Build and packaging scripts
  build-linux.sh        Linux binary + .deb
  package-chess-plugin.sh  Packs plugins/cc.chess into a .ccext
  bundle-collab-view.mjs   Inlines plugins/cc.collab into a single view
  package-collab-plugin.py Packages plugins/cc.collab into a .ccext
  setup-linux-sysroot.sh   Builds GTK/WebKit deps against a private sysroot when you have no root
artifacts/              Ready-to-install artifacts
```

### Run

```bash
cd c-chat
npm install
npm run tauri dev            # development
npm run tauri build          # Windows release build (writes src-tauri/target/release/main.exe)
bash ../scripts/build-linux.sh --no-bundle   # binary only
SKIP_APT=1 bash ../scripts/build-linux.sh    # produce the .deb when deps are already installed
```

On Linux without root and without `libwebkit2gtk-4.1-dev`, run
`bash scripts/setup-linux-sysroot.sh` first, then export
`PKG_CONFIG_SYSROOT_DIR` / `LIBRARY_PATH` as described in the script header before building.

### Extension platform

An extension is not "a plugin that can call arbitrary APIs". It is **a sandboxed web page + a manifest + a series of requests carried out by the host**:

- One folder per package; `manifest.json` declares views, permissions and realtime rooms;
- Views run in an iframe with `sandbox="allow-scripts"` (opaque origin — no access to the host window);
  assets are served only through the `ccasset` protocol, CSP sets `connect-src 'none'`, and any
  network access must go through the host;
- Every permission is its own three-state switch (allow / ask / deny), with risk tiers L1–L4 fixed in host code;
- Realtime frames are delivered only to accepted friends already in the same room: 2 KB per frame,
  never stored in the message table, never replayed.
- Local collaboration sits behind two generic host-level L4 doors, `screen:capture` and `input:control`:
  starting a share and every control grant are confirmed again even when the door is open; a share lasts
  at most 30 minutes, a control lease 2 minutes with a single controller; a host-owned red bar outside
  the iframe can stop or revoke at any time, and every action is audited.

For writing extensions, read [`c-chat/docs/BRIDGE.md`](c-chat/docs/BRIDGE.md); for examples, see
[`c-chat/plugins/cc.chess`](c-chat/plugins/cc.chess), [`c-chat/plugins/cc.themes`](c-chat/plugins/cc.themes) and [`c-chat/plugins/cc.collab`](c-chat/plugins/cc.collab).

### License

MIT — see [LICENSE](LICENSE).