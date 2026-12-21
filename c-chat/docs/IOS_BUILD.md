# C-Chat iOS 版说明

C-Chat 的 iOS 版和桌面版共用同一套 Rust 核心（iroh 网络、SQLite、加解密、扩展体系）
和同一套 React 界面（Tauri 2 移动端）。仓库里已经完成代码侧适配，**最终编译、签名、
装到 iPhone 必须在 macOS + Xcode 上做**——这是苹果的限制，Linux / Windows 上只能写
代码，编不出安装包。

## 在 Mac 上怎么出包

前置条件：macOS 13 以上、Xcode 15 以上（装好命令行工具）、Node.js 20+、Rust
（rustup）、一个 Apple ID（免费个人开发者账号也能装到自己的 iPhone，证书 7 天有效）。

```bash
# 1. 拉代码、装依赖
git clone https://gitee.com/C-Space-AI-Project-Lab/c-chat.git
cd c-chat/c-chat
npm install
rustup target add aarch64-apple-ios aarch64-apple-ios-sim

# 2. 第一次生成 iOS 工程（只生成一次，产物在 src-tauri/gen/apple/）
npm run tauri ios init

# 3. 真机调试：USB 连上 iPhone，解锁并信任这台 Mac
npm run tauri ios dev -- --device

# 或者只出构建产物（debug 包，不需要签名就能编）
npm run tauri ios build -- --debug
```

首次 `ios dev` 时 Xcode 会让你选签名：打开 `src-tauri/gen/apple/C-Chat.xcodeproj`，
在 Target → Signing & Capabilities 里选自己的 Team（免费账号选 Personal Team），
Bundle Identifier 保持 `com.cchat.app`（如被占用改成 `com.你的名字.cchat`，同时改
`tauri.conf.json` 的 `identifier`）。也可以在 `tauri.conf.json` 的
`bundle.iOS.developmentTeam` 里填 Team ID 后重新生成。

免费个人账号装到手机后，需要在 iPhone「设置 → 通用 → VPN 与设备管理」里信任开发者证书；
证书 7 天过期后重新 `npm run tauri ios dev -- --device` 覆盖安装即可（应用数据保留）。

## 已经做了哪些适配

后端（`src-tauri/`）：

- 拆成库 + 桌面可执行文件：`src/lib.rs` 里带 `#[tauri::mobile_entry_point]` 的 `run()`
  是 iOS 入口，`src/main.rs` 只剩桌面入口，命令行开关（`--validate-extension`）也只保留
  在桌面。
- 数据目录：桌面仍然放在可执行文件旁边的 `.cchat-data`；iOS 上放到沙盒的
  `Library/Application Support/com.cchat.app/.cchat-data`（应用包是只读的，不能写旁边）。
- 桌面专属依赖做了平台隔离：
  - `tauri-plugin-single-instance`（单实例）只在桌面启用；
  - 托盘图标功能（tauri 的 `tray-icon` feature）只在桌面启用，`tray.rs` 在手机上换成
    空实现 `tray_mobile.rs`；
  - `arboard`（桌面剪贴板库）换成 `tauri-plugin-clipboard-manager`（iOS/Android 原生
    剪贴板），权限已写进 `capabilities/default.json`。
- `src-tauri/Info.ios.plist`：声明本地网络用途和 Bonjour 服务名（`_irohv1._udp`），
  这样 iOS 才会弹本地网络授权、同一个 Wi-Fi 下的局域网直连才能工作。
- `tauri.conf.json` 增加 `bundle.iOS.minimumSystemVersion = 14.0`。

前端（`src/`）：

- 宽度小于 768px 时进入**手机精简模式**：只保留基础聊天功能，隐藏插件/扩展、内置
  Agent 助手、代发白名单与审计、外部程序、主题包、配置迁移、隐私中继等非基础入口
  （桌面端宽度下功能不变）。
  - 侧栏只显示好友和群聊；打开聊天后聊天页整屏显示，顶部有「←」返回按钮。
  - 手机设置页只保留个人资料、语言、深色模式、通知内容隐私、头像和关于。
- 消息悬停操作栏（复制/转发/详情）在窄屏上常显，不再依赖鼠标悬停。
- 适配 iPhone 刘海和底部横条：`viewport-fit=cover` + `env(safe-area-inset-*)` 内边距，
  页面容器从 `h-screen` 改为 `h-full`（占满安全区内的可用高度）。
- 设置页在手机上隐藏桌面专属项：「关闭窗口时驻留后台」和「外部程序」。

## 已知限制（手机验收时留意）

- **没有在真机编译验证过**：这份改动是在 Linux 云主机上写的，桌面端的编译/测试全部通过，
  但 iOS 目标必须在 Mac 上第一次跑通，可能有需要微调的平台细节（最先可能在原生依赖
  编译参数上）。
- **WASM 插件脚本逻辑**：手机精简模式下插件入口已全部隐藏，基础聊天不依赖插件；
  桌面版仍保留扩展界面、权限、存储、审计。`wasmtime` 的 JIT 在 iOS 上受限（系统不允许
  普通应用生成可执行内存），以后若在手机端开放插件需重新评估。
- **系统文件对话框**：发文件、导出备份、安装扩展 zip 等用到系统文件选择器的入口，
  在 iOS 上的支持取决于 `tauri-plugin-dialog` 的移动端实现，可能不可用或只能选相册/文稿；
  聊天收发文字消息不受影响。
- **后台运行**：iOS 会挂起后台应用，定时任务和实时消息依赖应用处于前台或系统短暂保活；
  新消息提醒走系统通知权限（首次会弹授权）。
- **外部程序（LaunchPrograms）与托盘常驻**：桌面专属，手机上入口已隐藏、能力为空。
