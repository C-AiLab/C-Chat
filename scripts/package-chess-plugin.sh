#!/bin/bash
# 把 plugins/cc.chess 打成一个可安装的 .ccext（zip：manifest.json + dist/）。
# 测试、node_modules、package.json 不打进去 —— 装到别人机器上的东西只留运行需要的。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLUGIN="$ROOT/c-chat/plugins/cc.chess"
OUT_DIR="$ROOT/download"

# dist/index.html 由 dist/*.js 内联生成：视图跑在 opaque origin 的 iframe 里，
# CSP 的 'self' 不可靠，内联脚本才是稳的加载方式。
node "$ROOT/scripts/bundle-chess-view.mjs"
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
# 只装真正要跑的东西：一个 manifest 加一个自包含的视图页。
keep = {"dist/index.html"}
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    z.write(os.path.join(src, "manifest.json"), "manifest.json")
    # 文档和许可不是可选项：装到别人机器上的包，至少要能回答“这是谁的、能用吗”。
    for name in ("README.md", "LICENSE"):
        path = os.path.join(src, name)
        if not os.path.exists(path):
            raise SystemExit("package is missing " + name)
        z.write(path, name)
    for base, dirs, files in os.walk(os.path.join(src, "dist")):
        dirs.sort()
        for f in sorted(files):
            full = os.path.join(base, f)
            rel = os.path.relpath(full, src).replace(os.sep, "/")
            if rel in keep:
                z.write(full, rel)
print("packaged:", out, os.path.getsize(out), "bytes")
PY

echo "DONE $OUT"
