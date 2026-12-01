#!/usr/bin/env python3
"""Validate the P0 delivery zip against the current working tree.

Checks: (1) no leaked dirs, (2) every zip file matches the working tree
byte-for-byte, (3) P0-touched files present, (4) nothing required missing.
"""
import filecmp
import os
import sys
import zipfile

ZIP = "/home/z/my-project/download/c-chat-src-telemetry-20261111.zip"
SRC = "/home/z/my-project"

z = zipfile.ZipFile(ZIP)
names = [n for n in z.namelist() if not n.endswith("/")]

leaks = [n for n in names if any(
    seg in ("node_modules", "target", "dist", ".git", "tool-results")
    for seg in n.split("/")
)]
print(f"files in zip: {len(names)}  leaked-dirs: {len(leaks)}")
for n in leaks[:10]:
    print("  LEAK:", n)

required = [
    "c-chat/src-tauri/src/commands/mod.rs",
    "c-chat/src-tauri/src/messaging/mod.rs",
    "c-chat/src-tauri/src/main.rs",
    "c-chat/src/components/ChatWindow.tsx",
    "c-chat/src/components/FriendPanel.tsx",
    "c-chat/src/components/ImageLightbox.tsx",
    "c-chat/src/stores/appStore.ts",
    "c-chat/src/lib/api.ts",
    "c-chat/src/i18n/locales/zh-CN.json",
    "c-chat/src/i18n/locales/en-US.json",
    "c-chat/src-tauri/tauri.conf.json",
    "c-chat/package.json",
]
missing = [r for r in required if r not in names]
print(f"required-missing: {len(missing)}")
for m in missing:
    print("  MISSING:", m)

z.extractall("/tmp/zipcheck")
diff = []
for n in names:
    disk = os.path.join(SRC, n)
    if not os.path.exists(disk):
        diff.append((n, "not-on-disk"))
        continue
    if not filecmp.cmp(disk, os.path.join("/tmp/zipcheck", n), shallow=False):
        diff.append((n, "differs"))
print(f"content-mismatches: {len(diff)}")
for n, why in diff[:15]:
    print("  DIFF:", n, why)

ok = not leaks and not missing and not diff
print("RESULT:", "PASS" if ok else "FAIL")
sys.exit(0 if ok else 1)
