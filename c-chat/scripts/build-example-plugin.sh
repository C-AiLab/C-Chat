#!/bin/bash
# build-example-plugin.sh — build & package the minimal tier-1 example
# plugin (examples/hello) into an installable .ccplugin.
#
# Recipe (the canonical one for every tier-1 guest):
#   1. cargo build --release --target wasm32-unknown-unknown  (core wasm)
#   2. wasm-tools component new <core.wasm> -o main.wasm      (componentize)
#   3. zip plugin.json + main.wasm  →  cc.example.hello-0.1.0.ccplugin
#
# Requirements: rust toolchain with the wasm32-unknown-unknown target
# (rust-toolchain.toml pins both), and wasm-tools
# (`cargo install wasm-tools --locked`).
#
# Usage: bash scripts/build-example-plugin.sh [output.ccplugin]
set -euo pipefail

HERE="$(cd "$(dirname "$0")/.." && pwd)"   # repo root
PLUGIN="$HERE/examples/hello"
OUT="${1:-$PLUGIN/cc.example.hello-0.1.0.ccplugin}"

export PATH="$HOME/.cargo/bin:$PATH"

cd "$PLUGIN"
cargo build --release --target wasm32-unknown-unknown

command -v wasm-tools >/dev/null 2>&1 || {
  echo "wasm-tools missing — install with: cargo install wasm-tools --locked" >&2
  exit 1
}
wasm-tools component new \
  target/wasm32-unknown-unknown/release/cc_example_hello.wasm \
  -o main.wasm

# Package: flat zip with plugin.json + main.wasm at the root (the installer
# rejects absolute paths, backslashes and `..` entries; the wasm must sit at
# the archive root with the `\0asm` magic).
rm -f "$OUT"
python3 - "$PLUGIN" "$OUT" <<'PY'
import sys, zipfile, os
src_dir, out = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    z.write(os.path.join(src_dir, "plugin.json"), "plugin.json")
    z.write(os.path.join(src_dir, "main.wasm"), "main.wasm")
print(f"packaged: {out} ({os.path.getsize(out)} bytes)")
PY
