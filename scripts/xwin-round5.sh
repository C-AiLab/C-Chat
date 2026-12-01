#!/bin/bash
# One round (<= ~9.5 min) of the Windows x64 cross-compile, persistent-zone
# edition (env rebuild round 5). Resume-safe: rerun until exit=0.
# Prereqs (already rebuilt into build-cache/):
#   cargo-home/bin/{cargo,cargo-xwin,rust-lld}   rustup stable + msvc target
#   sysroot2/usr/lib/llvm-19/bin/{clang-cl,llvm-lib}
#   c-chat/dist (vite build), cargo fetch done
# The crt-static libucrt fix is applied separately before the FINAL link
# round (see fix-libucrt.sh) — config.toml must be reverted before commit.
set -u
BC=/home/z/my-project/build-cache
export CARGO_HOME="$BC/cargo-home"
export RUSTUP_HOME="$BC/rustup-home"
export PATH="$CARGO_HOME/bin:$BC/sysroot2/usr/lib/llvm-19/bin:$PATH"
export LD_LIBRARY_PATH="$BC/sysroot2/usr/lib/llvm-19/lib:$BC/sysroot2/usr/lib/x86_64-linux-gnu"
export CC_x86_64_pc_windows_msvc=clang-cl
export CXX_x86_64_pc_windows_msvc=clang-cl
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=rust-lld
unset RUSTFLAGS CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
export HOME=/home/z/my-project/build-cache/home   # keep the xwin SDK cache in the persistent zone
mkdir -p "$HOME"
cd /home/z/my-project/c-chat/src-tauri || exit 2
N="${1:-0}"
LOG="/tmp/xwin_r5_${N}.log"
timeout 560 cargo xwin build --release --target x86_64-pc-windows-msvc > "$LOG" 2>&1
CODE=$?
echo "exit=$CODE" >> "$LOG"
echo "round $N exit=$CODE compiled=$(grep -c Compiling "$LOG")"
grep -E "^error" "$LOG" | head -3
ls -la target/x86_64-pc-windows-msvc/release/main.exe 2>/dev/null
exit $CODE
