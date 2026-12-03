# 可直接安装的产物

这里的文件是构建出来的成品，不是源码。每个都写了怎么重来一遍。

## c-chat_0.9.0_amd64.deb

Linux（Debian / Ubuntu，x86_64）安装包，27 MB。依赖 `libwebkit2gtk-4.1-0`、`libgtk-3-0`。

```bash
sudo dpkg -i c-chat_0.9.0_amd64.deb
# 缺依赖时：
sudo apt-get -f install
```

来源：`scripts/build-linux.sh`（debug 档，二进制已 strip）。
提交 `fa2f5fa`，2026-12-03。

## cc.chess-0.3.0.ccext

群聊国际象棋扩展包，22 KB，是个 zip：

```
manifest.json     包声明（视图、权限、房间、许可）
README.md         玩法与边界
LICENSE           MIT
dist/index.html   自包含视图（CSS/JS 内联）
```

安装：应用里 设置 → 扩展 → 安装扩展包，选这个文件。

0.2.0 起包声明里多了 `ui:canvas`（画布是单独的权限门）。**装到 0.2.0 之前的宿主上会被判为未知权限而报错**——先用同一提交重编的宿主，再装这个包。

0.3.0 把包真正用到的两道门补齐：`clipboard:write`（L2，复制棋谱）和 `ui:theme`（L3，棋盘木色配色）。装到已启用的包里时，L2/L3 这两行会停在「待回答」，卡片会自动展开等你说允许或拒绝——这就是 L2/L3 层在真实包上的样子。

来源：`bash scripts/package-chess-plugin.sh`（会先跑 `bundle-chess-view.mjs` 把视图内联成单文件）。
0.3.0 随「卡片显示整张权限梯子」的同一提交重新打包，2026-12-03。

## 校验

```bash
sha256sum artifacts/*
```

构建产物可以随时用脚本重出，所以仓库里只保留最新一份，不按版本堆历史。
