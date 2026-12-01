#!/usr/bin/env python3
"""C3: semantic (installer-relevant) equivalence between the doc-typed files
and examples/hello. Comments/formatting may differ; these must NOT:

  plugin.json — the ENTIRE parsed value except free-text description strings
  Cargo.toml — package name, crate-type, dependency requirements, profile
  lib.rs     — code with comments/blank lines stripped
"""
import json, re, sys
from pathlib import Path

REPO = Path("/home/z/my-project/c-chat")
HELLO = Path("/home/z/my-project/c3-verify/hello")
EX = REPO / "examples/hello"

fail = []

# --- plugin.json: parsed-equal except description free text ----------------
a = json.loads((HELLO / "plugin.json").read_text(encoding="utf-8"))
b = json.loads((EX / "plugin.json").read_text(encoding="utf-8"))
for k in sorted(set(a) | set(b)):
    if k == "description":
        continue  # display-only free text, value drift is harmless
    if a.get(k) != b.get(k):
        fail.append(f"plugin.json[{k}]: doc={a.get(k)!r} example={b.get(k)!r}")
print("plugin.json installer-relevant fields:", "EQUAL" if not fail else "DIFF")

# --- Cargo.toml: fields that shape the build -------------------------------
def cargo_bits(p):
    t = p.read_text(encoding="utf-8")
    out = {}
    for key in ("name", "version", "edition", "publish"):
        m = re.search(rf"^{key}\s*=\s*\"(.+?)\"", t, re.M)
        out[key] = m.group(1) if m else None
    out["crate-type"] = re.search(r'crate-type\s*=\s*\[(.+?)\]', t).group(1).replace(" ", "")
    deps = {}
    for m in re.finditer(r'^\s*(wit-bindgen|serde_json)\s*=\s*"(.+?)"', t, re.M):
        deps[m.group(1)] = m.group(2)
    out["deps"] = deps
    out["profile"] = re.search(r"\[profile\.release\](.*?)(\n\[|\Z)", t, re.S).group(1)
    return out

ca, cb = cargo_bits(HELLO / "Cargo.toml"), cargo_bits(EX / "Cargo.toml")
for k in ca:
    if ca[k] != cb[k]:
        fail.append(f"Cargo.toml[{k}]: doc={ca[k]!r} example={cb[k]!r}")
print("Cargo.toml build-shaping fields:", "EQUAL" if not fail else "DIFF")

# --- lib.rs: comments/whitespace stripped ----------------------------------
def strip_rust(p):
    t = p.read_text(encoding="utf-8")
    t = re.sub(r"//[^\n]*", "", t)          # line comments
    t = re.sub(r"/\*.*?\*/", "", t, flags=re.S)
    lines = [l.rstrip() for l in t.splitlines()]
    return "\n".join(l for l in lines if l.strip())

la = strip_rust(HELLO / "src/lib.rs")
lb = strip_rust(EX / "src/lib.rs")
print("lib.rs code-only:", "EQUAL" if la == lb else "DIFF")
if la != lb:
    import difflib
    for line in list(difflib.unified_diff(la.splitlines(), lb.splitlines(),
                                          "doc", "example", lineterm=""))[:30]:
        print("   ", line)
    fail.append("lib.rs code-only differs")

print("\nRESULT:", "PASS" if not fail else "FAIL")
for f in fail:
    print("  -", f)
sys.exit(0 if not fail else 1)
