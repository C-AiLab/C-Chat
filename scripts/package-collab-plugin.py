#!/usr/bin/env python3
"""Package plugins/cc.collab into download/cc.collab-<version>.ccext.

Only runtime files go in: manifest.json, dist/index.html, README.md, LICENSE.
Usage: python scripts/package-collab-plugin.py
"""
from __future__ import annotations

import json
import os
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PLUGIN = ROOT / "c-chat" / "plugins" / "cc.collab"
OUT_DIR = ROOT / "download"


def main() -> None:
    manifest = json.loads((PLUGIN / "manifest.json").read_text(encoding="utf-8"))
    version = manifest["version"]
    out = OUT_DIR / f"cc.collab-{version}.ccext"
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    if out.exists():
        out.unlink()
    runtime = ["manifest.json", "dist/index.html", "README.md", "LICENSE"]
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for rel in runtime:
            path = PLUGIN / rel
            if not path.is_file():
                raise SystemExit(f"missing {rel}; run node scripts/bundle-collab-view.mjs first")
            z.write(path, rel)
    print(f"packaged: {out} {out.stat().st_size} bytes")


if __name__ == "__main__":
    main()