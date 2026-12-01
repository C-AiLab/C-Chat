# cc-env.sh — environment for every c-chat build invocation in this sandbox.
# Toolchain lives in the persistent build-cache/ zone (see env-rebuild.sh).
# NOTE: cargo/rsproxy registry config is inside build-cache/cargo-home; the
# npm registry mirror (npmmirror) is set user-level via `npm config`.
export CARGO_HOME=/home/z/my-project/build-cache/cargo-home
export RUSTUP_HOME=/home/z/my-project/build-cache/rustup-home
export CCHAT_LLVM_ROOT=/home/z/my-project/build-cache/llvm
export CARGO_XWIN_DIR=/home/z/my-project/build-cache/xwin
export PATH="$CARGO_HOME/bin:$PATH"
