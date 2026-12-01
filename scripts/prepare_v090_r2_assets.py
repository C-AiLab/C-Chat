#!/usr/bin/env python3
"""Prepare the refreshed v0.9.0 release assets (2026-11-14 round 2):

- c-chat-v0.9.0-win-x64.zip : new main.exe (built from master 3fa48fa,
  includes the window-top global search bar) + updated win-readme.txt,
  same structure as the 2026-11-13 zip it replaces.
- c-chat-src-v0.9.0.zip     : git archive of master 3fa48fa (105 files,
  c-chat/ prefix) — replaces the 103-file one.
- /tmp/release-body.md      : current release body with targeted updates
  (date, file count, test count 96→104, search-bar section, exe note).

Run from anywhere; paths are absolute.
"""
import subprocess
import zipfile
import os

REPO = '/home/z/my-project'
EXE = f'{REPO}/download/c-chat-win-x64-v0.9.0.exe'
OUT = '/tmp'

README = """C-Chat v0.9.0 — Windows x64 便携版
====================================

【运行要求】
- Windows 10 及以上（x64）
- WebView2 运行时（Windows 11 已内置；Windows 10 通常随 Edge 自带，
  若提示缺失，请到微软官网下载 WebView2 Runtime 安装）

【使用方法】
- 解压到任意目录，双击 main.exe 即可运行，无需安装、不写注册表
- 卸载时直接删除整个目录即可（如需清理 cchat:// 协议关联，
  请使用应用内"设置"提供的卸载清理功能）

【安全说明】
- 程序为 P2P 局域网/直连通讯，默认可使用 N0 公共中继辅助打洞；
  在 设置 → 网络隐私 中可开启"隐私模式"，永不使用公共中继
- 消息与文件传输全程端到端加密（ChaCha20-Poly1305 / AES-GCM）
- 数据仅保存在本机，不上传任何服务器

【本版特性（v0.9.0 双线统一版）】
- 私聊 / 群聊（gossip 定时同步）、@提及、消息撤回、消息折叠
- P2P 文件传输（iroh-blobs），群文件共享，传输可重试/中止
- 多账户注册 / 热切换；插件系统 L1–L4（wasmtime 沙箱）
- 投递状态机（pending/sent/failed），失败气泡可点击重试
- 未读角标、真实网络状态灯、任务栏闪烁、右键复制
- 全局搜索栏：窗口顶部一站式搜索好友 / 群组 / 聊天记录 / 插件，
  Ctrl+K 快速聚焦，结果键盘导航、点击直达会话或消息
- 隐私模式（永不使用 N0 中继）、优雅关机、单实例

完整说明见仓库 README.md 与 RELEASE_NOTES.md。
"""

SEARCH_SECTION = """## 本版更新（2026-11-14）：全局搜索栏

- **窗口顶部全局搜索**（LM Studio 风格）：全宽顶栏 + 居中胶囊搜索框，
  输入后在顶栏正下方弹出居中结果小卡片，悬浮于界面之上不挤压布局
- **四大搜索域**：好友（含在线状态）、群组、聊天记录（跨全部会话、
  匹配处高亮、非文本消息带类型徽标）、插件与扩展（本地化名称全语言匹配）
- **快捷键与键盘导航**：Ctrl/⌘+K 随处聚焦；↑/↓/Enter/Esc 完整走查
- **结果直达**：好友/群组 → 打开会话；聊天记录 → 跳转会话并滚动到
  该消息行闪亮定位；插件 → 直达插件管理页
- 后端新增 `global_search` 命令与 8 项单元测试（通配符转义、片段截取、
  分区匹配、排序、字面通配符、本地化插件名等），测试总数 96 → 104

"""

# --- 1) win-x64 zip ---------------------------------------------------------
win_zip = f'{OUT}/c-chat-v0.9.0-win-x64.zip'
with zipfile.ZipFile(win_zip, 'w', zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    z.write(EXE, 'main.exe')
    z.writestr('win-readme.txt', README)
print('win zip:', win_zip, os.path.getsize(win_zip), 'bytes')

# --- 2) src zip (git archive from repo ROOT — subdir cwd silently filters) --
src_zip = f'{OUT}/c-chat-src-v0.9.0.zip'
subprocess.run(
    ['git', 'archive', '--format=zip', '--prefix=c-chat/',
     '-o', src_zip, '3fa48fa'],
    cwd=REPO, check=True,
)
with zipfile.ZipFile(src_zip) as z:
    files = [n for n in z.namelist() if not n.endswith('/')]
    print('src zip:', src_zip, os.path.getsize(src_zip),
          'bytes,', len(files), 'files')

# --- 3) release body --------------------------------------------------------
old = open('/tmp/rel_body_old.md', encoding='utf-8').read()
body = old.replace('发布日期: 2026-11-13', '发布日期: 2026-11-14')
body = body.replace('103 个文件', '105 个文件')
body = body.replace('Rust 测试 **96 / 96 通过**', 'Rust 测试 **104 / 104 通过**')
body = body.replace(
    '后端单元 + 集成测试 **96 / 96 通过**（含隐私守卫真机中继测试）',
    '后端单元 + 集成测试 **104 / 104 通过**（含隐私守卫真机中继、'
    '全局搜索 8 项新测试）')
body = body.replace(
    '（内含 `main.exe`，Win10/11 x64 免安装直跑；CRT 全静态，无任何 VC 运行库依赖）',
    '（内含 `main.exe`，Win10/11 x64 免安装直跑；CRT 全静态，无任何 VC '
    '运行库依赖；2026-11-14 更新：包含窗口顶部全局搜索栏）')
assert '## 升级说明' in body
body = body.replace('## 升级说明', SEARCH_SECTION + '## 升级说明', 1)
open(f'{OUT}/release-body.md', 'w', encoding='utf-8').write(body)
print('body written:', len(body), 'chars')
for probe in ('2026-11-14', '105 个文件', '104 / 104', '全局搜索栏'):
    assert probe in body, probe
print('BODY_CHECK_OK')
