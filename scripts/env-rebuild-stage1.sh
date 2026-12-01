#!/bin/bash
# Stage-1 environment rebuild (all reclaimed): run three independent tracks
# in parallel inside ONE tool call (sandbox kills background processes when
# the call returns, so everything must be foreground + resumable).
#   track A: rust toolchain chain (setup-rust-chain.sh)
#   track B: npm ci + esbuild manual install
#   track C: sysroot debs download (fast-debs.sh over the saved pkglist)
set -u
cd /home/z/my-project

# --- track A: rust chain ---------------------------------------------------
(
  bash scripts/setup-rust-chain.sh
) > /tmp/rust-chain.log 2>&1 &
PID_A=$!

# --- track B: npm ci --------------------------------------------------------
(
  cd /home/z/my-project/c-chat || exit 1
  [ -d node_modules/vite ] && echo "npm: already present" && exit 0
  npm ci --no-audit --no-fund 2>&1 | tail -5
  node node_modules/esbuild/install.js && echo "esbuild: ok"
) > /tmp/npmci.log 2>&1 &
PID_B=$!

# --- track C: debs ----------------------------------------------------------
(
  mkdir -p /tmp/debs && cd /tmp/debs || exit 1
  cp /home/z/my-project/scripts/pkglist-deb13.txt /tmp/pkglist-remaining.txt
  bash /home/z/my-project/scripts/fast-debs.sh /tmp/pkglist-remaining.txt
) > /tmp/debs.log 2>&1 &
PID_C=$!

wait $PID_A; A=$?
wait $PID_B; B=$?
wait $PID_C; C=$?
echo "track A (rust)   exit=$A"
echo "track B (npm)    exit=$B"
echo "track C (debs)   exit=$C"
echo "=== rust tail ===";    tail -4 /tmp/rust-chain.log
echo "=== npm tail ===";     tail -4 /tmp/npmci.log
echo "=== debs tail ===";    tail -4 /tmp/debs.log
echo "debs now: $(ls /tmp/debs/*.deb 2>/dev/null | wc -l)"
