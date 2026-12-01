#!/usr/bin/env python3
"""r6 delivery zip: refresh the r5 file set from the current tree.

Structure parity with the r5 zip is enforced: same 102 files, contents
re-read from disk (which now carries the ctx-menu viewport clamp fix).
Byte-freshness spot check: ChatWindow.tsx must differ from r5 (the fix)."""
import os
import sys
import zipfile

OLD = "/home/z/my-project/download/c-chat-src-p2-20261112.zip"
NEW = "/home/z/my-project/download/c-chat-src-p2fix-20261112.zip"
SRC = "/home/z/my-project"

names = [n for n in zipfile.ZipFile(OLD).namelist() if not n.endswith("/")]
print(f"files from previous zip (r5): {len(names)}")

missing = [n for n in names if not os.path.exists(os.path.join(SRC, n))]
if missing:
    print("MISSING ON DISK:", missing)
    sys.exit(1)

with zipfile.ZipFile(NEW, "w", zipfile.ZIP_DEFLATED) as z:
    for n in sorted(names):
        z.write(os.path.join(SRC, n), n)

with zipfile.ZipFile(NEW) as z:
    got = [n for n in z.namelist() if not n.endswith("/")]
print(f"new zip (r6) files: {len(got)}  size: {os.path.getsize(NEW)} bytes")
same = set(got) == set(names)
print("file-set parity:", "PASS" if same else "FAIL")

# Byte-freshness spot check: the file the fix touched must differ from r5.
touched = [
    "c-chat/src/components/ChatWindow.tsx",
]
zo, zn = zipfile.ZipFile(OLD), zipfile.ZipFile(NEW)
stale = [n for n in touched if zo.read(n) == zn.read(n)]
print("fix freshness (ChatWindow.tsx changed):", "PASS" if not stale else f"FAIL {stale}")

# Sanity: the clamp code must actually be present in the packaged file.
src = zn.read("c-chat/src/components/ChatWindow.tsx").decode("utf-8")
markers = [
    "ctxMenuRef",
    "useLayoutEffect",
    "Math.max(8, Math.min(ctx.x, maxX))",
]
absent = [m for m in markers if m not in src]
print("clamp code present in zip:", "PASS" if not absent else f"FAIL {absent}")
sys.exit(0 if same and not stale and not absent else 1)
