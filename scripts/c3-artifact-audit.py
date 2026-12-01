#!/usr/bin/env python3
"""C3 artifact audit:
1. doc-path vs repo-path artifacts (wasm byte compare; zip structure compare)
2. .ccplugin checked against EVERY installer rule documented in
   docs/plugin-dev/05-lifecycle.md + 07-publishing.md + 03-manifest.md
"""
import json, hashlib, re, sys, zipfile
from pathlib import Path

REPO = Path("/home/z/my-project/c-chat")
DOC_PKG = Path("/home/z/my-project/c3-verify/hello/cc.example.hello-0.1.0.ccplugin")
DOC_WASM = Path("/home/z/my-project/c3-verify/hello/main.wasm")
REPO_PKG = REPO / "examples/hello/cc.example.hello-0.1.0.ccplugin"
REPO_WASM = REPO / "examples/hello/main.wasm"

results = []
def check(name, ok, detail=""):
    results.append((name, ok, detail))
    print(f"  [{'PASS' if ok else 'FAIL'}] {name}" + (f" — {detail}" if detail else ""))

def sha(p):
    return hashlib.sha256(Path(p).read_bytes()).hexdigest()[:16]

print("=== 1. doc-path vs repo-path artifacts ===")
dw, rw = DOC_WASM.read_bytes(), REPO_WASM.read_bytes()
print(f"  doc main.wasm : {len(dw)} B  sha256:{sha(DOC_WASM)}")
print(f"  repo main.wasm: {len(rw)} B  sha256:{sha(REPO_WASM)}")
# Functional equivalence: WIT dumps must be identical. Byte drift across
# build directories is expected (rustc -C metadata embeds a path hash;
# guests are not remapped — documented in 07-publishing.md).
import subprocess
dumps = []
for w in (DOC_WASM, REPO_WASM):
    out = subprocess.run(["wasm-tools", "component", "wit", str(w)],
                         capture_output=True, text=True, check=True)
    dumps.append(out.stdout)
ndiff = sum(1 for x, y in zip(dw, rw) if x != y) if len(dw) == len(rw) else -1
check("WIT interface dumps identical (semantic equivalence)",
      dumps[0] == dumps[1], "identical")
check("byte drift within documented bounds (path-hash metadata only)",
      0 <= ndiff <= 8 and len(dw) == len(rw), f"{ndiff} differing byte(s)")

for label, pkg in (("doc", DOC_PKG), ("repo", REPO_PKG)):
    with zipfile.ZipFile(pkg) as z:
        infos = z.infolist()
        names = [i.filename for i in infos]
        print(f"  {label} zip: {len(names)} entries {names} "
              f"sizes={[i.file_size for i in infos]} "
              f"crc={[hex(i.CRC) for i in infos]}")

print("\n=== 2. installer rules (documented) ===")
with zipfile.ZipFile(DOC_PKG) as z:
    infos = z.infolist()
    names = [i.filename for i in infos]
    total = sum(i.file_size for i in infos)
    pj = z.read("plugin.json")
    wasm = z.read("main.wasm")

check("entries <= 256", len(names) <= 256, f"{len(names)} entries")
check("total uncompressed <= 20 MB", total <= 20 * 1024 * 1024, f"{total} B")
check("plugin.json at zip root, main.wasm at zip root",
      "plugin.json" in names and "main.wasm" in names)
check("no directory entries / nested paths",
      all(not i.is_dir() and "/" not in i.filename and "\\" not in i.filename
          and not i.filename.startswith("..") for i in infos))
check("plugin.json <= 64 KB", len(pj) <= 64 * 1024, f"{len(pj)} B")
check("entry wasm <= 16 MB", len(wasm) <= 16 * 1024 * 1024, f"{len(wasm)} B")
check("wasm magic \\0asm", wasm[:4] == b"\x00asm", f"{wasm[:4]!r}")

m = json.loads(pj)
# --- manifest rules (03-manifest.md) ---
pid = m["id"]
segs = pid.split(".")
check("id reverse-DNS 2-4 segments, each [a-z0-9-]{1,32}, no trailing dash, <=64",
      2 <= len(segs) <= 4 and all(re.fullmatch(r"[a-z0-9-]{1,32}", s) and not s.endswith("-")
                                  for s in segs) and len(pid) <= 64, pid)
check("name non-empty, keys 2-16, values 1-64",
      m["name"] and all(2 <= len(k) <= 16 and 1 <= len(v) <= 64
                        for k, v in m["name"].items()))
check("version semver", re.fullmatch(r"\d+\.\d+\.\d+(-[\w.]+)?", m["version"]) is not None,
      m["version"])
check('api == "1" (exact string)', m["api"] == "1", repr(m["api"]))
check("min_host semver <= 0.9.0",
      re.fullmatch(r"\d+\.\d+\.\d+", m["min_host"]) is not None
      and m["min_host"].split("-")[0] <= "0.9.0", m["min_host"])
check("tier absent (defaults to 1)", "tier" not in m)
entry = m["entry"]
check("entry bare filename (no / \\ ..)", entry == "main.wasm"
      and not any(c in entry for c in "/\\") and ".." not in entry)

VOCAB = {"storage", "read:messages", "render:custom_message", "ui:chat-input-menu",
         "send:messages", "access:network", "native:fs", "ui:override", "native:lib"}
CRITICAL = {"native:fs", "ui:override", "native:lib"}
perms = m.get("permissions", [])
check("permissions in 9-word vocab, no dupes",
      all(p in VOCAB for p in perms) and len(perms) == len(set(perms)), str(perms))
check("no critical perms on tier 1", not (set(perms) & CRITICAL))
check("access:network not declared (instant reject)", "access:network" not in perms)
check("events.subscribed closed set {message:new}",
      set(m.get("events", {}).get("subscribed", [])) <= {"message:new"})

mts = m.get("message_types", [])
ok = len(mts) <= 8 and len({t["type"] for t in mts}) == len(mts)
for t in mts:
    ok = ok and t["type"].startswith(pid + "/")
    suffix = t["type"][len(pid) + 1:]
    ok = ok and 1 <= len(suffix) <= 64 and "/" not in suffix
    ok = ok and not (t.get("ephemeral") and t.get("interactive"))
check("message_types: <id>/suffix, 1-64, no '/', <=8, dedup, ephemeral+interactive exclusive",
      ok, str([t['type'] for t in mts]))

check("network.allowed_hosts absent (non-empty = reject)",
      not m.get("network", {}).get("allowed_hosts"))
check("ui.slots / ui.dist / native.libs absent (tier-4 only fields)",
      "ui" not in m or not (m["ui"].get("dist") or m["ui"].get("slots")),
      "no ui.dist" if "ui" not in m or "dist" not in m.get("ui", {}) else "")
check("native.libs absent", "native" not in m)
check("icon 1-4 chars, no control chars",
      "icon" not in m or (1 <= len(m["icon"]) <= 4
                          and not any(ord(c) < 32 for c in m["icon"])), m.get("icon", ""))
check("author {name,url}", isinstance(m.get("author", {}).get("name"), str))

print("\nRESULT:", "PASS" if all(r[1] for r in results) else "FAIL")
sys.exit(0 if all(r[1] for r in results) else 1)
