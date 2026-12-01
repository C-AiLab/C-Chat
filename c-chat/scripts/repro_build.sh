#!/usr/bin/env bash
# repro_build.sh — ONE command to a reproducible Windows build (A3).
#
#   scripts/repro_build.sh [--resume]
#
# Chain: verify the pinned environment (scripts/setup_build_env.sh, fast
# when already installed) → CLEAN build (wipes src-tauri/target and dist so
# the artifact provably comes from a full rebuild, not stale state) → the
# official recipe (scripts/build_windows.sh: preflight, remaps, final link,
# canon_pe_guid.py post-patch) → announce SHA-256 + every toolchain version
# + the recipe version.
#
# The LAST stdout line is machine-readable for CI / third-party verifiers:
#   REPRO_BUILD_JSON={"recipe":"v1","sha256":"…","size_bytes":…,…}
#
# RECIPE_VERSION — the published build contract (README / docs/REPRODUCIBLE_
# BUILD.md). Bump it whenever ANY build input changes (toolchain pin, flags,
# remap list, canon constant, Cargo.lock/package-lock); a hash is only
# comparable within the same recipe version + the same source commit.
RECIPE_VERSION="v1"

# SOURCE_DATE_EPOCH policy: the PE timestamp must be pinned or the artifact
# is a moving target. Default = the CURRENT git commit's time (HEAD of a
# clean checkout is the reproducibility unit). If the caller already
# exported SOURCE_DATE_EPOCH it wins — that is the documented escape hatch
# for source-tarball builds (no .git) and for pre-commit verification — but
# it is announced loudly so nobody rebuilds against the wrong epoch by
# accident.

set -u
ROOT="$(cd "$(dirname "$0")/.." && pwd)"     # c-chat/
EXE="$ROOT/src-tauri/target/x86_64-pc-windows-msvc/release/main.exe"

die() { echo "repro_build: FAIL: $*" >&2; exit 2; }

RESUME=0
while [ $# -gt 0 ]; do
  case "$1" in
    --resume) RESUME=1; shift ;;
    -h|--help) sed -n '2,32p' "$0"; exit 0 ;;
    *) echo "repro_build: unknown arg $1 (only --resume)" >&2; exit 2 ;;
  esac
done

# Standard install locations on PATH (setup_build_env.sh installs there;
# build_windows.sh repeats this bootstrap itself, this is for OUR version
# collection below).
case ":$PATH:" in *":$HOME/.cargo/bin:"*) ;; *) export PATH="$HOME/.cargo/bin:$PATH" ;; esac
LLVM_SYSROOT="${CCHAT_LLVM_ROOT:-$HOME/.cchat-build-env}/llvm-sysroot"
if [ -x "$LLVM_SYSROOT/usr/lib/llvm-19/bin/clang-cl" ] && ! command -v clang-cl >/dev/null 2>&1; then
  export PATH="$LLVM_SYSROOT/usr/lib/llvm-19/bin:$PATH"
  export LD_LIBRARY_PATH="$LLVM_SYSROOT/usr/lib/llvm-19/lib:$LLVM_SYSROOT/usr/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
fi

echo "== repro_build (recipe $RECIPE_VERSION)$( [ "$RESUME" = 1 ] && echo ' — RESUME' )"

# --- 1. environment ----------------------------------------------------------
bash "$ROOT/scripts/setup_build_env.sh" || die "environment not ready (setup_build_env.sh failed)"

# --- 2. clean ----------------------------------------------------------------
if [ "$RESUME" = 0 ]; then
  echo "== clean: wiping src-tauri/target and dist (full rebuild)"
  rm -rf "$ROOT/src-tauri/target" "$ROOT/dist"
else
  # Resume keeps partial state so an interrupted build continues from where
  # cargo's fingerprints left off. Cargo reuses only byte-identical prior
  # outputs, so the final artifact equals the from-scratch one; use the
  # default clean path for the artifact you intend to publish.
  echo "== resume: keeping existing target/dist state"
fi

# --- 3. SOURCE_DATE_EPOCH ----------------------------------------------------
if [ -n "${SOURCE_DATE_EPOCH:-}" ]; then
  echo "== SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH (pre-set by caller, taking it as-is — see the header policy)"
else
  SDE="$(git -C "$ROOT" log -1 --pretty=%ct 2>/dev/null)" \
    || die "SOURCE_DATE_EPOCH: no git history and none exported — build from a git checkout, or export SOURCE_DATE_EPOCH=<epoch> (docs/REPRODUCIBLE_BUILD.md)"
  [ -n "$SDE" ] || die "SOURCE_DATE_EPOCH: git produced no commit time"
  export SOURCE_DATE_EPOCH="$SDE"
  echo "== SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH (git HEAD commit time)"
fi

# --- 4. the official recipe ---------------------------------------------------
bash "$ROOT/scripts/build_windows.sh"
rc=$?
if [ $rc -ne 0 ]; then
  echo "repro_build: build_windows.sh exited $rc — re-run with --resume to continue, or fix the reported issue" >&2
  exit $rc
fi
[ -f "$EXE" ] || die "build reported success but $EXE is missing"

# --- 5. announce --------------------------------------------------------------
SHA="$(sha256sum "$EXE" | cut -d' ' -f1)"
SIZE="$(wc -c <"$EXE" | tr -d ' ')"
GIT_HEAD="$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || echo no-git)"
DIRTY="$(git -C "$ROOT" status --porcelain 2>/dev/null | wc -l | tr -d ' ')"
RUSTC_V="$(rustc -V 2>/dev/null || echo ?)"
CARGO_V="$(cargo -V 2>/dev/null || echo ?)"
XWIN_V="$(cargo-xwin --version 2>/dev/null || echo ?)"
CLANG_V="$(clang-cl --version 2>/dev/null | head -1 || echo ?)"
LLD_V="$(rust-lld --version 2>&1 | head -1 || echo ?)"
NODE_V="$(node -v 2>/dev/null || echo ?)"
NPM_V="$(npm -v 2>/dev/null || echo ?)"
# SDK version: the cargo-xwin cache layout is unversioned (…/sdk/lib/ucrt/…),
# but the xwin/DONE manifest records the exact MSI names (Win11SDK_10.0.26100_…).
# Fallback: a 10.0.* dir under sdk/; then "?" rather than guessing.
XWIN_CACHE="${CARGO_XWIN_DIR:-$HOME/.cache/cargo-xwin}"
SDK_V="$(grep -hoE 'SDK_10\.0\.[0-9]+' "$XWIN_CACHE/xwin/DONE" 2>/dev/null | head -1 | cut -d_ -f2)"
[ -n "$SDK_V" ] || SDK_V="$(find "$XWIN_CACHE/xwin/sdk" -maxdepth 2 -type d -name '10.0.*' 2>/dev/null | head -1 | xargs -r basename)"
[ -n "$SDK_V" ] || SDK_V="?"

echo
echo "== repro_build: artifact ready (recipe $RECIPE_VERSION)"
echo "  exe:            $EXE"
echo "  sha256:         $SHA"
echo "  size:           $SIZE bytes"
DIRTY_NOTE=""
[ "$DIRTY" != "0" ] && DIRTY_NOTE=" (WARNING: $DIRTY uncommitted file(s) — publish only from a clean tree)"
echo "  git HEAD:       $GIT_HEAD$DIRTY_NOTE"
echo "  rustc:          $RUSTC_V"
echo "  cargo:          $CARGO_V"
echo "  cargo-xwin:     $XWIN_V"
echo "  windows-sdk:    $SDK_V"
echo "  clang-cl:       $CLANG_V"
echo "  rust-lld:       $LLD_V"
echo "  node/npm:       $NODE_V / $NPM_V"
echo "  SOURCE_DATE_EPOCH: $SOURCE_DATE_EPOCH"
echo "  verify against this build: scripts/repro_verify.sh <reference.exe>"

# JSON escaping: none of these version strings contain '"' or '\'; assert
# that so a weird version string fails loudly instead of emitting broken JSON.
case "$RUSTC_V$CARGO_V$XWIN_V$CLANG_V$LLD_V$NODE_V$NPM_V" in
  *'"'*|*'\'*) die "version string contains a quote/backslash — extend the JSON escaping before shipping" ;;
esac
echo "REPRO_BUILD_JSON={\"recipe\":\"$RECIPE_VERSION\",\"result\":\"OK\",\"artifact\":\"main.exe\",\"sha256\":\"$SHA\",\"size_bytes\":$SIZE,\"source_date_epoch\":$SOURCE_DATE_EPOCH,\"git_head\":\"$GIT_HEAD\",\"git_dirty_files\":$DIRTY,\"rustc\":\"$RUSTC_V\",\"cargo\":\"$CARGO_V\",\"cargo_xwin\":\"$XWIN_V\",\"windows_sdk\":\"$SDK_V\",\"clang_cl\":\"$CLANG_V\",\"rust_lld\":\"$LLD_V\",\"node\":\"$NODE_V\",\"npm\":\"$NPM_V\"}"
exit 0
