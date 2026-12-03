# C-Chat

一个自带扩展平台的桌面聊天客户端：Tauri 2 + React 18 + Rust，点对点直连，不经过中心服务器。
这个仓库根目录放**项目说明、许可证和可以直接安装的产物**；应用本体在 [`c-chat/`](c-chat/)。

## 产物

| 文件 | 说明 |
|---|---|
| `artifacts/c-chat_0.9.0_amd64.deb` | Linux（Debian/Ubuntu，x86_64）安装包，`dpkg -i` 装完从应用菜单启动 |
| `artifacts/cc.chess-0.1.1.ccext` | 扩展包：群聊国际象棋。设置 → 扩展 → 安装扩展包，选它 |

两个产物的来源、构建方式和校验值见 [`artifacts/README.md`](artifacts/README.md)。

## 目录

```
c-chat/                 应用本体（前端 + src-tauri）
  src/                  React 界面
  src-tauri/src/        Rust：网络、存储、扩展加载器（ext/）
  plugins/cc.chess/     示例扩展：manifest + 自包含视图
  docs/                 架构与扩展协议（BRIDGE.md 是宿主与扩展的契约）
scripts/                构建与打包脚本
  build-linux.sh        Linux 二进制 + .deb
  package-chess-plugin.sh  把 plugins/cc.chess 打成 .ccext
  setup-linux-sysroot.sh   没有 root 时，用私有 sysroot 编译 GTK/WebKit 依赖
artifacts/              可直接安装的产物
```

## 跑起来

```bash
cd c-chat
npm install
npm run tauri dev            # 开发
bash ../scripts/build-linux.sh --no-bundle   # 只出二进制
SKIP_APT=1 bash ../scripts/build-linux.sh    # 依赖已备好时出 .deb
```

Linux 上没有 root、装不了 `libwebkit2gtk-4.1-dev` 时，先跑
`bash scripts/setup-linux-sysroot.sh`，再按脚本头部注释设置
`PKG_CONFIG_SYSROOT_DIR` / `LIBRARY_PATH` 后编译。

## 扩展平台

扩展不是"能调用任意 API 的插件"，而是**一个沙箱网页 + 一份声明 + 一串宿主代办的请求**：

- 一个文件夹一个包，`manifest.json` 声明视图、权限、联机房间；
- 视图跑在 `sandbox="allow-scripts"` 的 iframe 里（opaque origin，读不到主窗口），
  资源只从 `ccasset` 协议来，CSP 里 `connect-src 'none'`，想联网必须走宿主；
- 每个权限是独立的三态开关（允许 / 询问 / 拒绝），风险等级按半径 L1–L4 由代码侧写死；
- 联机帧只发给已是好友、且正在同一房间的人，2KB/帧、不入消息表、不重放。

写扩展看 [`c-chat/docs/BRIDGE.md`](c-chat/docs/BRIDGE.md)，示例看
[`c-chat/plugins/cc.chess`](c-chat/plugins/cc.chess)。

## 许可

MIT，见 [LICENSE](LICENSE)。
