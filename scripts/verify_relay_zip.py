#!/usr/bin/env python3
"""Validate the relay-hardening delivery zip: no leaked dirs, key files present."""
import sys
import zipfile

path = "/home/z/my-project/download/c-chat-relay-hardening-20261108.zip"
z = zipfile.ZipFile(path)
names = z.namelist()

leaks = [n for n in names if any(
    seg in ("node_modules", "target", "dist", ".git", "gen")
    for seg in n.split("/")
)]
harness = [n for n in names if "screenshot" in n.lower()]

required = [
    "c-chat/src-tauri/src/network/mod.rs",
    "c-chat/src-tauri/src/account.rs",
    "c-chat/src-tauri/Cargo.toml",
    "c-chat/src/components/SettingsModal.tsx",
    "c-chat/src/pages/Login.tsx",
    "c-chat/src/lib/api.ts",
    "c-chat/src/i18n/locales/zh-CN.json",
    "c-chat/src/i18n/locales/en-US.json",
    "c-chat/vite.config.ts",
    "c-chat/package.json",
    "c-chat/src-tauri/tauri.conf.json",
]
missing = [r for r in required if r not in names]

# The hardened relay code must be inside.
net = z.read("c-chat/src-tauri/src/network/mod.rs").decode("utf-8")
checks = {
    "is_safe_relay_url defined": "fn is_safe_relay_url" in net,
    "scheme gate in resolve": 'Ok(url) if is_safe_relay_url(&url)' in net,
    "unreachable degradation test": "custom_relay_unreachable_does_not_crash_endpoint" in net,
    "dangerous protocol test": "custom_relay_rejects_dangerous_protocols" in net,
    "garbage input test": "custom_relay_rejects_garbage_gracefully" in net,
}
settings = z.read("c-chat/src/components/SettingsModal.tsx").decode("utf-8")
checks["frontend validateRelayUrl"] = "validateRelayUrl" in settings
checks["frontend red error text"] = "text-red-500" in settings
zh = z.read("c-chat/src/i18n/locales/zh-CN.json").decode("utf-8")
checks["zh relayInvalidUrl"] = "relayInvalidUrl" in zh
en = z.read("c-chat/src/i18n/locales/en-US.json").decode("utf-8")
checks["en relayInvalidUrl"] = "relayInvalidUrl" in en

ok = True
if leaks:
    ok = False
    print(f"LEAKED build dirs: {leaks[:5]}")
if harness:
    ok = False
    print(f"LEAKED harness files: {harness[:5]}")
if missing:
    ok = False
    print(f"MISSING required files: {missing}")
for name, passed in checks.items():
    print(f"{'PASS' if passed else 'FAIL'}  {name}")
    ok = ok and passed
print(f"\n{len(names)} files, zip is {'VALID' if ok else 'INVALID'}")
sys.exit(0 if ok else 1)
