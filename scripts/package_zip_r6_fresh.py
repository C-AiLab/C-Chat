#!/usr/bin/env python3
"""r6 (p2fix) delivery zip, rebuilt from a git-derived manifest.

The original r6 script derived the file list from the r5 zip, which was
reclaimed with the sandbox download/ dir. The 102-file set is exactly
`git ls-files c-chat/` (verified: r4/r5 both had 102 files), so the
manifest is taken from git directly and every entry byte-compared to the
working tree after writing. Contents carry: P2 features (unread
persistence, real net-status lamp, taskbar flash, ctx-menu copy, dead
code removal) + the ctx-menu viewport clamp fix (9f61619).
"""
import os
import subprocess
import sys
import zipfile

SRC = "/home/z/my-project"
OUT = "/home/z/my-project/download/c-chat-src-p2fix-20261112.zip"

names = sorted(
    subprocess.run(
        ["git", "ls-files", "c-chat/"], cwd=SRC,
        capture_output=True, text=True, check=True,
    ).stdout.split()
)
print(f"manifest from git ls-files: {len(names)} files")
if len(names) != 102:
    print(f"FAIL: expected 102 files, got {len(names)}")
    sys.exit(1)

missing = [n for n in names if not os.path.exists(os.path.join(SRC, n))]
if missing:
    print("MISSING ON DISK:", missing)
    sys.exit(1)

os.makedirs(os.path.dirname(OUT), exist_ok=True)
with zipfile.ZipFile(OUT, "w", zipfile.ZIP_DEFLATED) as z:
    for n in names:
        z.write(os.path.join(SRC, n), n)

# --- verification ---------------------------------------------------------
z = zipfile.ZipFile(OUT)
got = [n for n in z.namelist() if not n.endswith("/")]
ok = True

same = set(got) == set(names) and len(got) == 102
print(f"file-set parity (102): {'PASS' if same else 'FAIL'}")
ok &= same

# NOTE: gen/schemas/* and plugins/cc-sample-neon/dist/index.html ARE part of
# the delivered set (git-tracked since the initial snapshot; the whole r2..r6
# lineage shipped them). Leak check covers only untracked junk that could
# sneak in via the manifest, plus build artifact extensions.
leaks = [n for n in got if any(
    seg in ("node_modules", "target", ".git", "tool-results")
    for seg in n.split("/")
)]
leaks += [n for n in got if n.rsplit(".", 1)[-1] in ("deb", "db", "db-wal", "db-shm", "log")]
print(f"leaked junk entries: {leaks if leaks else 'NONE'}")
ok &= not leaks

mismatch = [n for n in got if z.read(n) != open(os.path.join(SRC, n), "rb").read()]
print(f"byte parity vs working tree: {'PASS' if not mismatch else 'FAIL ' + str(mismatch)}")
ok &= not mismatch

MARKERS = {
    "c-chat/src/stores/appStore.ts": [
        "cchat-unread-", "markAllRead", "netStatus", "refreshNetStatus",
        "requestUserAttention"],
    "c-chat/src/lib/api.ts": ["netStatus", "getNetStatus"],
    "c-chat/src/pages/Main.tsx": ["markAllRead", "netStatus"],
    "c-chat/src/components/ChatWindow.tsx": [
        "ctxMenuRef", "Math.max(8, Math.min(ctx.x, maxX))", "common.copy"],
    "c-chat/src-tauri/src/network/mod.rs": [
        "net_status", "home_relay_status", "net-status"],
    "c-chat/src-tauri/src/commands/mod.rs": ["get_net_status"],
    "c-chat/src-tauri/src/events.rs": ["NET_STATUS"],
    "c-chat/src-tauri/capabilities/default.json": [
        "core:window:allow-request-user-attention",
        "core:window:allow-set-title"],
    "c-chat/src/i18n/locales/zh-CN.json": ["全部已读", "连接中"],
    "c-chat/src/i18n/locales/en-US.json": ["Mark all read", "Connecting"],
}
for path, marks in MARKERS.items():
    body = z.read(path).decode("utf-8")
    absent = [m for m in marks if m not in body]
    print(f"markers {path}: {'PASS' if not absent else 'FAIL ' + str(absent)}")
    ok &= not absent

GONE = {
    "c-chat/src/lib/api.ts": ["getTransfers"],
    "c-chat/src-tauri/src/commands/mod.rs": ["fn get_transfers"],
    "c-chat/src-tauri/src/files/mod.rs": ["fn begin_receive("],
}
for path, marks in GONE.items():
    body = z.read(path).decode("utf-8")
    present = [m for m in marks if m in body]
    print(f"dead-code gone {path}: {'PASS' if not present else 'FAIL ' + str(present)}")
    ok &= not present

fr = z.read("c-chat/src-tauri/src/files/mod.rs").decode("utf-8")
cfg_test = "#[cfg(test)]" in fr and "pub fn get_transfers" in fr
print("files::get_transfers kept under #[cfg(test)]:",
      "PASS" if cfg_test else "FAIL")
ok &= cfg_test

print(f"\nzip: {OUT}  size: {os.path.getsize(OUT)} bytes")
print("RESULT:", "PASS" if ok else "FAIL")
sys.exit(0 if ok else 1)
