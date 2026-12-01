#!/usr/bin/env python3
"""Patch the v0.9.0 Gitee release body: add the real-machine smoke-test
disclosure (per the closure review), the installer-gap note, and the
updated acceptance numbers (155 tests + legacy-upgrade regression)."""
import json
import urllib.request
import urllib.error
import sys

TOKEN = sys.argv[1]
RELEASE_ID = "1309550"
API = f"https://gitee.com/api/v5/repos/C-Space-AI-Project-Lab/c-chat/releases/{RELEASE_ID}"

# --- fetch current release -------------------------------------------------
req = urllib.request.Request(API + f"?access_token={TOKEN}")
rel = json.load(urllib.request.urlopen(req, timeout=30))
body = rel["body"]
name = rel["name"]
tag = rel["tag_name"]

SMOKE = """## 实机验证状态与冒烟清单（2026-11-17 补）

**诚实声明：本构建未做双机实机冒烟**（构建环境为 Linux 交叉编译沙箱，无 Windows 实机）。
已覆盖的验证维度：155/155 Rust 单元+集成测试（含协议层 live_tests）、PE 头与 CRT 全静态校验、
SHA-256 哈希回读、窄窗口右键菜单五档探针矩阵（四边实测零越界）。
**欢迎社区按下列清单实测反馈**（任何一项红了请到仓库 Issues 附截图/日志回复）：

两台 Win10/11 x64 机器 A、B：

- [ ] 双击 exe 能启动（干净机器无 VC 运行库也能起——CRT 全静态）
- [ ] A、B 互加好友（好友申请双向可收）
- [ ] 双机互发文本消息（中文 / emoji / 超长段落）
- [ ] 传文件（进度、断点重试、取消）
- [ ] 撤回消息（2 分钟窗口，对端同步消失）
- [ ] 断网重投（断网发送 → 恢复后自动冲刷，对端最终收到）
- [ ] 多账户切换（热切换全流程遮罩，数据隔离）
- [ ] 安装并启用 WASM 插件（cc-sample-echo 收消息回卡片）
- [ ] 安装 L4 特权扩展（cc-sample-neon，原生 DLL 宿主进程隔离）
- [ ] 窄窗口右键：500×400 / 480×300 / 600×240 下菜单四角不越出窗口
- [ ] 全局搜索（Ctrl+K 四域）
- [ ] 隐私模式（开启后永不走 N0 公共中继）
- [ ] 群邀请码签发 / 入群 / 撤销
- [ ] 退出再启动（单实例聚焦已有窗口）

**已知非阻塞缺口（0.9.x 处理）**：msi / nsis 安装器未交付（本版为便携 exe 直发，安装器待下轮
Windows 构建机补齐）；极窄窗口（<450px 气泡横溢、<330px 聊天区零宽）待补 minWidth / 侧栏自适应。

"""

# Insert the smoke section right before "## Windows 使用说明".
anchor = "## Windows 使用说明"
if anchor not in body:
    print("ANCHOR NOT FOUND"); sys.exit(1)
if "实机验证状态与冒烟清单" not in body:  # idempotence guard
    body = body.replace(anchor, SMOKE + anchor)

# Refresh the build-info section.
old_build = body[body.index("## 构建信息"):]
new_build = """## 构建信息

- **最新构建**：2026-11-17（产品代码 commit `8d257ff`；随后 `09a5804` 追加回归测试与文档，
  产品代码零改动），包含六项 Hyper-Extension 基础埋点闭环：入站遥测走消息管道、
  hyper.json 清单校验接入插件启用/安装/激活全链路、HostApi 权限白名单强制（越权拒绝）、
  启动事务与崩溃隔离黑名单双向闭环、UI 插槽与 Shell 注册表默认组件像素级一致
- **存量插件升级回归**（发布前裁决）：0.9.0 之前安装、无 hyper.json 的存量插件升级后
  HostApi（storage / send）不受影响——manifest 白名单仅作用于 v1.0 Hyper-Extension 面，
  L1–L3 wasm 宿主保持原三态授权门。已由专项回归测试实证（真实安装 → 0.9.0 重载路径 →
  storage 持久化 + send 放行），测试总数 154 → **155 全部通过**、`cargo check` 0/0、`tsc` 干净
- **校验**：`c-chat-v0.9.0-win-x64.exe` SHA-256
  `b420531da2d8f1d5bcadac68aa6d398d6b4b661ec2e7067c7659766a1ed2b1b2`
- **运行环境**：Windows 10/11 x64（需 WebView2 Runtime，Win11 自带），
  零配置，无需填写中继地址，双击即用
"""
body = body.replace(old_build, new_build)

# --- patch back -------------------------------------------------------------
data = json.dumps({
    "access_token": TOKEN,
    "tag_name": tag,
    "name": name,
    "body": body,
}).encode()
req = urllib.request.Request(API, data=data,
                             headers={"Content-Type": "application/json"},
                             method="PATCH")
try:
    r = json.load(urllib.request.urlopen(req, timeout=30))
    print("PATCH_OK", r.get("id"), r.get("tag_name"), "body_len:", len(r.get("body") or ""))
except urllib.error.HTTPError as e:
    print("HTTP", e.code, e.read().decode()[:300])
