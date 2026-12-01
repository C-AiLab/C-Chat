#!/usr/bin/env bash
# setup_build_env.sh — one-shot, idempotent, resumable installer for the
# PINNED Windows cross-compile toolchain (REPRO_AUDIT.md §8 "钉死清单").
#
# Distilled from the recorded A1/A2 environment rebuild recipes (which lived
# in sandbox-only scripts: a2-env.sh / a2-win-env.sh) with every
# sandbox-specific concern removed — no persistent build-cache zone, no HOME
# redirection, no disk-waterfall logic. Everything installs to STANDARD
# user-space locations, so any Debian 13 x86_64 machine (or container) can
# run it:
#   CARGO_HOME    ~/.cargo          (rustup shims, cargo-xwin, rust-lld symlink)
#   RUSTUP_HOME   ~/.rustup         (rust 1.100.0 toolchain)
#   LLVM sysroot  $CCHAT_LLVM_ROOT/llvm-sysroot   (default ~/.cchat-build-env;
#                 the exact .deb files are kept in $CCHAT_LLVM_ROOT/debs so
#                 interrupted extractions can resume without re-downloading)
#   xwin SDK      ~/.cache/cargo-xwin            (cargo-xwin's default cache)
#
# What it installs/verifies (versions are the pinned recipe, not "latest"):
#   1. rustup + rust 1.100.0 + the 7 pieces named by rust-toolchain.toml
#      (rustc, cargo, rust-std host, rust-std x86_64-pc-windows-msvc,
#       rust-std wasm32-unknown-unknown, rustfmt, clippy)
#      + rust-lld symlinked into ~/.cargo/bin (rustup ships no shim for it)
#   2. cargo-xwin 0.23.1 (--locked; NEVER latest — it decides the SDK version)
#   3. llvm-19 five debs + libxml2-16 (exact filenames, Debian trixie pool)
#      → clang-cl 19.1.7 and llvm-lib in a private sysroot, no root needed
#   4. Node 24.22.3 checked against the committed .nvmrc (install NOT
#      automated — use nvm / a system package; mismatch = hard fail)
#   5. Windows SDK prewarm: `cargo xwin cache xwin` (SDK 10.0.26100)
#   6. Final gate: scripts/build_windows.sh --preflight (E01-E07 all pass)
#
# Network-restricted environments (all optional, content-identical mirrors):
#   RUSTUP_DIST_SERVER / RUSTUP_UPDATE_ROOT   standard rustup knobs, e.g.
#                                            https://rsproxy.cn (A1/A2 record)
#   CCHAT_DEB_MIRROR                         Debian mirror root, default
#                                            https://deb.debian.org/debian
#                                            (e.g. https://mirrors.ustc.edu.cn/debian)
#   CCHAT_CARGO_INDEX_MIRROR                 sparse registry URL; when set,
#                                            crates.io is replaced in
#                                            ~/.cargo/config.toml, e.g.
#                                            sparse+https://rsproxy.cn/index/
# By default the Windows-SDK download accepts the license non-interactively
# (CARGO_XWIN_ACCEPT_LICENSE=1) because the SDK is a hard prerequisite; unset
# it if you prefer cargo-xwin's interactive prompt.
#
# Idempotency/resume: every step checks before doing, prints version
# evidence after, and can be re-run after an interruption (a killed
# extraction re-extracts only what the .unpacked-* sentinels say is missing;
# dpkg -x is re-entrant). Second run on a ready machine takes seconds.
#
# Exit codes: 0 environment ready (E01-E07 gate passed) · 2 any step failed
# (message carries the step name and underlying error; fix and re-run).
set -u

ROOT="$(cd "$(dirname "$0")/.." && pwd)"     # c-chat/
LLVM_ROOT="${CCHAT_LLVM_ROOT:-$HOME/.cchat-build-env}"
DEB_MIRROR="${CCHAT_DEB_MIRROR:-https://deb.debian.org/debian}"
RUSTUP_UPDATE_ROOT="${RUSTUP_UPDATE_ROOT:-https://static.rust-lang.org/rustup}"
export RUSTUP_UPDATE_ROOT
mkdir -p "$LLVM_ROOT"

die() { echo "setup_build_env: FAIL: $*" >&2; exit 2; }
log() { echo "[setup] $*"; }

# Standard locations must win even if the caller forgot to PATH them.
case ":$PATH:" in *":$HOME/.cargo/bin:"*) ;; *) export PATH="$HOME/.cargo/bin:$PATH" ;; esac

# ---------------------------------------------------------------- 1. rust ----
step_rust() {
  export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
  if [ ! -x "$HOME/.cargo/bin/rustup" ] && [ ! -x "$HOME/.cargo/bin/cargo" ]; then
    log "rust: downloading rustup-init from $RUSTUP_UPDATE_ROOT"
    curl -sSfL --retry 3 "$RUSTUP_UPDATE_ROOT/dist/x86_64-unknown-linux-gnu/rustup-init" \
      -o /tmp/rustup-init || die "rust: rustup-init download failed (set RUSTUP_UPDATE_ROOT to a reachable mirror, e.g. https://rsproxy.cn/rustup)"
    chmod +x /tmp/rustup-init
    /tmp/rustup-init -y --no-modify-path --profile minimal --default-toolchain 1.100.0 \
      || die "rust: rustup-init failed"
  else
    log "rust: rustup already present"
  fi

  # rust-toolchain.toml pins channel 1.100.0 + rustfmt/clippy + msvc/wasm32
  # targets = the 7 recorded pieces. rustup install is natively idempotent:
  # already-installed components are a fast no-op.
  log "rust: ensuring toolchain 1.100.0 + components (rust-toolchain.toml)"
  rustup toolchain install 1.100.0 --profile minimal \
      --component rustfmt --component clippy \
      --target x86_64-pc-windows-msvc --target wasm32-unknown-unknown \
    || die "rust: toolchain install failed (network? set RUSTUP_DIST_SERVER to a mirror, e.g. https://rsproxy.cn)"
  # Pin the default too: steps like `cargo xwin cache xwin` run outside the
  # c-chat dir, where rust-toolchain.toml cannot govern toolchain selection.
  rustup default 1.100.0 >/dev/null 2>&1 || true

  if [ -n "${CCHAT_CARGO_INDEX_MIRROR:-}" ]; then
    # Availability-only mirror (same crate content, verified by Cargo.lock
    # checksums). Written idempotently; an existing hand-written config is
    # left alone unless it already came from this script.
    if [ -f "$HOME/.cargo/config.toml" ] && ! grep -q "written by setup_build_env.sh" "$HOME/.cargo/config.toml"; then
      log "rust: $HOME/.cargo/config.toml exists and was not written by this script — leaving it untouched"
    else
      log "rust: configuring crates.io mirror $CCHAT_CARGO_INDEX_MIRROR"
      cat > "$HOME/.cargo/config.toml" <<EOF
# written by setup_build_env.sh (CCHAT_CARGO_INDEX_MIRROR=$CCHAT_CARGO_INDEX_MIRROR)
[source.crates-io]
replace-with = 'cchat-mirror'

[source.cchat-mirror]
registry = "$CCHAT_CARGO_INDEX_MIRROR"

[net]
git-fetch-with-cli = true
EOF
    fi
  fi

  # rust-lld lives inside the toolchain's rustlib dir; rustup does not shim
  # it, so E04 would otherwise fail despite the toolchain being complete.
  TC="$RUSTUP_HOME/toolchains/1.100.0-x86_64-unknown-linux-gnu"
  if [ -x "$TC/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld" ] \
     && [ ! -e "$HOME/.cargo/bin/rust-lld" ]; then
    ln -s "$TC/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld" "$HOME/.cargo/bin/rust-lld"
    log "rust: linked rust-lld into ~/.cargo/bin (rustup ships no shim for it)"
  fi

  log "rust: rustc  $(rustc -V 2>&1)"
  log "rust: cargo  $(cargo -V 2>&1)"
  log "rust: lld    $(rust-lld --version 2>&1 | head -1)"
  echo "[setup] STEP1_RUST_DONE"
}

# ---------------------------------------------------------------- 2. xwin ----
step_xwin() {
  local V
  if command -v cargo-xwin >/dev/null 2>&1; then
    V="$(cargo-xwin --version 2>/dev/null | awk '{print $2}')"
    if [ "$V" = "0.23.1" ]; then
      log "xwin: cargo-xwin 0.23.1 already installed"
      echo "[setup] STEP2_XWIN_DONE"
      return 0
    fi
    log "xwin: cargo-xwin $V != pinned 0.23.1 — reinstalling the pinned version"
  else
    log "xwin: installing cargo-xwin 0.23.1 --locked"
  fi
  cargo install cargo-xwin --version 0.23.1 --locked \
    || die "xwin: cargo install failed (network? set CCHAT_CARGO_INDEX_MIRROR to a mirror, e.g. sparse+https://rsproxy.cn/index/)"
  V="$(cargo-xwin --version 2>/dev/null | awk '{print $2}')"
  [ "$V" = "0.23.1" ] || die "xwin: installed version is $V, expected 0.23.1"
  log "xwin: cargo-xwin $V"
  echo "[setup] STEP2_XWIN_DONE"
}

# ---------------------------------------------------------------- 3. llvm ----
step_llvm() {
  local S="$LLVM_ROOT/llvm-sysroot" D="$LLVM_ROOT/debs"
  mkdir -p "$S" "$D"
  # Exact Debian trixie filenames from the A1/A2 record (REPRO_AUDIT.md §8):
  # clang-cl/llvm-lib 19.1.7 (deb 19.1.7-22+b1); libxml2-16 is clang-19's
  # runtime soname dependency.
  local PKGS=(
    "clang-19_19.1.7-22+b1_amd64.deb|pool/main/l/llvm-toolchain-19"
    "libclang-cpp19_19.1.7-22+b1_amd64.deb|pool/main/l/llvm-toolchain-19"
    "libllvm19_19.1.7-22+b1_amd64.deb|pool/main/l/llvm-toolchain-19"
    "libclang-common-19-dev_19.1.7-22+b1_amd64.deb|pool/main/l/llvm-toolchain-19"
    "llvm-19_19.1.7-22+b1_amd64.deb|pool/main/l/llvm-toolchain-19"
    "libxml2-16_2.15.4+dfsg-1+b1_amd64.deb|pool/main/libx/libxml2"
  )
  local d f p u
  for d in "${PKGS[@]}"; do
    f="${d%%|*}"; p="${d##*|}"
    if [ ! -s "$D/$f" ]; then
      log "llvm: fetch $f"
      curl -sSfL --retry 3 -o "$D/$f.part" "$DEB_MIRROR/$p/$f" && mv "$D/$f.part" "$D/$f" \
        || { rm -f "$D/$f.part"; die "llvm: deb fetch failed: $DEB_MIRROR/$p/$f (set CCHAT_DEB_MIRROR to a reachable Debian mirror, e.g. https://mirrors.ustc.edu.cn/debian)"; }
    else
      log "llvm: have $f"
    fi
  done
  for f in "$D"/*.deb; do
    d="$(basename "$f")"
    if [ ! -e "$S/.unpacked-$d" ]; then
      dpkg -x "$f" "$S" && touch "$S/.unpacked-$d" \
        || { rm -f "$S/.unpacked-$d"; die "llvm: dpkg -x failed on $d"; }
    fi
  done
  # clang-cl must not just exist but RUN — its libs (libllvm, libxml2) come
  # from the same sysroot, so this also proves the runtime deps are in place.
  if ! LD_LIBRARY_PATH="$S/usr/lib/llvm-19/lib:$S/usr/lib/x86_64-linux-gnu" \
       "$S/usr/lib/llvm-19/bin/clang-cl" --version >/dev/null 2>&1; then
    die "llvm: clang-cl in the sysroot does not run (missing soname?)"
  fi
  log "llvm: clang-cl $(LD_LIBRARY_PATH="$S/usr/lib/llvm-19/lib:$S/usr/lib/x86_64-linux-gnu" "$S/usr/lib/llvm-19/bin/clang-cl" --version | head -1)"
  [ -x "$S/usr/lib/llvm-19/bin/llvm-lib" ] && log "llvm: llvm-lib present ($S/usr/lib/llvm-19/bin/llvm-lib)" || die "llvm: llvm-lib missing from the sysroot"
  echo "[setup] STEP3_LLVM_DONE"
}

# ---------------------------------------------------------------- 4. node ----
step_node() {
  local WANT V
  WANT="$(cat "$ROOT/.nvmrc" 2>/dev/null | tr -d '[:space:]')"
  [ -n "$WANT" ] || die "node: $ROOT/.nvmrc missing — not a c-chat checkout?"
  if ! command -v node >/dev/null 2>&1; then
    die "node: not on PATH — install $WANT (e.g. 'nvm install $WANT'); this script does not manage node itself"
  fi
  V="$(node -v | sed 's/^v//')"
  if [ "$V" != "$WANT" ]; then
    die "node: version $V != pinned $WANT (.nvmrc) — 'nvm install $WANT' and retry"
  fi
  command -v npm >/dev/null 2>&1 || die "node: npm not on PATH"
  log "node: node v$V / npm $(npm -v) (matches .nvmrc)"
  echo "[setup] STEP4_NODE_DONE"
}

# ---------------------------------------------------------------- 5. sdk -----
step_sdk() {
  # Presence check first: a populated cache is the idempotent fast path (the
  # second run must skip, not re-download ~2GB). libucrt.lib is the file the
  # link recipe actually consumes, so it is the right witness.
  local hit
  for hit in "${CARGO_XWIN_DIR:-}" "$HOME/.cache/cargo-xwin"; do
    [ -n "$hit" ] && [ -d "$hit" ] || continue
    if [ -n "$(find "$hit" -type f -name libucrt.lib -path '*x86_64*' 2>/dev/null | head -1)" ]; then
      log "sdk: cache already populated ($hit) — skipping prewarm"
      echo "[setup] STEP5_SDK_DONE"
      return 0
    fi
  done
  log "sdk: prewarming Windows SDK (cargo xwin cache xwin — ~2GB, one-time)"
  : "${CARGO_XWIN_ACCEPT_LICENSE:=1}"
  export CARGO_XWIN_ACCEPT_LICENSE
  cargo xwin cache xwin || die "sdk: cargo xwin cache xwin failed (network?)"
  echo "[setup] STEP5_SDK_DONE"
}

# ------------------------------------------------------------ 6. preflight ---
step_preflight() {
  log "preflight: scripts/build_windows.sh --preflight (E01-E07)"
  bash "$ROOT/scripts/build_windows.sh" --preflight || die "preflight: E01-E07 gate failed (see output above)"
  echo "[setup] STEP6_PREFLIGHT_DONE"
}

step_rust || exit $?
step_xwin || exit $?
step_llvm || exit $?
step_node || exit $?
step_sdk  || exit $?
step_preflight || exit $?
log "environment ready — pinned toolchain verified, E01-E07 all pass"
exit 0
