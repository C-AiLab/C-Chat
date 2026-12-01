#!/bin/bash
# Build & package the cc.sample.neon privileged extension (.ccext).
#
#   1. compile the native library  → staging/linux/libneon.so
#   2. copy plugin.json + dist/    → staging/
#   3. zip it as cc.sample.neon-0.1.0.ccext into download/
#
# The package layout inside the zip (matches install_ext expectations):
#   plugin.json            — tier-4 manifest
#   dist/index.html        — the UI-takeover frontend
#   libneon.so             — the native library (declared linux:libneon.so)
set -euo pipefail

HERE="$(cd "$(dirname "$0")/../plugins/cc-sample-neon" && pwd)"  # plugins/cc-sample-neon
STAGE="$(mktemp -d)"
OUT="${CCEXT_OUT:-/home/z/my-project/download/cc.sample.neon-0.1.0.ccext}"

cleanup() { rm -rf "$STAGE"; }
trap cleanup EXIT

# 1. native library
cc -shared -fPIC -O2 -Wall -Wextra \
   -o "$STAGE/libneon.so" \
   "$HERE/src/libneon.c"

# 2. payload
cp "$HERE/plugin.json" "$STAGE/plugin.json"
mkdir -p "$STAGE/dist"
cp "$HERE/dist/index.html" "$STAGE/dist/index.html"

# 3. zip (store paths flat — install_ext forbids absolute/.. entries)
mkdir -p "$(dirname "$OUT")"
rm -f "$OUT"
(cd "$STAGE" && zip -q -X -r "$OUT" plugin.json dist libneon.so)

echo "packaged: $OUT"
unzip -l "$OUT"
