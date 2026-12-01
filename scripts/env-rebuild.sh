#!/usr/bin/env bash
# env-rebuild.sh — reassemble the pinned Windows cross-compile toolchain
# (REPRO_AUDIT.md 钉死清单) reusing the persistent build-cache/ zone so it
# survives sandbox recycles. Mirrors c-chat/scripts/setup_build_env.sh steps
# 1-6 but redirects CARGO_HOME / RUSTUP_HOME / llvm sysroot / xwin SDK cache
# into /home/z/my-project/build-cache/ (gitignored, kept across recycles).
#
# Registry policy: rsproxy.cn sparse replacement — the documented
# availability knob (docs/REPRODUCIBLE_BUILD.md §2). crates.io DIRECT is
# HTTP/2-degraded from this sandbox (measured 2026-11-21: 23.3s per sparse
# index request vs 0.2s on rsproxy; single h2 route pathology). Content is
# identical and Cargo.lock checksums still verify every crate.
set -euo pipefail

MY=/home/z/my-project
BC=$MY/build-cache
export CARGO_HOME=$BC/cargo-home
export RUSTUP_HOME=$BC/rustup-home
export CCHAT_LLVM_ROOT=$BC/llvm
export CARGO_XWIN_DIR=$BC/xwin
export PATH="$CARGO_HOME/bin:$PATH"
LOG() { echo "[$(date +%H:%M:%S)] $*"; }

cd "$MY/c-chat"

# --- 0. registry: ensure the rsproxy sparse replacement ----------------------
if [ ! -f "$CARGO_HOME/config.toml" ]; then
  cat > "$CARGO_HOME/config.toml" <<'EOF'
[source.crates-io]
replace-with = 'rsproxy-sparse'

[source.rsproxy-sparse]
registry = "sparse+https://rsproxy.cn/index/"

[net]
git-fetch-with-cli = true
EOF
  LOG "step0: wrote rsproxy sparse replacement config"
else
  LOG "step0: cargo config present"
fi

# make the SDK cache land in build-cache no matter which path cargo-xwin uses
mkdir -p "$CARGO_XWIN_DIR" "$HOME/.cache"
ln -sfn "$CARGO_XWIN_DIR" "$HOME/.cache/cargo-xwin"

# --- 1. rust toolchain (idempotent; the 7 pinned pieces) --------------------
LOG "step1: rust 1.100.0 + components"
rustup toolchain install 1.100.0 --profile minimal \
  --component rustfmt --component clippy \
  --target x86_64-pc-windows-msvc --target wasm32-unknown-unknown
rustup default 1.100.0 >/dev/null 2>&1 || true
TC="$RUSTUP_HOME/toolchains/1.100.0-x86_64-unknown-linux-gnu"
if [ -x "$TC/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld" ]; then
  ln -sf "$TC/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld" \
    "$CARGO_HOME/bin/rust-lld"
fi
LOG "step1: $(rustc -V) / $(cargo -V) / rust-lld $(rust-lld --version 2>&1 | head -1)"

# --- 2. cargo-xwin pinned 0.23.1 --------------------------------------------
XV="$(cargo-xwin --version 2>/dev/null | awk '{print $2}' || true)"
if [ "$XV" != "0.23.1" ]; then
  LOG "step2: installing cargo-xwin 0.23.1 --locked (rsproxy sparse)"
  cargo install cargo-xwin --version 0.23.1 --locked
fi
LOG "step2: cargo-xwin $(cargo-xwin --version)"

# --- 3. llvm sysroot (exact pinned debs, deb.debian.org with USTC fallback) --
step_llvm() {
  local S="$CCHAT_LLVM_ROOT/llvm-sysroot" D="$CCHAT_LLVM_ROOT/debs"
  mkdir -p "$S" "$D"
  local PKGS=(
    "clang-19_19.1.7-22+b1_amd64.deb|pool/main/l/llvm-toolchain-19"
    "libclang-cpp19_19.1.7-22+b1_amd64.deb|pool/main/l/llvm-toolchain-19"
    "libllvm19_19.1.7-22+b1_amd64.deb|pool/main/l/llvm-toolchain-19"
    "libclang-common-19-dev_19.1.7-22+b1_amd64.deb|pool/main/l/llvm-toolchain-19"
    "llvm-19_19.1.7-22+b1_amd64.deb|pool/main/l/llvm-toolchain-19"
    "libxml2-16_2.15.4+dfsg-1+b1_amd64.deb|pool/main/libx/libxml2"
  )
  local MIRROR="${CCHAT_DEB_MIRROR:-https://deb.debian.org/debian}"
  local d f p
  for d in "${PKGS[@]}"; do
    f="${d%%|*}"; p="${d##*|}"
    if [ ! -s "$D/$f" ]; then
      LOG "step3: fetch $f"
      if ! curl -sSfL --retry 3 -o "$D/$f.part" "$MIRROR/$p/$f"; then
        MIRROR=https://mirrors.ustc.edu.cn/debian
        LOG "step3: primary mirror failed on $f — retrying via $MIRROR"
        curl -sSfL --retry 3 -o "$D/$f.part" "$MIRROR/$p/$f" \
          || { rm -f "$D/$f.part"; echo "FAIL: deb fetch $f"; exit 2; }
      fi
      mv "$D/$f.part" "$D/$f"
    else
      LOG "step3: have $f"
    fi
  done
  for f in "$D"/*.deb; do
    local b; b="$(basename "$f")"
    if [ ! -e "$S/.unpacked-$b" ]; then
      dpkg -x "$f" "$S" && touch "$S/.unpacked-$b"
    fi
  done
  if ! LD_LIBRARY_PATH="$S/usr/lib/llvm-19/lib:$S/usr/lib/x86_64-linux-gnu" \
       "$S/usr/lib/llvm-19/bin/clang-cl" --version >/dev/null 2>&1; then
    echo "FAIL: clang-cl in sysroot does not run"; exit 2
  fi
  LOG "step3: $(LD_LIBRARY_PATH="$S/usr/lib/llvm-19/lib:$S/usr/lib/x86_64-linux-gnu" "$S/usr/lib/llvm-19/bin/clang-cl" --version | head -1)"
}
step_llvm

# --- 4. node pin -------------------------------------------------------------
WANT="$(cat .nvmrc)"
if [ "$(node -v)" != "v$WANT" ]; then
  echo "FAIL: node $(node -v) != pinned v$WANT (.nvmrc)"; exit 2
fi
LOG "step4: node $(node -v) / npm $(npm -v) matches .nvmrc"

# --- 5. Windows SDK prewarm (~2GB, one-time; persists in build-cache) --------
if ! find "$CARGO_XWIN_DIR" -type f -name libucrt.lib -path '*x86_64*' 2>/dev/null | grep -q .; then
  LOG "step5: cargo xwin cache xwin (SDK 10.0.26100) — this is the long one"
  CARGO_XWIN_ACCEPT_LICENSE=1 cargo xwin cache xwin
else
  LOG "step5: SDK cache already populated"
fi

# --- 6. preflight gate -------------------------------------------------------
LOG "step6: build_windows.sh --preflight"
bash scripts/build_windows.sh --preflight
LOG "ENV READY"
