#!/usr/bin/env bash
# b1.1-test-env.sh — full test environment for THIS sandbox (disk-constrained):
#   * rust 1.100.0 host toolchain via rsproxy (b1-rust-bootstrap.sh, idempotent)
#   * private GTK/WebKit sysroot (b1-gtk-sysroot-full.sh is NOT re-run here —
#     it takes ~10 min; this script only verifies the sysroot is still there)
#   * minimal dist/ stub so tauri::generate_context! accepts frontendDist
#   * disk discipline: no debuginfo, no incremental, target is disposable
#
# Usage:  source scripts/b1.1-test-env.sh   (exports the env vars)
#         bash scripts/b1.1-run-tests.sh    (runs cargo test --bin main)
set -e
bash /home/z/my-project/scripts/b1-rust-bootstrap.sh >/dev/null
export PATH="$HOME/.cargo/bin:$PATH"
export RUSTUP_TOOLCHAIN=1.100.0
S="$HOME/.cchat-gtk-sysroot"
[ -d "$S/usr/lib/x86_64-linux-gnu/pkgconfig" ] || {
  echo "b1.1-test-env: GTK sysroot missing — run scripts/b1-gtk-sysroot-full.sh first" >&2
  exit 2
}
export PKG_CONFIG_PATH="$S/usr/lib/x86_64-linux-gnu/pkgconfig:$S/usr/lib/pkgconfig:$S/usr/share/pkgconfig"
export PKG_CONFIG_SYSROOT_DIR="$S"
# Runtime: the sysroot is self-contained (closure includes the runtime .so.0
# files, not just dev symlinks), so the same paths serve as LD_LIBRARY_PATH —
# without this the compiled test binary cannot find libwebkit2gtk-4.1.so.0.
export LD_LIBRARY_PATH="$S/usr/lib/x86_64-linux-gnu:$S/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
# Disk discipline (rootfs has ~5G free; a default debug Tauri test build is 8G+):
export CARGO_PROFILE_DEV_DEBUG=0     # no debuginfo anywhere (dev + test profiles)
export CARGO_INCREMENTAL=0
# Minimal frontendDist stub — generate_context! only needs the dir to exist.
mkdir -p /home/z/my-project/c-chat/dist
[ -f /home/z/my-project/c-chat/dist/index.html ] || \
  echo '<!doctype html><title>c-chat test stub</title>' > /home/z/my-project/c-chat/dist/index.html
echo "b1.1-test-env: ready (rustc $(rustc --version | cut -d' ' -f2), GTK sysroot ok)"
