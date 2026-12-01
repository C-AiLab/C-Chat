#!/usr/bin/env bash
# build_windows.sh — official Windows x64 cross-compile recipe, in-repo and
# self-contained (closes REPRO_AUDIT.md N7). Clone the repo, install the
# prerequisites below, run this script: that is the entire recipe. Nothing
# is mutated in the worktree — reruns are idempotent and `git status` stays
# clean.
#
# Distilled from the v0.9.0 build, whose recipe previously lived ONLY in
# sandbox scripts outside the repo (xwin_round.sh / xwin-round5.sh, never
# shipped; see REPRO_AUDIT.md §2). All of that knowledge now lives here:
#
#  Prerequisites (installed by you, or in one shot by scripts/setup_build_env.sh
#  — the idempotent environment installer distilled from the recorded A1/A2
#  rebuild recipe; it ends by running this script's --preflight):
#   1. rustup `stable` + `rustup target add x86_64-pc-windows-msvc`
#   2. cargo-xwin: `cargo install cargo-xwin` — on the first cross build it
#      downloads the Windows SDK into ~/.cache/cargo-xwin
#   3. clang-cl AND llvm-lib — Debian 13 ships both in the llvm-19 toolchain
#      packages (clang-19, libclang-cpp19, libllvm19, libclang-common-19-dev,
#      llvm-19; llvm-19 provides the llvm-lib that cc-rs drives on the msvc
#      target). If not on PATH, this script auto-detects the sysroot layout
#      created by setup_build_env.sh ($CCHAT_LLVM_ROOT or
#      ~/.cchat-build-env/llvm-sysroot) and puts it on PATH itself.
#   4. rust-lld (ships inside the rustup toolchain; setup_build_env.sh
#      symlinks it into ~/.cargo/bin because rustup does not shim it)
#   5. Node.js + npm — only needed when dist/ is absent (fresh clone)
#   Registry note: crates.io is the canonical source. The v0.9.0 build ran
#   behind the rsproxy.cn sparse mirror (GitHub unreachable from that
#   sandbox; see REPRO_AUDIT.md §2 step 2) — same content, availability
#   workaround, not part of the recipe itself.
#
#  Final-link pitfall (CRT-static, the reason this recipe exists):
#   rustc's crt-static series passes /NODEFAULTLIB:libucrt while cargo-xwin
#   adds -nodefaultlib:ucrt — both UCRT defaultlibs die, and the link fails
#   with undefined wcslen / fmod / abort. The fix is an EXPLICIT file input
#   of the static UCRT:
#       -C target-feature=+crt-static
#       -C link-arg=<xwin>/sdk/lib/ucrt/x86_64/libucrt.lib
#   Explicit inputs bypass /nodefaultlib, so the symbols resolve. In the
#   v0.9.0 build (2026-11-13) this was done by temporarily editing
#   src-tauri/.cargo/config.toml and reverting before commit — knowledge
#   that lived only outside the repo. This script injects it via an
#   environment variable instead: zero files touched, nothing to revert.
#
# OVERRIDE SEMANTICS — keep in sync with src-tauri/.cargo/config.toml:
#   Setting CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS makes cargo use it
#   INSTEAD OF (not in addition to) the [target.x86_64-pc-windows-msvc]
#   rustflags in src-tauri/.cargo/config.toml. That is why RECIPE_RUSTFLAGS
#   below carries `-C target-feature=+crt-static` itself. If the config.toml
#   target rustflags ever change, they MUST be mirrored into RECIPE_RUSTFLAGS
#   or the two build paths will silently diverge — and vice versa: config.toml
#   must never carry the libucrt link-arg, because its path is machine-local.
#   config.toml carries a back-pointer to this script (and so does this
#   header). Change one, change both.
#
# Exit codes:
#   0  success — main.exe path + sha256 printed
#   1  RECIPE_FAULT  the recipe itself broke (probe bug, unreadable libucrt,
#                    explicit override pointing at junk, output missing)
#   2  ENV_MISSING   a prerequisite is absent — every check has its own
#                    E-number and a readable, actionable reason
#   3  BUILD_FAILED  a build step ran and failed (npm ci / vite / cargo);
#                    the underlying exit code is reported
#
# Environment knobs:
#   CCHAT_LIBUCRT / REPRO_LIBUCRT  explicit path to libucrt.lib (skips the
#                                  cache probe; invalid path = RECIPE_FAULT)
#   CARGO_XWIN_DIR                 extra cache root to probe (default
#                                  ~/.cache/cargo-xwin)
#   CCHAT_LLVM_ROOT                llvm-19 sysroot root (default
#                                  ~/.cchat-build-env; bin dir auto-detected)
#
#  Related entry points (A3):
#   scripts/setup_build_env.sh   install/verify the pinned toolchain, then
#                                gate on `build_windows.sh --preflight`
#   scripts/repro_build.sh       clean build + hash/versions announcement
#   scripts/repro_verify.sh      rebuild + compare against a reference exe
#
# Pinned versions (REPRO_AUDIT.md "钉死清单" — keep in sync when bumping):
#   rustc/cargo 1.100.0        (rust-toolchain.toml, channel-pinned)
#   cargo-xwin   0.23.1        (cargo install cargo-xwin --version 0.23.1 --locked;
#                               NEVER install "latest" — bump
#                               RECIPE_XWIN_VERSION below and record in
#                               REPRO_AUDIT.md, then rerun repro_diff --mode win)
#   Windows SDK 10.0.26100     (pulled by cargo-xwin 0.23.1 from the VS 17
#                               channel manifest; cached under
#                              ~/.cache/cargo-xwin/xwin/sdk)
#   clang-cl     19.1.7 (deb 19.1.7-22+b1, Debian trixie)
# Mirrors: this script hardcodes NO mirror. If the default registries are
# unreachable, export RUSTUP_DIST_SERVER / a crates-io replacement yourself
# (e.g. rsproxy.cn) — see the Registry note above. A network failure during
# the build reports as BUILD_FAILED(B03) with the underlying URL — that is a
# network/mirror problem, NOT a missing toolchain.

set -u

ROOT="$(cd "$(dirname "$0")/.." && pwd)"

die_env()    { echo "ENV_MISSING($1): $2" >&2; exit 2; }
die_recipe() { echo "RECIPE_FAULT($1): $2" >&2; exit 1; }
die_build()  { echo "BUILD_FAILED($1): $2" >&2; exit 3; }

# --- locate the static UCRT import lib ---------------------------------------
# Explicit override first (CCHAT_LIBUCRT wins over REPRO_LIBUCRT), then the
# standard cargo-xwin caches. A probe that finds NOTHING is an environment
# gap (the SDK has not been fetched yet — E05). A probe that finds something
# unusable, or an explicit override that is junk, is a RECIPE_FAULT (R01/R02)
# — the distinction matters when triaging a first run. Defined before the
# --self-check / --preflight branches so they can call it too.
find_libucrt() {
  local ov="${CCHAT_LIBUCRT:-${REPRO_LIBUCRT:-}}"
  if [ -n "$ov" ]; then
    if [ -f "$ov" ] && [ -r "$ov" ]; then printf '%s' "$ov"; return 0; fi
    die_recipe R01 "explicit libucrt override is not a readable regular file: $ov — unset CCHAT_LIBUCRT/REPRO_LIBUCRT or fix the path"
  fi
  local cache hit
  for cache in "${CARGO_XWIN_DIR:-}" "$HOME/.cache/cargo-xwin"; do
    [ -n "$cache" ] && [ -d "$cache" ] || continue
    hit="$(find "$cache" -type f -name libucrt.lib -path '*x86_64*' 2>/dev/null | head -1)"
    if [ -n "$hit" ]; then
      [ -r "$hit" ] || die_recipe R02 "found libucrt.lib but it is not readable: $hit"
      printf '%s' "$hit"
      return 0
    fi
  done
  return 1
}

# --- PATH bootstrap: standard install locations -------------------------------
# rustup shims live in ~/.cargo/bin; the llvm-19 sysroot laid down by
# scripts/setup_build_env.sh carries clang-cl/llvm-lib plus their runtime
# libs. Auto-detecting both keeps "clone → setup_build_env.sh → build_windows.sh"
# working with zero manual PATH surgery (and keeps the E-numbers honest:
# they still fire when neither location exists).
if [ -d "$HOME/.cargo/bin" ] && ! command -v cargo >/dev/null 2>&1; then
  case ":$PATH:" in *":$HOME/.cargo/bin:"*) ;; *) export PATH="$HOME/.cargo/bin:$PATH" ;; esac
fi
CCHAT_LLVM_SYSROOT="${CCHAT_LLVM_ROOT:-$HOME/.cchat-build-env}/llvm-sysroot"
if ! command -v clang-cl >/dev/null 2>&1 \
   && [ -x "$CCHAT_LLVM_SYSROOT/usr/lib/llvm-19/bin/clang-cl" ]; then
  export PATH="$CCHAT_LLVM_SYSROOT/usr/lib/llvm-19/bin:$PATH"
  export LD_LIBRARY_PATH="$CCHAT_LLVM_SYSROOT/usr/lib/llvm-19/lib:$CCHAT_LLVM_SYSROOT/usr/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
fi

# --- --self-check: verify an already-built exe against the recipe contract --
# Usage: scripts/build_windows.sh --self-check [path/to/main.exe]
# Checks size band + PE32+ x64 GUI header + prints the official-hash compare
# line. A hash DIFFERENCE from the official v0.9.0 exe is EXPECTED (toolchain
# drift; the official build also predates path remapping — N8); size/PE-header
# anomalies are the ones that indicate a recipe error.
if [ "${1:-}" = "--self-check" ]; then
  EXE="${2:-$ROOT/src-tauri/target/x86_64-pc-windows-msvc/release/main.exe}"
  [ -f "$EXE" ] || die_recipe R04 "--self-check: exe not found at $EXE (pass a path, or run a build first)"
  OFFICIAL_SHA=6fb9ea8f2fb7351af093a13425735898bef0775d7f44216c2c017d6912eb42c1
  rc=0
  SIZE=$(wc -c <"$EXE" | tr -d ' ')
  SHA=$(sha256sum "$EXE" | cut -d' ' -f1)
  TYPE=$(file -b "$EXE" 2>/dev/null || echo "file(1) unavailable")
  echo "== self-check: $EXE"
  echo "  size:    $SIZE bytes"
  if [ "$SIZE" -ge 20000000 ] && [ "$SIZE" -le 35000000 ]; then
    echo "  size within the official 20-35MB band (official v0.9.0: 27.7MiB) — OK"
  else
    echo "  SIZE OUT OF THE 20-35MB BAND — this is a recipe-level problem, not an environment difference"; rc=1
  fi
  echo "  PE:      $TYPE"
  case "$TYPE" in
    PE32+\ executable*x86-64*) echo "  PE32+ x64 — OK" ;;
    *) echo "  UNEXPECTED PE FORMAT — recipe-level problem"; rc=1 ;;
  esac
  echo "  sha256:  $SHA"
  echo "  official v0.9.0: $OFFICIAL_SHA"
  if [ "$SHA" = "$OFFICIAL_SHA" ]; then
    echo "  byte-identical to the official v0.9.0 exe — unexpected but welcome"
  else
    echo "  differs from official v0.9.0 — EXPECTED (toolchain drift; the official build predates path remapping, N8)."
    echo "  A hash difference is not a recipe error; size/PE-header anomalies are."
  fi
  exit $rc
fi

# --- --preflight: run ONLY the E01-E07 environment checks ---------------------
# Used by scripts/setup_build_env.sh as its final gate, and by humans who
# want a fast "is this machine ready" answer. Exit 0 = all seven pass.
# E06/E07 are checked unconditionally here (a clean reproducible build always
# rebuilds dist/, so node/npm are hard prerequisites); the main path checks
# them only when dist/ is missing. Keep the two paths' messages in sync.
if [ "${1:-}" = "--preflight" ]; then
  echo "== build_windows.sh --preflight (E01-E07)"
  command -v cargo      >/dev/null 2>&1 || { echo "ENV_MISSING(E01): cargo not on PATH — install rustup stable (https://rustup.rs), or run scripts/setup_build_env.sh" >&2; exit 2; }
  command -v cargo-xwin >/dev/null 2>&1 || { echo "ENV_MISSING(E02): cargo-xwin not on PATH — run 'cargo install cargo-xwin --version 0.23.1 --locked' first (NEVER latest; see the pinned-versions header)" >&2; exit 2; }
  command -v clang-cl   >/dev/null 2>&1 || { echo "ENV_MISSING(E03): clang-cl not on PATH — on Debian 13 install the llvm-19 toolchain packages, or run scripts/setup_build_env.sh" >&2; exit 2; }
  command -v rust-lld   >/dev/null 2>&1 || { echo "ENV_MISSING(E04): rust-lld not on PATH — it ships inside the rustup toolchain (setup_build_env.sh symlinks it into ~/.cargo/bin)" >&2; exit 2; }
  command -v node       >/dev/null 2>&1 || { echo "ENV_MISSING(E06): node not on PATH — a clean reproducible build always rebuilds dist/ (frontend); install Node $(cat "$ROOT/.nvmrc" 2>/dev/null || echo 24.x)" >&2; exit 2; }
  command -v npm        >/dev/null 2>&1 || { echo "ENV_MISSING(E07): npm not on PATH — needed to rebuild dist/ (frontend)" >&2; exit 2; }
  LIBUCRT="$(find_libucrt)" || { echo "ENV_MISSING(E05): xwin SDK cache not populated (no libucrt.lib under CARGO_XWIN_DIR or ~/.cache/cargo-xwin) — run 'cargo xwin cache xwin' once, or scripts/setup_build_env.sh" >&2; exit 2; }
  echo "  E01-E07: all pass"
  echo "  cargo $(cargo --version 2>/dev/null || echo ?)"
  echo "  cargo-xwin $(cargo-xwin --version 2>/dev/null || echo ?)"
  echo "  clang-cl $(clang-cl --version 2>/dev/null | head -1 || echo ?)"
  echo "  rust-lld $(rust-lld --version 2>&1 | head -1 || echo ?)"
  echo "  node $(node -v 2>/dev/null || echo ?) / npm $(npm -v 2>/dev/null || echo ?)"
  echo "  libucrt.lib: $LIBUCRT"
  echo "== preflight OK"
  exit 0
fi
# --- preflight: one E-number per toolchain check -----------------------------
command -v cargo      >/dev/null 2>&1 || die_env E01 "cargo not on PATH — install rustup stable (https://rustup.rs) or run scripts/setup_build_env.sh, and retry"
command -v cargo-xwin >/dev/null 2>&1 || die_env E02 "cargo-xwin not on PATH — run 'cargo install cargo-xwin --version 0.23.1 --locked' first (NEVER latest; see the pinned-versions header)"
command -v clang-cl   >/dev/null 2>&1 || die_env E03 "clang-cl not on PATH — on Debian 13 install the llvm-19 toolchain packages (clang-cl + llvm-lib, both required by the msvc target), or run scripts/setup_build_env.sh"
command -v rust-lld   >/dev/null 2>&1 || die_env E04 "rust-lld not on PATH — it ships inside the rustup toolchain (rustup component add llvm-tools-preview if it was stripped); scripts/setup_build_env.sh symlinks it into ~/.cargo/bin"

# Pinned-version notice (cargo-xwin decides which Windows SDK gets pulled —
# 0.23.1 brings SDK 10.0.26100). A mismatch is a WARNING, not a hard fail:
# bumping requires rerunning scripts/repro_diff.sh --mode win and recording
# in REPRO_AUDIT.md before release artifacts may be built.
RECIPE_XWIN_VERSION=0.23.1
XWIN_ACTUAL="$(cargo-xwin --version 2>/dev/null | awk '{print $2}')"
if [ "$XWIN_ACTUAL" != "$RECIPE_XWIN_VERSION" ]; then
  echo "  WARNING: cargo-xwin $XWIN_ACTUAL != pinned $RECIPE_XWIN_VERSION — the Windows SDK/CRT and link inputs may differ from the recorded recipe (REPRO_AUDIT.md 钉死清单). Bump or reinstall before release builds."
fi

echo "== build_windows.sh (in-repo official recipe; REPRO_AUDIT.md N7)"
echo "  cargo $(cargo --version 2>/dev/null || echo ?)"
echo "  cargo-xwin $(cargo-xwin --version 2>/dev/null || echo ?)"
echo "  clang-cl $(clang-cl --version 2>/dev/null | head -1 || echo ?)"
echo "  rust-lld $(rust-lld --version 2>&1 | head -1 || echo ?)"

# --- locate the static UCRT import lib (find_libucrt defined near the top) ---
LIBUCRT="$(find_libucrt)" || die_env E05 "xwin SDK cache not populated (no libucrt.lib under CARGO_XWIN_DIR or ~/.cache/cargo-xwin) — run any 'cargo xwin build' once to download the Windows SDK, or set CCHAT_LIBUCRT=/path/to/libucrt.lib"
echo "  libucrt.lib: $LIBUCRT"

# --- canonical build environment (mirrors scripts/repro_diff.sh) ------------
export CC_x86_64_pc_windows_msvc=clang-cl
export CXX_x86_64_pc_windows_msvc=clang-cl
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=rust-lld
unset RUSTFLAGS                    # no ambient contamination of the recipe
unset TAURI_DEBUG                  # flips vite minify/sourcemap (N9)
export CARGO_INCREMENTAL=0         # pin the release default (N10)
if SDE="$(git -C "$ROOT" log -1 --pretty=%ct 2>/dev/null)" && [ -n "$SDE" ]; then
  export SOURCE_DATE_EPOCH="$SDE"  # N11: rust-lld pins the PE TimeDateStamp to
                                   # this value, so the published hash binds to
                                   # the HEAD COMMIT TIME. Never amend a commit
                                   # a release tag points at — that mints a new
                                   # epoch and a different hash (binding rules:
                                   # docs/REPRODUCIBLE_BUILD.md §3). Same read
                                   # as repro_build.sh / repro_diff.sh — all
                                   # three entry points agree by construction.
fi

# Final-link recipe — see the OVERRIDE SEMANTICS header block before editing.
#
# Path canonicalization (REPRO_AUDIT.md N8): the artifact otherwise embeds
# machine-local absolute paths through file!()-expanded panic strings —
# measured on the 2026-11-20 baseline build: 982 hits under CARGO_HOME
# (dependency sources, wasmtime/iroh/h2/...) and 4 hits under the target dir
# (cranelift-codegen build-script-generated code). Remapping all three
# prefixes to fixed virtual roots makes the exe path-independent, which is
# what lets repro_diff.sh compare two builds from two different output
# directories.
# ORDER IS LOAD-BEARING (verified empirically 2026-11-20): rustc matches
# --remap-path-prefix entries tail-first — the LAST matching prefix wins, so
# prefixes go shortest-first with the LONGEST (the target dir) LAST.
# UNIFICATION (A3): the default target dir maps to the SAME virtual root
# /cchat/tgt that repro_diff.sh maps its isolated target/repro-N dirs to.
# Without this the two entry points would embed different virtual paths
# (/cchat/tgt/... vs /cchat/src-tauri/target/...) and produce different
# hashes for identical inputs — repro_diff would verify a variant, not THE
# artifact. Keep in sync with scripts/repro_diff.sh run_win() (that one
# remaps its repro-N dir instead of the default target dir; same virtual
# root). A CARGO_TARGET_DIR outside the workspace is not covered by recipe
# v1 (warned below).
REMAP_FLAGS="--remap-path-prefix=$ROOT=/cchat --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=$ROOT/src-tauri/target=/cchat/tgt"
if [ -n "${CARGO_TARGET_DIR:-}" ]; then
  case "$CARGO_TARGET_DIR" in
    "$ROOT"|"$ROOT"/*) ;;
    *) echo "  WARNING: CARGO_TARGET_DIR=$CARGO_TARGET_DIR is outside the workspace — its paths are NOT remapped; the artifact will not match recipe v1. Unset it for official builds." ;;
  esac
fi
RECIPE_RUSTFLAGS="-C target-feature=+crt-static -C link-arg=$LIBUCRT $REMAP_FLAGS"
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="$RECIPE_RUSTFLAGS"

# --- frontend: dist/ must exist before tauri context codegen ----------------
if [ ! -f "$ROOT/dist/index.html" ]; then
  command -v node >/dev/null 2>&1 || die_env E06 "node not on PATH — needed to build dist/ (frontend) before the cross link"
  command -v npm  >/dev/null 2>&1 || die_env E07 "npm not on PATH — needed to build dist/ (frontend) before the cross link"
  echo "== dist/ missing — npm ci (locked) + npm run build"
  (cd "$ROOT" && npm ci --no-audit --no-fund >/dev/null) || die_build B01 "npm ci failed (lockfile/package-manager mismatch? see output above)"
  # npm ≥11 gates esbuild's postinstall behind allowScripts; make sure the
  # native binary exists (idempotent no-op when npm already ran it — fresh
  # environments otherwise die in B02 with a confusing esbuild error)
  (cd "$ROOT" && node node_modules/esbuild/install.js >/dev/null 2>&1 || true)
  (cd "$ROOT" && npm run build >/dev/null)            || die_build B02 "npm run build failed (vite; see output above)"
fi

# --- cross build --------------------------------------------------------------
echo "== cargo xwin build --release --locked --target x86_64-pc-windows-msvc"
(cd "$ROOT/src-tauri" && cargo xwin build --release --locked --target x86_64-pc-windows-msvc)
rc=$?
if [ $rc -ne 0 ]; then
  echo "BUILD_FAILED(B03): cargo xwin build exited $rc (see output above)" >&2
  echo "  note: if the error is a download/network failure (registry, SDK fetch)," >&2
  echo "  that is a network/mirror issue — set RUSTUP_DIST_SERVER / a crates mirror," >&2
  echo "  not a missing toolchain (E01-E07 preflight already passed)." >&2
  exit 3
fi

EXE="$ROOT/src-tauri/target/x86_64-pc-windows-msvc/release/main.exe"
[ -f "$EXE" ] || die_recipe R03 "build reported success but $EXE is missing — output-location drift, file a bug with the full log"
# Canonicalize rust-lld's random stub-CodeView GUID (N12-family randomness;
# see scripts/canon_pe_guid.py for the record). Runs on every build so the
# recipe's output is deterministic; the tool is a no-op on non-lld links.
python3 "$ROOT/scripts/canon_pe_guid.py" "$EXE" || die_recipe R05 "canon_pe_guid.py failed on $EXE — malformed PE or unreadable output; see its message above"
echo "== OK: $EXE"
echo "  sha256 $(sha256sum "$EXE" | cut -d' ' -f1)  ($(wc -c <"$EXE" | tr -d ' ') bytes)"
exit 0
