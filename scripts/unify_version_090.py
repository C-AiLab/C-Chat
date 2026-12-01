#!/usr/bin/env python3
"""Unify version numbers to 0.9.0 in the master worktree (/tmp/mwt2).

Targets (line-precise where risky):
  - package.json            line 3  "version": "0.9.1" -> 0.9.0
  - src-tauri/tauri.conf.json line 3 same
  - src-tauri/Cargo.toml    line 3  version = "0.9.1"  -> 0.9.0
  - src-tauri/Cargo.lock    line 606 (package c-chat) -> 0.9.0
  - RELEASE_NOTES.md        prose v0.9.1 -> v0.9.0 + upgrade wording
Dependency pins (dbus 0.9.12, hashlink 0.9.1, memoffset 0.9.1,
parking_lot_core 0.9.12) are deliberately untouched.
"""
import json, sys, tomllib

WT = sys.argv[1] if len(sys.argv) > 1 else "/tmp/mwt2"
print(f"worktree: {WT}")

def patch_line(path, lineno, old, new):
    p = f"{WT}/{path}"
    with open(p, encoding="utf-8") as f:
        lines = f.readlines()
    assert lineno <= len(lines), f"{path}: line {lineno} out of range"
    if new in lines[lineno - 1]:
        print(f"  already patched {path}:{lineno}")
        return
    assert old in lines[lineno - 1], f"{path}:{lineno} expected {old!r}, got {lines[lineno-1]!r}"
    lines[lineno - 1] = lines[lineno - 1].replace(old, new)
    with open(p, "w", encoding="utf-8") as f:
        f.writelines(lines)
    print(f"  patched {path}:{lineno}")

def patch_text(path, subs):
    p = f"{WT}/{path}"
    with open(p, encoding="utf-8") as f:
        t = f.read()
    for old, new in subs:
        if old not in t:
            if new in t:
                print(f"  already applied: {path}: {old[:30]!r}")
                continue
            raise AssertionError(f"{path}: {old!r} not found")
        t = t.replace(old, new)
    with open(p, "w", encoding="utf-8") as f:
        f.write(t)
    print(f"  patched {path}: {len(subs)} substitutions")

print("[1/4] line-precise version fields")
patch_line("package.json", 3, '"version": "0.9.1"', '"version": "0.9.0"')
patch_line("src-tauri/tauri.conf.json", 3, '"version": "0.9.1"', '"version": "0.9.0"')
patch_line("src-tauri/Cargo.toml", 3, 'version = "0.9.1"', 'version = "0.9.0"')
patch_line("src-tauri/Cargo.lock", 606, 'version = "0.9.1"', 'version = "0.9.0"')

print("[2/4] RELEASE_NOTES.md prose")
patch_text("RELEASE_NOTES.md", [
    ("# C-Chat v0.9.1 Release Notes", "# C-Chat v0.9.0 Release Notes"),
    ("- **版本号**: v0.9.1（双线合并版）", "- **版本号**: v0.9.0（双线统一版）"),
    ("- **Gitee tag**: `v0.9.1`", "- **Gitee tag**: `v0.9.0`"),
    ("v0.9.1 将两条并行开发线完整合并为一条主线：",
     "v0.9.0 将两条并行开发线完整合并为一条主线："),
    ("- 从 v0.9.0 直接覆盖升级即可，数据库自动迁移（001 → 012）",
     "- 从旧版本直接覆盖升级即可，数据库自动迁移（001 → 012）"),
])

print("[3/4] syntax validation")
j1 = json.load(open(f"{WT}/package.json", encoding="utf-8"))
j2 = json.load(open(f"{WT}/src-tauri/tauri.conf.json", encoding="utf-8"))
t1 = tomllib.load(open(f"{WT}/src-tauri/Cargo.toml", "rb"))
lock = tomllib.load(open(f"{WT}/src-tauri/Cargo.lock", "rb"))
assert j1["version"] == "0.9.0", j1["version"]
assert j2["version"] == "0.9.0", j2["version"]
assert t1["package"]["version"] == "0.9.0", t1["package"]["version"]
pkgs = {p["name"]: p["version"] for p in lock["package"]}
assert pkgs["c-chat"] == "0.9.0", pkgs["c-chat"]
assert pkgs["dbus"] == "0.9.12" and pkgs["hashlink"] == "0.9.1"
assert pkgs["memoffset"] == "0.9.1" and pkgs["parking_lot_core"] == "0.9.12"
print("  package.json / tauri.conf.json / Cargo.toml / Cargo.lock parse OK, versions 0.9.0")

print("[4/4] residual scan")
import subprocess
r = subprocess.run(
    ["grep", "-rn", "--exclude-dir=.git", "--exclude-dir=node_modules",
     "--exclude-dir=target", "--exclude-dir=dist", "-e", r"0\.9\.1", "-e", "v091",
     f"{WT}/"], capture_output=True, text=True)
known_lock_deps = {  # Cargo.lock dependency pins, expected to keep 0.9.x
    f"{WT}/src-tauri/Cargo.lock:{n}" for n in (1331, 2489, 3748, 4598)
}
residual = [l for l in r.stdout.splitlines()
            if "chacha" not in l
            and l.split(":", 2)[0] + ":" + l.split(":", 2)[1] not in known_lock_deps]
assert not residual, "residual 0.9.1 references:\n" + "\n".join(residual)
print("  no residual 0.9.1 references (app files)")
print("ALL OK")
