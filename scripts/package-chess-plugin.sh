#!/bin/bash
# 把 plugins/cc.chess 打成一个可安装的 .ccext（zip：manifest.json + dist/）。
# 测试、node_modules、package.json 不打进去 —— 装到别人机器上的东西只留运行需要的。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLUGIN="$ROOT/c-chat/plugins/cc.chess"
OUT_DIR="$ROOT/download"
VER="$(python3 - "$PLUGIN/manifest.json" <<'PY'
import json, sys
print(json.load(open(sys.argv[1], encoding="utf-8"))["version"])
PY
)"
OUT="$OUT_DIR/cc.chess-${VER}.ccext"

mkdir -p "$OUT_DIR"
rm -f "$OUT"
python3 - "$PLUGIN" "$OUT" <<'PY'
import os, sys, zipfile

src, out = sys.argv[1], sys.argv[2]
keep_prefix = ("dist/",)
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    z.write(os.path.join(src, "manifest.json"), "manifest.json")
    for name in ("README.md",):
        path = os.path.join(src, name)
        if os.path.exists(path):
            z.write(path, name)
    for base, dirs, files in os.walk(os.path.join(src, "dist")):
        dirs.sort()
        for f in sorted(files):
            full = os.path.join(base, f)
            rel = os.path.relpath(full, src).replace(os.sep, "/")
            if rel.startswith(keep_prefix):
                z.write(full, rel)
print("packaged:", out, os.path.getsize(out), "bytes")
PY

echo "DONE $OUT"
