#!/bin/bash
# a2-baseline-round.sh — one resumable round (<=9.5 min) of the BASELINE
# Windows cross build (NO remap) used for A2 step 1 path-embedding triage.
# Rerun until exit=0. Product copied to build-cache/baseline/main.exe and the
# build tree is kept only while still building (disk discipline).
set -u
source /home/z/my-project/scripts/a2-win-env.sh
cd /home/z/my-project/c-chat/src-tauri || exit 2
OUT="$BC/baseline"; mkdir -p "$OUT"
LOG="/tmp/a2-baseline.log"

# frontend must exist for tauri context codegen
if [ ! -f /home/z/my-project/c-chat/dist/index.html ]; then
  (cd /home/z/my-project/c-chat && npm run build >/tmp/a2-fe.log 2>&1) || { echo "FE_FAIL"; tail -5 /tmp/a2-fe.log; exit 2; }
fi

export CC_x86_64_pc_windows_msvc=clang-cl
export CXX_x86_64_pc_windows_msvc=clang-cl
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=rust-lld
unset RUSTFLAGS TAURI_DEBUG
export CARGO_INCREMENTAL=0
export SOURCE_DATE_EPOCH="$(git -C /home/z/my-project/c-chat log -1 --pretty=%ct)"
LIBUCRT="$(find "$CARGO_XWIN_DIR" -type f -name libucrt.lib -path '*x86_64*' | head -1)"
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="-C target-feature=+crt-static -C link-arg=$LIBUCRT"

CARGO_TARGET_DIR=/home/z/my-project/c-chat/src-tauri/target/baseline \
  timeout 540 cargo xwin build --release --locked --target x86_64-pc-windows-msvc > "$LOG" 2>&1
CODE=$?
echo "exit=$CODE compiled=$(grep -c Compiling "$LOG")"
grep -E "^error" "$LOG" | head -5
EXE=/home/z/my-project/c-chat/src-tauri/target/baseline/x86_64-pc-windows-msvc/release/main.exe
if [ $CODE -eq 0 ] && [ -f "$EXE" ]; then
  cp "$EXE" "$OUT/main.exe"
  echo "captured: $OUT/main.exe $(stat -c%s "$OUT/main.exe") bytes sha256=$(sha256sum "$OUT/main.exe" | cut -c1-16)"
  rm -rf /home/z/my-project/c-chat/src-tauri/target/baseline
  echo "BASELINE_DONE"
fi
exit $CODE
