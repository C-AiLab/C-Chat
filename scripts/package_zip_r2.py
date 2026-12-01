#!/usr/bin/env python3
"""Repackage the source zip with the CURRENT working tree, keeping the exact
file set of the previous delivery zip (structure parity guaranteed)."""
import os
import sys
import zipfile

OLD = "/home/z/my-project/download/c-chat-src-p0-20261111-r2.zip"
NEW = "/home/z/my-project/download/c-chat-src-telemetry-20261111.zip"
SRC = "/home/z/my-project"

names = [n for n in zipfile.ZipFile(OLD).namelist() if not n.endswith("/")]
print(f"files from previous zip: {len(names)}")

missing = [n for n in names if not os.path.exists(os.path.join(SRC, n))]
if missing:
    print("MISSING ON DISK:", missing)
    sys.exit(1)

with zipfile.ZipFile(NEW, "w", zipfile.ZIP_DEFLATED) as z:
    for n in sorted(names):
        z.write(os.path.join(SRC, n), n)

with zipfile.ZipFile(NEW) as z:
    got = [n for n in z.namelist() if not n.endswith("/")]
print(f"new zip files: {len(got)}  size: {os.path.getsize(NEW)} bytes")
same = set(got) == set(names)
print("file-set parity:", "PASS" if same else "FAIL")
sys.exit(0 if same else 1)
