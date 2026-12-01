#!/usr/bin/env bash
# B1 env: rustup + pinned 1.100.0 host toolchain (Linux side only) via rsproxy.
set -e
export RUSTUP_DIST_SERVER="https://rsproxy.cn"
export RUSTUP_UPDATE_ROOT="https://rsproxy.cn/rustup"
if [ ! -x "$HOME/.cargo/bin/rustc" ]; then
  curl -sSf https://rsproxy.cn/rustup-init.sh | sh -s -- -y --default-toolchain none --profile minimal >/dev/null
fi
export PATH="$HOME/.cargo/bin:$PATH"
rustup toolchain install 1.100.0 --profile minimal --component rustfmt,clippy --target x86_64-unknown-linux-gnu 2>&1 | tail -2
rustup default 1.100.0
rustc --version && cargo --version
mkdir -p ~/.cargo
cat > ~/.cargo/config.toml <<'CFG'
[source.crates-io]
replace-with = 'rsproxy-sparse'
[source.rsproxy-sparse]
registry = "sparse+https://rsproxy.cn/index/"
[net]
retry = 3
CFG
echo "BOOTSTRAP-OK"
