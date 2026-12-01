#!/usr/bin/env bash
# repro_diff.sh — C-Chat same-machine double-build reproducibility check (A0/A2 tool).
#
# Runs the canonical build chain TWICE into two isolated output locations and
# compares SHA-256. On mismatch it prints an attribution report (PE-aware for
# the Windows exe) and exits non-zero. The last stdout line is always a single
# machine-readable line:  REPRO_JSON={...}
#
# Usage:
#   scripts/repro_diff.sh                  # default: --mode fe (frontend chain)
#   scripts/repro_diff.sh --mode win       # Windows x64 cross chain (official recipe)
#   scripts/repro_diff.sh --mode both
#   scripts/repro_diff.sh --json-out FILE  # also write the REPRO_JSON line to FILE
#   scripts/repro_diff.sh --keep           # keep working dirs (print path, no cleanup)
#
# Modes:
#   fe  — npm ci (from committed package-lock.json) → `npm run build` ×2 →
#         compare the whole dist/ tree (per-file + tree hash).
#   win — official cross recipe: clang-cl + rust-lld + cargo-xwin,
#         `cargo xwin build --release --locked --target x86_64-pc-windows-msvc`
#         ×2 into two isolated CARGO_TARGET_DIRs → compare main.exe.
#         Prerequisites (documented in REPRO_AUDIT.md / docs/REPRODUCIBLE_BUILD.md):
#           rustc/cargo (stable + msvc target), cargo-xwin, clang-cl, rust-lld
#           on PATH; the xwin CRT cache populated (run one `cargo xwin build`
#           first, or point REPRO_LIBUCRT at the extracted libucrt.lib).
#         The committed .cargo/config.toml only carries `+crt-static`; the
#         final-link libucrt explicit input (see scripts/xwin_round.sh history,
#         REPRO_AUDIT.md N7) is injected here via env so no file is mutated.
#
# Exit codes: 0 PASS (identical) · 1 FAIL (differ) · 2 environment/preflight error
#
# NOTE (A0 status): fe mode is exercised and green on the dev sandbox
# (2026-11-19, node v24.22.3, vite 5.4.21). win mode is implemented but NOT yet
# executed end-to-end — the cross toolchain was recycled with the sandbox
# persistent zone. Honest status is tracked in REPRO_AUDIT.md.

set -u

MODE="fe"
JSON_OUT=""
KEEP=0
while [ $# -gt 0 ]; do
  case "$1" in
    --mode) MODE="$2"; shift 2 ;;
    --json-out) JSON_OUT="$2"; shift 2 ;;
    --keep) KEEP=1; shift ;;
    -h|--help) sed -n '2,40p' "$0"; exit 0 ;;
    *) echo "repro_diff: unknown arg $1" >&2; exit 2 ;;
  esac
done
case "$MODE" in fe|win|both) ;; *) echo "bad --mode (fe|win|both)" >&2; exit 2 ;; esac

ROOT="$(cd "$(dirname "$0")/.." && pwd)"          # c-chat/
# PATH bootstrap (same as build_windows.sh): rustup shims + the llvm-19
# sysroot that scripts/setup_build_env.sh lays down, so the win mode works
# without any manual environment sourcing.
case ":$PATH:" in *":$HOME/.cargo/bin:"*) ;; *) export PATH="$HOME/.cargo/bin:$PATH" ;; esac
CCHAT_LLVM_SYSROOT="${CCHAT_LLVM_ROOT:-$HOME/.cchat-build-env}/llvm-sysroot"
if ! command -v clang-cl >/dev/null 2>&1 \
   && [ -x "$CCHAT_LLVM_SYSROOT/usr/lib/llvm-19/bin/clang-cl" ]; then
  export PATH="$CCHAT_LLVM_SYSROOT/usr/lib/llvm-19/bin:$PATH"
  export LD_LIBRARY_PATH="$CCHAT_LLVM_SYSROOT/usr/lib/llvm-19/lib:$CCHAT_LLVM_SYSROOT/usr/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
fi
if [ -n "${REPRO_WORK:-}" ]; then
  # Persistent resume dir (A1 lesson: tool calls are time-capped; a win-mode
  # full build spans several runs — captured exe copies must survive between
  # rounds or every rerun redoes build 1 from scratch). Disk-resident, tiny.
  WORK="$REPRO_WORK"; mkdir -p "$WORK"; KEEP=1
else
  WORK="$(mktemp -d /tmp/repro-diff.XXXXXX)"        # gitignored-proof scratch
fi
trap '[ "$KEEP" = 1 ] && echo "repro_diff: kept $WORK" || rm -rf "$WORK"' EXIT

# --- canonical environment ---------------------------------------------------
unset TAURI_DEBUG                                   # flips minify/sourcemap (vite.config.ts:18-19)
export CARGO_INCREMENTAL=0                          # belt & braces for release builds
if SDE="$(git -C "$ROOT" log -1 --pretty=%ct 2>/dev/null)" && [ -n "$SDE" ]; then
  export SOURCE_DATE_EPOCH="$SDE"                   # informational until A2 consumers adopt it
fi
export npm_config_audit=false npm_config_fund=false

sha()   { sha256sum "$1" | cut -d' ' -f1; }
treehash() { (cd "$1" && find . -type f | sort | xargs sha256sum 2>/dev/null | sha256sum | cut -d' ' -f1); }
emit() {  # emit RESULT JSONLINE  — always the LAST stdout line
  local result="$1" line="$2"
  echo "REPRO_JSON=$line"
  [ -n "$JSON_OUT" ] && printf 'REPRO_JSON=%s\n' "$line" > "$JSON_OUT"
  [ "$result" = "PASS" ]
}

env_stamp() {
  echo "  node $(node -v 2>/dev/null || echo ?) / npm $(npm -v 2>/dev/null || echo ?)"
  [ -n "${SOURCE_DATE_EPOCH:-}" ] && echo "  SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH (git commit time)"
}

# =============================================================================
# fe mode — frontend chain
# =============================================================================
run_fe() {
  echo "== [fe] environment:"; env_stamp
  echo "== [fe] npm ci from committed package-lock.json"
  (cd "$ROOT" && npm ci --no-audit --no-fund >/dev/null) || return 2
  # npm ≥11 may gate esbuild's postinstall behind allowScripts; make sure the
  # native binary exists (idempotent, mirrors scripts/env-rebuild-r5.sh).
  (cd "$ROOT" && node node_modules/esbuild/install.js >/dev/null 2>&1 || true)
  local vite_v esb_v ts_v
  vite_v="$(cd "$ROOT" && node -p "require('vite/package.json').version" 2>/dev/null || echo '?')"
  esb_v="$(cd "$ROOT" && node -p "require('esbuild/package.json').version" 2>/dev/null || echo '?')"
  ts_v="$(cd "$ROOT" && node -p "require('typescript/package.json').version" 2>/dev/null || echo '?')"
  echo "== [fe] resolved: vite=$vite_v esbuild=$esb_v typescript=$ts_v"

  local n
  for n in a b; do
    echo "== [fe] build $n"
    (cd "$ROOT" && npm run build >"$WORK/fe-$n.log" 2>&1) || { tail -20 "$WORK/fe-$n.log"; return 2; }
    cp -r "$ROOT/dist" "$WORK/fe-$n"
  done
  local HA HB
  HA="$(treehash "$WORK/fe-a")"; HB="$(treehash "$WORK/fe-b")"
  local NA NB; NA="$(find "$WORK/fe-a" -type f | wc -l)"; NB="$(find "$WORK/fe-b" -type f | wc -l)"
  echo "== [fe] tree hash A: $HA"; echo "== [fe] tree hash B: $HB ($NA/$NB files)"
  if [ "$HA" = "$HB" ] && [ "$NA" = "$NB" ]; then
    emit PASS "{\"mode\":\"fe\",\"result\":\"PASS\",\"tree_sha256\":\"$HA\",\"files\":$NA,\"vite\":\"$vite_v\",\"esbuild\":\"$esb_v\"}"
    return $?
  fi
  echo "== [fe] DIFFERS — per-file diff:"
  diff -rq "$WORK/fe-a" "$WORK/fe-b" | head -40
  emit FAIL "{\"mode\":\"fe\",\"result\":\"FAIL\",\"tree_a\":\"$HA\",\"tree_b\":\"$HB\",\"files\":[$NA,$NB]}"
  return $?
}

# =============================================================================
# win mode — Windows x64 cross chain (official v0.9.0 recipe, no file mutation)
# =============================================================================
find_libucrt() {  # locate the xwin-cached static UCRT import lib
  if [ -n "${REPRO_LIBUCRT:-}" ] && [ -f "$REPRO_LIBUCRT" ]; then printf '%s' "$REPRO_LIBUCRT"; return 0; fi
  local cache hits
  for cache in "${CARGO_XWIN_DIR:-}" "$HOME/.cache/cargo-xwin"; do
    [ -n "$cache" ] && [ -d "$cache" ] || continue
    hits="$(find "$cache" -type f -name libucrt.lib -path '*x86_64*' 2>/dev/null | head -1)"
    [ -n "$hits" ] && { printf '%s' "$hits"; return 0; }
  done
  return 1
}

pe_diff_report() {  # $1 $2 = two PEs — offset-level attribution via python3
  python3 - "$1" "$2" <<'PYEOF'
import struct, sys
def pe(path):
    d = open(path, 'rb').read()
    off = struct.unpack_from('<I', d, 0x3C)[0]
    mach, nsec = struct.unpack_from('<HH', d, off + 4)
    ts = struct.unpack_from('<I', d, off + 8)[0]
    opt = off + 24
    secs = []
    sectbl = opt + struct.unpack_from('<H', d, off + 20)[0]
    for i in range(nsec):
        s = sectbl + i * 40
        name = d[s:s+8].rstrip(b'\0').decode('latin1')
        vsize, vaddr, rawsize, rawptr = struct.unpack_from('<IIII', d, s + 8)
        secs.append((name, rawptr, rawptr + max(rawsize, 1)))
    return d, ts, secs
a, tsa, seca = pe(sys.argv[1]); b, tsb, secb = pe(sys.argv[2])
print(f"  PE TimeDateStamp: A={tsa} ({hex(tsa)})  B={tsb} ({hex(tsb)})  same={tsa==tsb}")
print("  sections: " + ", ".join(f"{n}[{p:#x}-{q:#x}]" for n, p, q in seca[:12]))
def where(off, secs):
    for n, p, q in secs:
        if p <= off < q: return n
    return 'headers/debug'
n = min(len(a), len(b)); ranges = []; i = 0
while i < n and len(ranges) < 24:
    if a[i] != b[i]:
        start = i
        while i < n and a[i] != b[i]: i += 1
        ranges.append((start, i))
    else:
        i += 1
if not ranges:
    print("  no differing byte in the common prefix (length mismatch only?)")
else:
    print(f"  first differing ranges (offset → PE section):")
    for s, e in ranges:
        print(f"    {s:#010x}..{e:#010x}  ({e-s} B)  in {where(s, seca)}   A={a[s:s+8].hex()} B={b[s:s+8].hex()}")
print(f"  sizes: A={len(a)} B={len(b)}")
PYEOF
}

run_win() {
  echo "== [win] environment:"
  echo "  rustc $(rustc -V 2>/dev/null || echo MISSING) / cargo $(cargo -V 2>/dev/null | awk '{print $2}' || echo MISSING)"
  command -v cargo-xwin >/dev/null 2>&1 && echo "  cargo-xwin $(cargo-xwin --version 2>/dev/null || echo ?)" \
    || echo "  cargo-xwin MISSING (cargo install cargo-xwin)"
  echo "  clang-cl $(clang-cl --version 2>/dev/null | head -1 || echo MISSING)"
  echo "  rust-lld $(rust-lld --version 2>&1 | head -1 || echo MISSING)"
  command -v cargo >/dev/null 2>&1 || { echo "PREFLIGHT_FAIL: cargo not on PATH" >&2; return 2; }
  command -v cargo-xwin >/dev/null 2>&1 || { echo "PREFLIGHT_FAIL: cargo-xwin not on PATH" >&2; return 2; }
  command -v clang-cl >/dev/null 2>&1 || { echo "PREFLIGHT_FAIL: clang-cl not on PATH" >&2; return 2; }
  command -v rust-lld >/dev/null 2>&1 || { echo "PREFLIGHT_FAIL: rust-lld not on PATH" >&2; return 2; }

  local LIBUCRT; LIBUCRT="$(find_libucrt)" || {
    echo "PREFLIGHT_FAIL: xwin CRT cache not populated (no libucrt.lib found)." >&2
    echo "  Run one 'cargo xwin build --release --target x86_64-pc-windows-msvc' to fetch the SDK," >&2
    echo "  or set REPRO_LIBUCRT=/path/to/libucrt.lib (see REPRO_AUDIT.md N3/N7)." >&2
    return 2
  }
  echo "  libucrt.lib: $LIBUCRT"

  # Official env (scripts/build_windows.sh) — plus the final-link arg and the
  # path remaps, injected via env instead of mutating .cargo/config.toml.
  export CC_x86_64_pc_windows_msvc=clang-cl
  export CXX_x86_64_pc_windows_msvc=clang-cl
  export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=rust-lld
  unset RUSTFLAGS
  # NOTE: the target rustflags are exported PER BUILD inside the loop below —
  # the first --remap-path-prefix contains the build-specific repro-N target
  # dir, so both builds canonicalize to the same virtual prefix despite
  # living in different directories (that difference is the whole point of
  # the two-dir test; without remap it lands in the exe via cranelift-codegen
  # build-script-generated file!() strings — REPRO_AUDIT.md N8). Order matters:
  # rustc applies the FIRST matching prefix, so the longest (repro-N) goes
  # first. Keep in sync with build_windows.sh RECIPE_RUSTFLAGS.
  WIN_BASE_RUSTFLAGS="-C target-feature=+crt-static -C link-arg=$LIBUCRT"

  # frontend must exist for tauri context codegen; deterministic per fe-mode result
  if [ ! -f "$ROOT/dist/index.html" ]; then
    echo "== [win] dist/ missing — npm ci (locked) + build first"
    (cd "$ROOT" && npm ci --no-audit --no-fund >/dev/null && npm run build >"$WORK/win-fe.log" 2>&1) \
      || { tail -20 "$WORK/win-fe.log"; return 2; }
  fi

  local n rc
  for n in 1 2; do
    if [ -s "$WORK/win-$n.exe" ]; then
      echo "== [win] cross build $n/2 — exe already captured ($(sha "$WORK/win-$n.exe" | cut -c1-12)…), resuming past it"
      continue
    fi
    echo "== [win] cross build $n/2 (isolated target dir, full rebuild)"
    # Per-build rustflags: canonicalize THIS build's isolated target dir to
    # the SAME fixed virtual root /cchat/tgt that build_windows.sh maps the
    # default target dir to (A3 unification: one recipe, one hash, however
    # you drive it), then the workspace, then CARGO_HOME (N8 remaps).
    # ORDER IS LOAD-BEARING (verified empirically 2026-11-20): rustc matches
    # --remap-path-prefix entries tail-first — the LAST matching prefix in the
    # argument list wins. So the prefixes must be ordered shortest-first with
    # the build-specific repro-N dir LAST. Keep in sync with build_windows.sh
    # RECIPE_RUSTFLAGS (same rule: short first, long last).
    export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="$WIN_BASE_RUSTFLAGS \
--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo \
--remap-path-prefix=$ROOT=/cchat \
--remap-path-prefix=$ROOT/src-tauri/target/repro-$n=/cchat/tgt"
    (cd "$ROOT/src-tauri" && \
      CARGO_TARGET_DIR="$ROOT/src-tauri/target/repro-$n" \
      timeout 580 cargo xwin build --release --locked --target x86_64-pc-windows-msvc \
      >"$WORK/win-$n.log" 2>&1)
    rc=$?
    if [ $rc -ne 0 ]; then
      echo "== [win] build $n failed (exit $rc); last errors:"; grep -E '^error' "$WORK/win-$n.log" | head -5
      return 2
    fi
    cp "$ROOT/src-tauri/target/repro-$n/x86_64-pc-windows-msvc/release/main.exe" "$WORK/win-$n.exe" || return 2
    # Canonicalize rust-lld's random stub-CodeView GUID right after capture —
    # same step as scripts/build_windows.sh (see scripts/canon_pe_guid.py).
    python3 "$ROOT/scripts/canon_pe_guid.py" "$WORK/win-$n.exe" || { echo "canon_pe_guid failed"; return 2; }
    echo "  main.exe sha256: $(sha "$WORK/win-$n.exe")  ($(stat -c%s "$WORK/win-$n.exe") bytes)"
    # Disk-friendly: the comparison only needs the artifact COPY in $WORK;
    # the isolated build tree can be dropped immediately. Without this,
    # two full target trees (~1.8G each) cannot coexist on constrained
    # disks (A1 lesson: ENOSPC at repro-1 + repro-2).
    rm -rf "$ROOT/src-tauri/target/repro-$n"
  done

  local HA HB; HA="$(sha "$WORK/win-1.exe")"; HB="$(sha "$WORK/win-2.exe")"
  if [ "$HA" = "$HB" ]; then
    emit PASS "{\"mode\":\"win\",\"result\":\"PASS\",\"artifact\":\"main.exe\",\"sha256\":\"$HA\"}"
    return $?
  fi
  echo "== [win] DIFFERS — attribution:"
  if command -v diffoscope >/dev/null 2>&1; then
    diffoscope "$WORK/win-1.exe" "$WORK/win-2.exe" | head -80
  else
    echo "  (diffoscope unavailable — built-in PE offset report)"
    pe_diff_report "$WORK/win-1.exe" "$WORK/win-2.exe"
  fi
  echo "-- strings only in B (first 24):"
  comm -13 <(strings -n 8 "$WORK/win-1.exe" | sort -u) <(strings -n 8 "$WORK/win-2.exe" | sort -u) | head -24
  echo "-- strings only in A (first 24):"
  comm -23 <(strings -n 8 "$WORK/win-1.exe" | sort -u) <(strings -n 8 "$WORK/win-2.exe" | sort -u) | head -24
  emit FAIL "{\"mode\":\"win\",\"result\":\"FAIL\",\"artifact\":\"main.exe\",\"sha_a\":\"$HA\",\"sha_b\":\"$HB\"}"
  return $?
}

# =============================================================================
rc_fe=0; rc_win=0; verdict_line=""
case "$MODE" in
  fe)   run_fe;   rc_fe=$? ;;
  win)  run_win;  rc_win=$? ;;
  both) run_fe;   rc_fe=$?
        run_win;  rc_win=$? ;;
esac
rc=$([ "$rc_win" -ne 0 ] && echo "$rc_win" || echo "$rc_fe")
[ "$rc" = "0" ] && echo "== repro_diff: PASS ($MODE)" || echo "== repro_diff: FAIL/ERROR ($MODE, exit $rc)"
exit "$rc"
