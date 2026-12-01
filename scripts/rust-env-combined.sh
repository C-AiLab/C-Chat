#!/bin/bash
# Combined env: toolchain from ~/.cargo (when present) or build-cache, sysroot
# ALWAYS from the persistent build-cache zone. Source before cargo in c-chat.
BC=/home/z/my-project/build-cache
if [ -x "$HOME/.cargo/bin/cargo" ]; then
  export CARGO_HOME="$HOME/.cargo"
  export RUSTUP_HOME="$HOME/.rustup"
else
  export CARGO_HOME="$BC/cargo-home"
  export RUSTUP_HOME="$BC/rustup-home"
fi
export PATH="$CARGO_HOME/bin:$PATH"
export RUSTUP_DIST_SERVER="https://rsproxy.cn"
export RUSTUP_UPDATE_ROOT="https://rsproxy.cn/rustup"

SYS="$BC/sysroot"
export PKG_CONFIG_PATH="$SYS/usr/lib/x86_64-linux-gnu/pkgconfig:$SYS/usr/lib/pkgconfig:$SYS/usr/share/pkgconfig:/usr/lib/x86_64-linux-gnu/pkgconfig:/usr/share/pkgconfig"
export PKG_CONFIG_SYSROOT_DIR="$SYS"
export PKG_CONFIG_ALLOW_SYSTEM_CFLAGS=1
export LIBRARY_PATH="$SYS/usr/lib/x86_64-linux-gnu:$SYS/usr/lib:/usr/lib/x86_64-linux-gnu"
export LD_LIBRARY_PATH="$SYS/usr/lib/x86_64-linux-gnu:$SYS/usr/lib${LD_LIBRARY_PATH:+$LD_LIBRARY_PATH}"
export XDG_DATA_DIRS="$SYS/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
export GIO_MODULE_DIR="$SYS/usr/lib/x86_64-linux-gnu/gio/modules"
# 9.9G disk: zero debuginfo keeps the link inside the budget.
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_PROFILE_TEST_DEBUG=0
