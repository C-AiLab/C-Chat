#!/usr/bin/env python3
"""Prepare the v0.9.0 round-3 release assets (2026-11-15): bare exe, no zips.

User directive — 直接发布 exe 成品，不要安装器/卸载器，不要 zip:
release 1309550 carries the portable exe as a direct attachment; the
round-2 zip attachments (win-x64 zip + src zip) are removed.

- c-chat-v0.9.0-win-x64.exe : main.exe extracted from the round-2 win-x64
  zip — byte-identical to the verified 2026-11-14 cross-build (master
  3fa48fa == main 13524cd, clang-cl 19.1.7 + cargo-xwin CRT, crt-static,
  PE32+ x64 GUI). Re-verified here: sha256 + PE headers + version probe.
- /tmp/release-body-r3.md   : live body rewritten — asset lines for the
  direct exe, win-readme essentials folded into a Windows usage section.
- download/c-chat-win-x64-v0.9.0.exe (+ .sha256) : local archive copy.

Inputs: /tmp/rel9550_body.md (current live body, fetched via API before
running). Zip re-download only happens if /tmp/winzip/main.exe is missing.
"""
import hashlib
import os
import shutil
import struct
import subprocess
import zipfile

REPO = '/home/z/my-project'
ZIP_URL = ('https://gitee.com/C-Space-AI-Project-Lab/c-chat/releases/'
           'download/v0.9.0/c-chat-v0.9.0-win-x64.zip')
LOCAL_ZIP = '/tmp/cchat-win.zip'
EXE_SRC = '/tmp/winzip/main.exe'
EXE_OUT = '/tmp/c-chat-v0.9.0-win-x64.exe'
EXE_DL = f'{REPO}/download/c-chat-win-x64-v0.9.0.exe'
BODY_SRC = '/tmp/rel9550_body.md'
BODY_OUT = '/tmp/release-body-r3.md'
SHA256 = '6fb9ea8f2fb7351af093a13425735898bef0775d7f44216c2c017d6912eb42c1'

# --- 1) obtain + extract main.exe -------------------------------------------
if not os.path.exists(EXE_SRC):
    if not os.path.exists(LOCAL_ZIP):
        subprocess.run(['curl', '-sL', '-o', LOCAL_ZIP, ZIP_URL], check=True)
    os.makedirs('/tmp/winzip', exist_ok=True)
    with zipfile.ZipFile(LOCAL_ZIP) as z:
        z.extract('main.exe', '/tmp/winzip')

data = open(EXE_SRC, 'rb').read()
h = hashlib.sha256(data).hexdigest()
assert h == SHA256, f'sha256 mismatch: {h}'
print(f'sha256 OK  {h}')

# --- 2) PE32+ x64 GUI header check ------------------------------------------
assert data[:2] == b'MZ', 'not an MZ image'
pe_off = struct.unpack_from('<I', data, 0x3C)[0]
assert data[pe_off:pe_off + 4] == b'PE\x00\x00', 'no PE signature'
(machine, nsec) = struct.unpack_from('<HH', data, pe_off + 4)
assert machine == 0x8664, f'machine {machine:#x} != x64'
opt = pe_off + 24
(magic,) = struct.unpack_from('<H', data, opt)
assert magic == 0x20B, f'optional-header magic {magic:#x} != PE32+'
(subsystem,) = struct.unpack_from('<H', data, opt + 68)
assert subsystem == 2, f'subsystem {subsystem} != WINDOWS_GUI'
print(f'PE OK  PE32+ x64 GUI, {nsec} sections, {len(data)} bytes')

# --- 3) version-resource probe ----------------------------------------------
for probe in ('C-Chat', '0.9.0'):
    assert probe.encode('utf-16-le') in data, f'{probe!r} missing from resources'
print('version probe OK  C-Chat / 0.9.0')

# --- 4) upload + archive copies ---------------------------------------------
shutil.copyfile(EXE_SRC, EXE_OUT)
os.makedirs(f'{REPO}/download', exist_ok=True)
shutil.copyfile(EXE_SRC, EXE_DL)
with open(f'{EXE_DL}.sha256', 'w') as f:
    f.write(f'{h}  {os.path.basename(EXE_DL)}\n')
print('exe copies  ', EXE_OUT, '+', EXE_DL)

# --- 5) body rewrite ----------------------------------------------------------
body = open(BODY_SRC, encoding='utf-8').read()


def rep(old, new):
    global body
    assert old in body, f'pattern not found: {old[:60]!r}'
    assert body.count(old) == 1, f'pattern not unique: {old[:60]!r}'
    body = body.replace(old, new)


rep('- **发布日期**: 2026-11-13', '- **发布日期**: 2026-11-15')
rep('- **产品定位**: 免安装便携版（绿色版），解压即用，不生成安装包',
    '- **产品定位**: 免安装便携版（绿色版），下载即用，无需安装器 / 卸载器，不写注册表')
rep('- **Windows 便携包**: 附件 `c-chat-v0.9.0-win-x64.zip`（内含 `main.exe`，'
    'Win10/11 x64 免安装直跑；CRT 全静态，无任何 VC 运行库依赖；'
    '2026-11-14 更新：包含窗口顶部全局搜索栏）',
    '- **Windows 成品**: 附件 `c-chat-v0.9.0-win-x64.exe`（裸 exe 直发，下载后双击即用；\n'
    '  Win10/11 x64 免安装直跑；CRT 全静态，无任何 VC 运行库依赖；\n'
    '  包含窗口顶部全局搜索栏；2026-11-15 起附件由 zip 改为 exe 直发）\n'
    f'- **exe sha256**: `{SHA256}`')
rep('- **源码包**: 附件 `c-chat-src-v0.9.0.zip`（v0.9.0 标签完整源码，105 个文件，'
    '解压得到 `c-chat/` 目录）',
    '- **源码**: 标签源码归档 `v0.9.0.zip` / `v0.9.0.tar.gz`'
    '（本发行页下方自动提供，105 个文件）')

USAGE = '''## Windows 使用说明

- **运行要求**：Windows 10 及以上（x64）+ WebView2 运行时（Windows 11 已内置；
  Windows 10 通常随 Edge 自带，若提示缺失，请到微软官网下载 WebView2 Runtime 安装）
- **使用**：下载附件 `c-chat-v0.9.0-win-x64.exe`，双击即可运行，无需安装、不写注册表
- **卸载**：直接删除 exe 与本地数据目录即可（如需清理 `cchat://` 协议关联，
  请使用应用内"设置"提供的卸载清理功能）
- **安全**：P2P 局域网 / 直连通讯，默认可使用 N0 公共中继辅助打洞，在
  设置 → 网络隐私 中可开启"隐私模式"永不使用公共中继；消息与文件传输
  全程端到端加密（ChaCha20-Poly1305 / AES-GCM），数据仅保存在本机

'''
rep('## 升级说明', USAGE + '## 升级说明')

assert 'c-chat-v0.9.0-win-x64.exe' in body
assert 'win-x64.zip' not in body and 'src-v0.9.0.zip' not in body
assert 'win-readme' not in body
assert '## Windows 使用说明' in body
assert '2026-11-15' in body

open(BODY_OUT, 'w', encoding='utf-8').write(body)
print('body written', BODY_OUT, len(body), 'chars')
print('--- 版本信息 section ---')
print(body.split('## 本版概述')[0])
print('BODY_CHECK_OK')
