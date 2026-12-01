#!/usr/bin/env python3
"""Validate the c-chat delivery zip: no leaked dirs, key files present."""
import sys
import zipfile

path = "/home/z/my-project/download/c-chat-multiaccount-20261103.zip"
z = zipfile.ZipFile(path)
names = z.namelist()

leaks = [n for n in names if any(
    seg in ("node_modules", "target", "dist", ".git", "gen")
    for seg in n.split("/")
)]
harness = [n for n in names if "screenshot" in n.lower()]

required = [
    "c-chat/src-tauri/src/account.rs",
    "c-chat/src-tauri/Cargo.toml",
    "c-chat/src/pages/Login.tsx",
    "c-chat/src/components/CreateAccountPanel.tsx",
    "c-chat/src/components/ChevronDown.tsx",
    "c-chat/src/components/AccountSwitcher.tsx",
    "c-chat/src/lib/api.ts",
    "c-chat/src/i18n/locales/zh-CN.json",
    "c-chat/src/i18n/locales/en-US.json",
    "c-chat/vite.config.ts",
    "c-chat/package.json",
    "c-chat/src-tauri/tauri.conf.json",
]
missing = [r for r in required if r not in names]

print(f"total entries: {len(names)}")
print(f"leaked heavy dirs: {leaks if leaks else 'NONE'}")
print(f"harness leftovers: {harness if harness else 'NONE'}")
print(f"missing key files: {missing if missing else 'NONE'}")

# vite.config must be the restored version (no watch ignore)
cfg = z.read("c-chat/vite.config.ts").decode()
assert "src-tauri" not in cfg, "vite.config.ts still has TEMP watch ignore!"
print("vite.config.ts: restored OK")

# Login.tsx must have the up-when-collapsed rotation
login = z.read("c-chat/src/pages/Login.tsx").decode()
assert "dropdownOpen ? '' : 'rotate-180'" in login, "chevron logic missing!"
assert "duration-300" in login, "smooth rotation missing!"
assert "accountIdPlaceholder" not in z.read("c-chat/src/i18n/locales/zh-CN.json").decode(), \
    "stale accountId placeholder in zh locale"
print("Login.tsx: chevron-up collapsed / rotate-down expanded OK")

ok = not leaks and not harness and not missing
print("RESULT:", "PASS" if ok else "FAIL")
sys.exit(0 if ok else 1)
