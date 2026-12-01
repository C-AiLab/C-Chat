#!/bin/bash
# Build the cc.sample.echo plugin:
#   guest core wasm (wasm32-unknown-unknown) -> wasm component -> .ccplugin package
# Artifacts:
#   plugins/cc-sample-echo/main.wasm                  (raw component)
#   src-tauri/tests/fixtures/cc.sample.echo.wasm     (test fixture copy)
#   download/cc.sample.echo-0.1.0.ccplugin           (installable package)
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"
ROOT="/home/z/my-project/c-chat"
PLUGIN="$ROOT/plugins/cc-sample-echo"

cd "$PLUGIN"
cargo build --release --target wasm32-unknown-unknown

command -v wasm-tools >/dev/null || { echo "wasm-tools missing (cargo install wasm-tools)"; exit 1; }
wasm-tools component new target/wasm32-unknown-unknown/release/cc_sample_echo.wasm -o "$PLUGIN/main.wasm"

# Test fixture for the Rust plugin-system tests.
cp "$PLUGIN/main.wasm" "$ROOT/src-tauri/tests/fixtures/cc.sample.echo.wasm"

# Package the installable .ccplugin (zip: plugin.json + main.wasm).
OUT_DIR="/home/z/my-project/download"
mkdir -p "$OUT_DIR"
rm -f "$OUT_DIR/cc.sample.echo-0.1.0.ccplugin"
python3 - "$PLUGIN" "$OUT_DIR/cc.sample.echo-0.1.0.ccplugin" <<'PY'
import sys, zipfile, os
src_dir, out = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    z.write(os.path.join(src_dir, "plugin.json"), "plugin.json")
    z.write(os.path.join(src_dir, "main.wasm"), "main.wasm")
print("packaged:", out, os.path.getsize(out), "bytes")
PY

echo "DONE"
