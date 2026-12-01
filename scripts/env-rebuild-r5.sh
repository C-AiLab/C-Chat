#!/bin/bash
# Persistent-zone environment rebuild, round 5 (build-cache was wiped again).
# Three tracks in parallel inside ONE foreground call — background processes
# do not survive between calls, but every track is resumable and skips work
# that already exists, so re-running this script just continues.
#
#   track A: rust toolchain -> build-cache/{cargo-home,rustup-home} (rsproxy)
#   track B: npm ci         -> c-chat/node_modules (+ manual esbuild install)
#   track C: sysroot debs   -> build-cache/sysroot-host (rootless-apt / USTC,
#                              the flavor test-round.sh expects)
#
# Source scripts/rust-env-persist.sh + host-sysroot-env.sh after completion.
set -u
BC=/home/z/my-project/build-cache
mkdir -p "$BC"
cd /home/z/my-project

# --- track A: rust chain into the persistent zone --------------------------
(
  export CARGO_HOME="$BC/cargo-home"
  export RUSTUP_HOME="$BC/rustup-home"
  export RUSTUP_DIST_SERVER="https://rsproxy.cn"
  export RUSTUP_UPDATE_ROOT="https://rsproxy.cn/rustup"
  export PATH="$CARGO_HOME/bin:$PATH"
  if [ ! -x "$CARGO_HOME/bin/rustc" ]; then
    curl -sSfL "https://rsproxy.cn/rustup/dist/x86_64-unknown-linux-gnu/rustup-init" -o /tmp/rustup-init \
      || { echo "RUSTUP_INIT_DOWNLOAD_FAILED"; exit 1; }
    chmod +x /tmp/rustup-init
    /tmp/rustup-init -y --no-modify-path --default-toolchain stable --profile minimal \
      || { echo "RUSTUP_INSTALL_FAILED"; exit 1; }
  fi
  rustup target add wasm32-unknown-unknown || { echo "TARGET_ADD_FAILED"; exit 1; }
  rustc -V || exit 1
  mkdir -p "$CARGO_HOME"
  cat > "$CARGO_HOME/config.toml" <<'EOF'
[source.crates-io]
replace-with = 'rsproxy-sparse'

[source.rsproxy-sparse]
registry = "sparse+https://rsproxy.cn/index/"

[net]
git-fetch-with-cli = true
EOF
  cd /home/z/my-project/c-chat/src-tauri || { echo "SRC_NOT_FOUND"; exit 1; }
  timeout 480 cargo fetch || echo "CARGO_FETCH_INCOMPLETE"
  echo "RUST_CHAIN_DONE"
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

# --- track C: sysroot-host debs (rootless-apt, USTC) ------------------------
(
  RA=/home/z/my-project/scripts/rootless-apt.sh
  bash "$RA" update >/dev/null 2>&1 || echo "APT_UPDATE_SOFT_FAIL"
  PKGS="libgtk-3-dev libwebkit2gtk-4.1-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev \
    libxdo-dev libpango1.0-dev libcairo2-dev libatk1.0-dev libharfbuzz-dev \
    libfribidi-dev libfontconfig-dev libfreetype-dev libpng-dev libpixman-1-dev \
    libx11-dev libxext-dev libxfixes-dev libxcursor-dev libxrandr-dev \
    libxinerama-dev libxi-dev libxcomposite-dev libxdamage-dev libxrender-dev \
    libxcb1-dev libxcb-shm0-dev libxcb-render0-dev libxau-dev libxdmcp-dev \
    libxkbcommon-dev libepoxy-dev libsqlite3-dev libpsl-dev libnghttp2-dev \
    libbrotli-dev zlib1g-dev \
    libwayland-dev libegl-dev libgl-dev libglx-dev libglvnd-dev libopengl-dev \
    libcloudproviders-dev libzstd-dev libatk-bridge2.0-dev libatspi2.0-dev libdbus-1-dev libsystemd-dev \
    libxtst-dev libayatana-appindicator3-dev libdbusmenu-glib-dev libayatana-indicator3-dev libayatana-ido3-dev"
  bash "$RA" fetch $PKGS 2>&1 | tail -3
  echo "SYSROOT_HOST_DONE"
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
echo "=== debs tail ===";    tail -6 /tmp/debs.log
echo "marker files:"
ls "$BC"/cargo-home/bin/rustc 2>/dev/null && echo A_OK
[ -d /home/z/my-project/c-chat/node_modules/vite ] && echo B_OK
[ -d "$BC/sysroot-host/usr/lib/x86_64-linux-gnu/pkgconfig" ] && echo C_OK
