#!/bin/bash
# Full Rust test environment (no sudo): sysroot with webkit2gtk-4.1 stack.
# Source this before cargo check/test/build in c-chat/src-tauri.
export PATH="$HOME/.cargo/bin:$PATH"
export RUSTUP_DIST_SERVER="https://rsproxy.cn"
export RUSTUP_UPDATE_ROOT="https://rsproxy.cn/rustup"

SYS="$HOME/sysroot/root"
export PKG_CONFIG_PATH="$SYS/usr/lib/x86_64-linux-gnu/pkgconfig:$SYS/usr/share/pkgconfig"
export PKG_CONFIG_SYSROOT_DIR="$SYS"
export PKG_CONFIG_ALLOW_SYSTEM_CFLAGS=1

# Link-time and run-time shared library discovery.
export LIBRARY_PATH="$SYS/usr/lib/x86_64-linux-gnu:$SYS/usr/lib"
export LD_LIBRARY_PATH="$SYS/usr/lib/x86_64-linux-gnu:$SYS/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"

# GTK/GLib lookups some build scripts and tests rely on.
export XDG_DATA_DIRS="$SYS/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
export GIO_MODULE_DIR="$SYS/usr/lib/x86_64-linux-gnu/gio/modules"
