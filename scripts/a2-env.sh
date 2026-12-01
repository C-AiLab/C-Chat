#!/bin/bash
# a2-env.sh — rebuild the A1 cross environment after another sandbox reclaim
# (round N+1: ~/.cargo, ~/.rustup, ~/.cache/cargo-xwin and build-cache/ all
# wiped). Mirrors REPRO_AUDIT.md §4 "A1 工具链重建" row exactly:
#   rustup(rsproxy) + 1.100.0 + msvc target + rustfmt/clippy + rust-lld link
#   cargo-xwin 0.23.1 --locked (rsproxy sparse)
#   llvm-19 five debs + libxml2-16 from USTC -> sysroot2
#   SDK re-warm (cargo-xwin download, persistent HOME)
# Tracks are idempotent + resumable. Everything lands in build-cache/ which
# survives intra-message reclaims between tool calls only partially — keep
# copies of the final exe OUTSIDE build-cache when in doubt.
set -u
BC=/home/z/my-project/build-cache
TRACK="${1:-all}"
mkdir -p "$BC"
log() { echo "[a2-env $TRACK] $*"; }

# ---------------------------------------------------------------- track: rust
track_rust() {
  export CARGO_HOME="$BC/cargo-home"
  export RUSTUP_HOME="$BC/rustup-home"
  export RUSTUP_DIST_SERVER="https://rsproxy.cn"
  export RUSTUP_UPDATE_ROOT="https://rsproxy.cn/rustup"
  export PATH="$CARGO_HOME/bin:$PATH"
  mkdir -p "$CARGO_HOME"

  if [ ! -x "$CARGO_HOME/bin/rustup" ] && [ ! -x "$CARGO_HOME/bin/cargo" ]; then
    log "downloading rustup-init from rsproxy"
    curl -sSfL "https://rsproxy.cn/rustup/dist/x86_64-unknown-linux-gnu/rustup-init" \
      -o /tmp/rustup-init || { echo "RUSTUP_INIT_DL_FAIL"; exit 1; }
    chmod +x /tmp/rustup-init
    /tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain 1.100.0 \
      || { echo "RUSTUP_INSTALL_FAIL"; exit 1; }
  else
    log "rustup already present"
  fi

  # rust-toolchain.toml pins 1.100.0 + rustfmt/clippy + msvc/wasm targets.
  rustup toolchain install 1.100.0 --profile minimal \
      --component rustfmt --component clippy \
      --target x86_64-pc-windows-msvc --target wasm32-unknown-unknown \
    || { echo "TOOLCHAIN_1100_FAIL"; exit 1; }
  rustup default 1.100.0 >/dev/null 2>&1 || true

  # crates.io mirror (availability workaround, content-identical)
  cat > "$CARGO_HOME/config.toml" <<'EOF'
[source.crates-io]
replace-with = 'rsproxy-sparse'

[source.rsproxy-sparse]
registry = "sparse+https://rsproxy.cn/index/"

[net]
git-fetch-with-cli = true
EOF

  # rust-lld lives inside the toolchain's rustlib dir; put it on PATH
  TC="$RUSTUP_HOME/toolchains/1.100.0-x86_64-unknown-linux-gnu"
  if [ -x "$TC/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld" ] && [ ! -e "$CARGO_HOME/bin/rust-lld" ]; then
    ln -s "$TC/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld" "$CARGO_HOME/bin/rust-lld"
    log "linked rust-lld into CARGO_HOME/bin"
  fi

  log "rustc: $(rustc -V 2>&1)"
  log "cargo: $(cargo -V 2>&1)"
  log "rust-lld: $(rust-lld --version 2>&1 | head -1)"
  echo "RUST_TRACK_DONE"
}

# ---------------------------------------------------------------- track: llvm
track_llvm() {
  local S2="$BC/sysroot2" D="$BC/debs"
  mkdir -p "$S2" "$D"
  # Filenames probed live from USTC (2026-11-20) — matches the A1 record
  # "llvm-19 five debs 19.1.7-22+b1 + libxml2-16" (REPRO_AUDIT.md §4).
  local LBASE="https://mirrors.ustc.edu.cn/debian/pool/main/l/llvm-toolchain-19"
  local PKGS=(
    "clang-19_19.1.7-22+b1_amd64.deb|$LBASE"
    "libclang-cpp19_19.1.7-22+b1_amd64.deb|$LBASE"
    "libllvm19_19.1.7-22+b1_amd64.deb|$LBASE"
    "libclang-common-19-dev_19.1.7-22+b1_amd64.deb|$LBASE"
    "llvm-19_19.1.7-22+b1_amd64.deb|$LBASE"
    "libxml2-16_2.15.4+dfsg-1+b1_amd64.deb|https://mirrors.ustc.edu.cn/debian/pool/main/libx/libxml2"
  )
  local d n f u
  for d in "${PKGS[@]}"; do
    f="${d%%|*}"; u="${d##*|}"
    if [ ! -s "$D/$f" ]; then
      log "fetch $f"
      curl -sSfL --retry 3 -o "$D/$f.part" "$u/$f" && mv "$D/$f.part" "$D/$f" \
        || { echo "DEB_FETCH_FAIL $f"; rm -f "$D/$f.part"; exit 1; }
    else
      log "have $f"
    fi
  done
  for f in "$D"/*.deb; do
    n="$(basename "$f")"
    if [ ! -e "$S2/.unpacked-$n" ]; then
      dpkg -x "$f" "$S2" && touch "$S2/.unpacked-$n" || { echo "DPKG_EXTRACT_FAIL $n"; exit 1; }
    fi
  done
  export LD_LIBRARY_PATH="$S2/usr/lib/llvm-19/lib:$S2/usr/lib/x86_64-linux-gnu"
  "$S2/usr/lib/llvm-19/bin/clang-cl" --version >/dev/null 2>"$BC/llvm-err.txt" \
    || { echo "CLANG_CL_RUNTIME_FAIL"; cat "$BC/llvm-err.txt"; echo "(missing soname — download the lib deb and extract to sysroot2)"; exit 1; }
  log "clang-cl: $("$S2/usr/lib/llvm-19/bin/clang-cl" --version | head -1)"
  echo "LLVM_TRACK_DONE"
}

# ---------------------------------------------------------------- track: npm
track_npm() {
  cd /home/z/my-project/c-chat || exit 1
  if [ ! -d node_modules/vite ]; then
    npm ci --no-audit --no-fund >/dev/null || { echo "NPM_CI_FAIL"; exit 1; }
    node node_modules/esbuild/install.js >/dev/null 2>&1 || true
  fi
  log "node $(node -v) / vite $(node -p "require('vite/package.json').version" 2>/dev/null || echo ?)"
  echo "NPM_TRACK_DONE"
}

# ---------------------------------------------------------------- track: xwin
track_xwin() {
  export CARGO_HOME="$BC/cargo-home"
  export RUSTUP_HOME="$BC/rustup-home"
  export RUSTUP_DIST_SERVER="https://rsproxy.cn"
  export RUSTUP_UPDATE_ROOT="https://rsproxy.cn/rustup"
  export PATH="$CARGO_HOME/bin:$PATH"
  if [ ! -x "$CARGO_HOME/bin/cargo-xwin" ]; then
    log "installing cargo-xwin 0.23.1 --locked (rsproxy sparse)"
    cargo install cargo-xwin --version 0.23.1 --locked 2>&1 | tail -3 \
      || { echo "XWIN_INSTALL_FAIL"; exit 1; }
  fi
  local V
  V="$(cargo-xwin --version 2>/dev/null | awk '{print $2}')"
  [ "$V" = "0.23.1" ] || { echo "XWIN_VERSION_MISMATCH got=$V want=0.23.1"; exit 1; }
  log "cargo-xwin $V"
  echo "XWIN_TRACK_DONE"
}

# ---------------------------------------------------------------- track: fetch
track_fetch() {
  export CARGO_HOME="$BC/cargo-home"
  export RUSTUP_HOME="$BC/rustup-home"
  export PATH="$CARGO_HOME/bin:$PATH"
  cd /home/z/my-project/c-chat/src-tauri || exit 1
  cargo fetch 2>&1 | tail -2
  echo "FETCH_TRACK_DONE"
}

case "$TRACK" in
  rust)  track_rust ;;
  llvm)  track_llvm ;;
  npm)   track_npm ;;
  xwin)  track_xwin ;;
  fetch) track_fetch ;;
  all)   track_rust && track_llvm && track_npm && track_xwin && track_fetch ;;
  *) echo "usage: a2-env.sh {rust|llvm|npm|xwin|fetch|all}" >&2; exit 2 ;;
esac
