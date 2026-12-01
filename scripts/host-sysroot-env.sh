#!/bin/bash
# Host-side (Linux) dev sysroot env: point pkg-config/headers/linker at the
# rootless apt sysroot (system copies of several dev stacks were wiped by a
# sandbox reset; runtime libs partially remain — sysroot takes precedence).
export HOST_SYSROOT=/home/z/my-project/build-cache/sysroot-host
# Rewrite prefix=/usr in extracted .pc files once (idempotent).
if [ ! -f "$HOST_SYSROOT/.pc-fixed" ]; then
  find "$HOST_SYSROOT/usr/lib/x86_64-linux-gnu/pkgconfig" "$HOST_SYSROOT/usr/share/pkgconfig" \
    -name '*.pc' -type f 2>/dev/null | while read -r pc; do
      sed -i "s|^prefix=/usr$|prefix=$HOST_SYSROOT/usr|; s|^exec_prefix=/usr$|exec_prefix=$HOST_SYSROOT/usr|" "$pc"
    done
  touch "$HOST_SYSROOT/.pc-fixed"
  echo "[host-sysroot] .pc prefixes rewritten to $HOST_SYSROOT/usr"
fi
export PKG_CONFIG_PATH="$HOST_SYSROOT/usr/lib/x86_64-linux-gnu/pkgconfig:$HOST_SYSROOT/usr/share/pkgconfig:/usr/lib/x86_64-linux-gnu/pkgconfig:/usr/share/pkgconfig"
export CPATH="$HOST_SYSROOT/usr/include"
export LD_LIBRARY_PATH="$HOST_SYSROOT/usr/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export RUSTUP_HOME=/home/z/my-project/build-cache/rustup-home
export CARGO_HOME=/home/z/my-project/build-cache/cargo-home
export PATH="$RUSTUP_HOME/toolchains/stable-x86_64-unknown-linux-gnu/bin:$PATH"
export CARGO_PROFILE_DEV_DEBUG=0
