#!/bin/bash
# One-shot Rust verification for this sandbox (see notes in
# ARCHITECTURE.md / commit history): the overlay upper layer drops
# freshly-written gitignored dirs (node_modules, dist, parts of target)
# between tool calls, so every verification pass must rebuild them
# in the SAME call, keep one profile (no debuginfo, no incremental) so
# target/ artifacts are shared, and watch the disk (>= 1.0G free or the
# losses get worse).
#
# Usage: bash scripts/verify-rust.sh [check|test|both]   (default: both)
set -u
MODE="${1:-both}"
cd /home/z/my-project/c-chat || exit 1

# --- ephemeral frontend prerequisites --------------------------------------
if [ ! -x node_modules/.bin/tsc ] || [ ! -d node_modules/vite ]; then
  echo "== node_modules missing -> npm ci =="
  npm ci --no-audit --no-fund --ignore-scripts >/dev/null 2>&1 \
    && node node_modules/esbuild/install.js >/dev/null 2>&1 \
    || { echo "NPM_CI_FAILED"; exit 1; }
fi
if [ ! -f dist/index.html ]; then
  echo "== dist missing -> vite build =="
  npm run build >/dev/null 2>&1 || { echo "VITE_BUILD_FAILED"; exit 1; }
fi

source /home/z/my-project/scripts/rust-test-env.sh
cd src-tauri || exit 1
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0

FAIL=0
if [ "$MODE" = "check" ] || [ "$MODE" = "both" ]; then
  # retry loop: the sandbox occasionally SIGBUSes a linker (transient)
  for i in 1 2 3; do
    OUT=$(cargo check 2>&1); E=$?
    [ $E -eq 0 ] && break
    echo "cargo check attempt $i exit=$E"; echo "$OUT" | grep -E "^error" | head -5
    sleep 2
  done
  W=$(echo "$OUT" | grep -c "^warning")
  echo "CARGO_CHECK_EXIT=$E WARNINGS=$W"
  [ $E -ne 0 ] && FAIL=1
  [ "$W" != "0" ] && { echo "$OUT" | grep "^warning" | head -10; FAIL=1; }
fi

if [ "$MODE" = "test" ] || [ "$MODE" = "both" ]; then
  for i in 1 2 3; do
    OUT=$(cargo test 2>&1); E=$?
    [ $E -eq 0 ] && break
    echo "cargo test attempt $i exit=$E"; echo "$OUT" | grep -E "^error" | head -5
    sleep 2
  done
  echo "$OUT" | grep -E "^test result" || true
  echo "CARGO_TEST_EXIT=$E"
  [ $E -ne 0 ] && FAIL=1
fi

echo "DISK_FREE=$(df -h / | awk 'NR==2 {print $4}')"
exit $FAIL
