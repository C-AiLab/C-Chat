# 可直接安装的产物 / Ready-to-install artifacts

[简体中文](#简体中文) | [English](#english)

## 简体中文

这里的文件是构建出来的成品，不是源码。每个都写了怎么重来一遍。

### main.exe

Windows（x86_64）可执行文件，双击运行。需要系统自带的 WebView2 运行时（Windows 10/11 已内置）。
应用数据（身份密钥、聊天记录、SQLite 数据库）保存在 `main.exe` 同目录的 `.cchat-data/` 里，请按隐私文件对待。

来源：在 `c-chat/src-tauri` 下用当前源码执行 `cargo build --release`（Rust 1.100.0，`x86_64-pc-windows-msvc`，静态链接 MSVC CRT）。
这份产物包含多预设主题画廊与自带插件 `cc.themes`（主题工坊），以及本机桌面协作所需的宿主能力：`screen:capture` / `input:control` 两扇 L4 通用门、逐次确认弹窗、宿主红色控制条与审计（配套插件 `cc.collab-0.1.0.ccext`）。
更新检测已改为设置里的「更新」选项卡手动触发，平时不自动检查、不弹任何更新提示。
SHA-256：`E377666300F1AB32F08AC2995E99B162AC6867AF3757A1DE18CE130489056FCA`。

### c-chat_0.9.0_amd64.deb

Linux（Debian / Ubuntu，x86_64）安装包，27 MB。依赖 `libwebkit2gtk-4.1-0`、`libgtk-3-0`。

```bash
sudo dpkg -i c-chat_0.9.0_amd64.deb
# 缺依赖时：
sudo apt-get -f install
```

来源：`scripts/build-linux.sh`（debug 档，二进制已 strip）。
提交 `fa2f5fa`，2026-12-03。

### cc.chess-0.3.1.ccext

群聊国际象棋扩展包（约 22 KB，本质是 zip，解压后可见 `manifest.json`、`README.md`、`LICENSE`、`dist/index.html`）。
安装：应用里 设置 → 扩展 → 安装扩展包，选这个文件。

包声明用到 `ui:canvas`、`clipboard:write`（L2，复制棋谱）和 `ui:theme`（L3，棋盘木色配色）；L2/L3 默认会停在「待回答」，在扩展卡片里允许后才会生效。
来源：`bash scripts/package-chess-plugin.sh`（会先跑 `bundle-chess-view.mjs` 把视图内联成单文件）。

### cc.glass-0.2.0.ccext

液态玻璃材质试验台扩展包：三档预设、调参滑块，以及一个可以按的玻璃液滴。安装方式同上。

### cc.collab-0.1.0.ccext

协同开发扩展包（约 22 KB）：发起人共享本机主屏幕并生成 12 位邀请码，受邀好友可在「协作」画布里看画面、和当前会话里的成员/AI 助手讨论；访客申请控制时由发起人逐次确认，每次默认 2 分钟、最多 5 分钟、同时只有一人，宿主窗口顶部有不可隐藏的红色控制条。

- 声明 `screen:capture`（L4 High）和 `input:control`（L4 Critical），默认关闭；即使选了「允许」，每次开始共享/授权控制仍会弹出仅本次有效的宿主确认框，没有「总是允许」。
- 仅 Windows 宿主实现了主屏截取与键鼠注入；其他平台会明确提示暂不支持。
- 来源：`node scripts/bundle-collab-view.mjs` 生成单文件视图，再执行 `python scripts/package-collab-plugin.py` 打包。
- SHA-256：`C07A09F5ABAA9CEA279132C4C109708A270598E56C8F67482EC2FB16D0923094`。

### 校验

```bash
sha256sum artifacts/*
```

构建产物可以随时用脚本重出，所以仓库里只保留最新一份，不按版本堆历史。

## English

The files here are built artifacts, not source. Each entry explains how to rebuild it.

### main.exe

Windows (x86_64) executable; double-click to run. It uses the system WebView2 runtime (included in Windows 10/11).
App data (identity keys, chat history, SQLite database) lives in `.cchat-data/` next to `main.exe`; treat it as private.

Source: run `cargo build --release` in `c-chat/src-tauri` with the current tree (Rust 1.100.0, `x86_64-pc-windows-msvc`, statically linked MSVC CRT).
This build includes the multi-preset theme gallery and the bundled `cc.themes` (Theme Studio) extension, plus the host capabilities for local desktop collaboration: two generic L4 doors (`screen:capture` / `input:control`), per-session confirmation dialogs, a host-owned red control bar and auditing (paired with `cc.collab-0.1.0.ccext`).
Update checks are now manual from the **Updates** tab in Settings: the app never checks or shows update prompts on its own.
SHA-256: `E377666300F1AB32F08AC2995E99B162AC6867AF3757A1DE18CE130489056FCA`.

### c-chat_0.9.0_amd64.deb

Linux (Debian/Ubuntu, x86_64) package, 27 MB. Requires `libwebkit2gtk-4.1-0` and `libgtk-3-0`.

```bash
sudo dpkg -i c-chat_0.9.0_amd64.deb
# If dependencies are missing:
sudo apt-get -f install
```

Source: `scripts/build-linux.sh` (debug profile, binary stripped).
Commit `fa2f5fa`, 2026-12-03.

### cc.chess-0.3.1.ccext

Group-chat chess extension (about 22 KB; it is a zip containing `manifest.json`, `README.md`, `LICENSE`, `dist/index.html`).
Install: Settings → Extensions → Install extension package, then pick this file.

Its manifest uses `ui:canvas`, `clipboard:write` (L2, copy PGN) and `ui:theme` (L3, wooden board colours). L2/L3 start as "ask" and only take effect after you allow them on the extension card.
Source: `bash scripts/package-chess-plugin.sh` (runs `bundle-chess-view.mjs` first to inline the view into one file).

### cc.glass-0.2.0.ccext

Liquid-glass material playground extension: three presets, tuning sliders and a pressable glass droplet. Install the same way.

### cc.collab-0.1.0.ccext

Collaborative development extension (about 22 KB): the host shares the primary screen and posts a 12-character invite code; invited friends watch in the "Collab" canvas and discuss alongside members or the AI assistant in the current chat. A guest requests control and the host confirms every grant: 2 minutes by default, at most 5 minutes, one controller at a time, with a non-hideable red host bar above the frame.

- Declares `screen:capture` (L4 High) and `input:control` (L4 Critical), both off by default. Even when the door is set to Allow, starting a share or granting control always opens a one-session host dialog with no "always allow" shortcut.
- Only the Windows host implements primary-screen capture and input injection; other platforms report that the capability is unsupported.
- Source: run `node scripts/bundle-collab-view.mjs` to build the single-file view, then `python scripts/package-collab-plugin.py` to package it.
- SHA-256: `C07A09F5ABAA9CEA279132C4C109708A270598E56C8F67482EC2FB16D0923094`.

### Verification

```bash
sha256sum artifacts/*
```

Every artifact can be rebuilt from the scripts at any time, so the repository keeps only the latest copy of each instead of a version archive.