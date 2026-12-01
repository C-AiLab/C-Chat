#!/bin/bash
# a2-win-env.sh — source this before ANY Windows cross build / repro_diff run.
# Recombines the rebuilt A1 environment (see a2-env.sh tracks) in one place:
#   cargo/rustup home in the persistent zone, llvm-19 sysroot2 on PATH,
#   HOME redirected so cargo-xwin's SDK cache lands in build-cache/home.
BC=/home/z/my-project/build-cache
export CARGO_HOME="$BC/cargo-home"
export RUSTUP_HOME="$BC/rustup-home"
export PATH="$CARGO_HOME/bin:$BC/sysroot2/usr/lib/llvm-19/bin:$PATH"
export LD_LIBRARY_PATH="$BC/sysroot2/usr/lib/llvm-19/lib:$BC/sysroot2/usr/lib/x86_64-linux-gnu"
export RUSTUP_DIST_SERVER="https://rsproxy.cn"
export RUSTUP_UPDATE_ROOT="https://rsproxy.cn/rustup"
# keep the xwin SDK cache inside the persistent zone (A1 lesson)
export HOME_SAVE="${HOME:-/root}"
export HOME="$BC/home"
mkdir -p "$HOME"
export CARGO_XWIN_DIR="$BC/home/.cache/cargo-xwin"
