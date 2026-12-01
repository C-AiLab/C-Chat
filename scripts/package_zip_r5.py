#!/usr/bin/env python3
"""P2 (r5) delivery zip: refresh the r4 file set from the current tree.

Structure parity with the r4 zip is enforced: same 102 files, contents
re-read from disk (which now carries the P2 commit)."""
import os
import sys
import zipfile

OLD = "/home/z/my-project/download/c-chat-src-p1-20261112.zip"
NEW = "/home/z/my-project/download/c-chat-src-p2-20261112.zip"
SRC = "/home/z/my-project"

names = [n for n in zipfile.ZipFile(OLD).namelist() if not n.endswith("/")]
print(f"files from previous zip (r4): {len(names)}")

missing = [n for n in names if not os.path.exists(os.path.join(SRC, n))]
if missing:
    print("MISSING ON DISK:", missing)
    sys.exit(1)

with zipfile.ZipFile(NEW, "w", zipfile.ZIP_DEFLATED) as z:
    for n in sorted(names):
        z.write(os.path.join(SRC, n), n)

with zipfile.ZipFile(NEW) as z:
    got = [n for n in z.namelist() if not n.endswith("/")]
print(f"new zip (r5) files: {len(got)}  size: {os.path.getsize(NEW)} bytes")
same = set(got) == set(names)
print("file-set parity:", "PASS" if same else "FAIL")

# Byte-freshness spot check: files P2 touched must differ from r4.
touched = [
    "c-chat/src/stores/appStore.ts",
    "c-chat/src/pages/Main.tsx",
    "c-chat/src/components/ChatWindow.tsx",
    "c-chat/src/lib/api.ts",
    "c-chat/src-tauri/src/network/mod.rs",
    "c-chat/src-tauri/src/commands/mod.rs",
    "c-chat/src-tauri/src/events.rs",
    "c-chat/src-tauri/capabilities/default.json",
    "c-chat/src/i18n/locales/zh-CN.json",
]
zo, zn = zipfile.ZipFile(OLD), zipfile.ZipFile(NEW)
stale = [n for n in touched if zo.read(n) == zn.read(n)]
print("P2 files fresh:", "PASS" if not stale else f"FAIL {stale}")
sys.exit(0 if same and not stale else 1)
