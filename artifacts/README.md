# 可直接安装的产物 / Ready-to-install artifacts

[简体中文](#简体中文) | [English](#english)

## 简体中文

这里的文件是构建出来的成品，不是源码。每个都写了怎么重来一遍。

### main.exe

Windows（x86_64）可执行文件，双击运行。需要系统自带的 WebView2 运行时（Windows 10/11 已内置）。
应用数据（身份密钥、聊天记录、SQLite 数据库）保存在 `main.exe` 同目录的 `.cchat-data/` 里，请按隐私文件对待。

来源：在 `c-chat/src-tauri` 下用当前源码执行 `cargo build --release`（Rust 1.100.0，`x86_64-pc-windows-msvc`，静态链接 MSVC CRT）。
这份产物包含多预设主题画廊与自带插件 `cc.themes`（主题工坊）。
SHA-256：`eb13f8926a182d3f0ff3b36a43be5bf9ef7f4f3d2e52eb5bf5e49fee0c17bcbf`。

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
This build includes the multi-preset theme gallery and the bundled `cc.themes` (Theme Studio) extension.
SHA-256: `eb13f8926a182d3f0ff3b36a43be5bf9ef7f4f3d2e52eb5bf5e49fee0c17bcbf`.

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

### Verification

```bash
sha256sum artifacts/*
```

Every artifact can be rebuilt from the scripts at any time, so the repository keeps only the latest copy of each instead of a version archive.