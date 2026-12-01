#!/usr/bin/env python3
"""Repack cc.sample.echo-0.1.0.ccplugin after the icon addition in
plugin.json. Pulls main.wasm from the built fixture, validates the manifest
against the host rules we can check locally, and refreshes:
  * download/cc.sample.echo-0.1.0.ccplugin  (deliverable copy)
  * src-tauri/tests/fixtures/ copy stays as-is (wasm unchanged)."""
import json
import zipfile
import os

ROOT = "/home/z/my-project/c-chat"
WASM = os.path.join(ROOT, "src-tauri/tests/fixtures/cc.sample.echo.wasm")
PLUGIN_JSON = os.path.join(ROOT, "plugins/cc-sample-echo/plugin.json")
OUT = "/home/z/my-project/download/cc.sample.echo-0.1.0.ccplugin"

with open(PLUGIN_JSON, encoding="utf-8") as f:
    manifest = json.load(f)

# Sanity checks mirroring manifest::validate() for the fields we touch.
assert manifest["id"] == "cc.sample.echo"
assert manifest["api"] == "1"
assert manifest["icon"] and len(manifest["icon"]) <= 4
assert manifest["entry"] == "main.wasm"
assert not any("\\" in p or p.startswith("/") for p in ["plugin.json", "main.wasm"])

with open(WASM, "rb") as f:
    wasm_bytes = f.read()
assert wasm_bytes[:4] == b"\x00asm", "fixture lost its wasm magic"

with open(PLUGIN_JSON, encoding="utf-8") as f:
    pj_bytes = f.read()

with zipfile.ZipFile(OUT, "w", zipfile.ZIP_DEFLATED) as z:
    z.writestr("plugin.json", pj_bytes)
    z.writestr("main.wasm", wasm_bytes)

size = os.path.getsize(OUT)
print(f"packed {OUT}: {size} bytes (plugin.json {len(pj_bytes)}B + wasm {len(wasm_bytes)}B)")
