#!/bin/bash
# One round (<= ~9.5 min) of the cross-compile build for Windows x64.
# Resume-safe: rerun until exit=0.
#
# Full cross-compile recipe (Linux sandbox, no root, GitHub unreachable):
#  1. rustup (RUSTUP_DIST_SERVER=https://rsproxy.cn) + stable
#     + `rustup target add x86_64-pc-windows-msvc`
#  2. ~/.cargo/config.toml: crates-io -> sparse+https://rsproxy.cn/index/
#  3. clang from Debian 13 debs (same distro as sandbox) into ~/sysroot2:
#     clang-19, libclang-cpp19, libllvm19, libclang-common-19-dev, llvm-19
#     (llvm-19 provides llvm-lib needed by cc-rs on msvc) — fetch from
#     mirrors.ustc.edu.cn/debian/pool/main/l/llvm-toolchain-19/
#  4. cargo install cargo-xwin (downloads the Windows SDK to
#     ~/.cache/cargo-xwin on first build)
#  5. CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=rust-lld, CC/CXX=clang-cl
#  6. CRT-static pitfall: rustc's crt-static series does /NODEFAULTLIB:libucrt
#     while cargo-xwin adds -nodefaultlib:ucrt — both UCRT defaultlibs die and
#     wcslen/fmod/abort stay undefined. Fix: add an EXPLICIT file input of the
#     static UCRT to the target rustflags in src-tauri/.cargo/config.toml:
#     rustflags = ["-C", "target-feature=+crt-static",
#                  "-C", "link-arg=<xwin>/xwin/sdk/lib/ucrt/x86_64/libucrt.lib"]
#     (explicit inputs bypass /nodefaultlib; revert the absolute path before
#     committing — see v0.9.0 win build, 2026-11-13)
#  7. npm install && npm run build (dist/ must exist for generate_context!)
#  8. Run this script repeatedly until exit=0 (tool calls are time-capped).
export PATH="$HOME/.cargo/bin:/home/z/sysroot2/usr/lib/llvm-19/bin:$PATH"
export LD_LIBRARY_PATH=/home/z/sysroot2/usr/lib/llvm-19/lib:/home/z/sysroot2/usr/lib/x86_64-linux-gnu
export CC_x86_64_pc_windows_msvc=clang-cl
export CXX_x86_64_pc_windows_msvc=clang-cl
export CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER="${CCHAT_WIN_LINKER:-rust-lld}"
unset RUSTFLAGS CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS
cd /home/z/my-project/c-chat/src-tauri || exit 2
N="$1"; [ -z "$N" ] && N=0
LOG="/tmp/xwin_round_${N}.log"
timeout 560 cargo xwin build --release --target x86_64-pc-windows-msvc > "$LOG" 2>&1
CODE=$?
echo "exit=$CODE" >> "$LOG"
echo "round $N exit=$CODE compiled=$(grep -c Compiling "$LOG")"
grep -E "^error" "$LOG" | head -3
ls -la target/x86_64-pc-windows-msvc/release/main.exe 2>/dev/null
exit $CODE
