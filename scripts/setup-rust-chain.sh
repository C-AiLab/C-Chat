#!/bin/bash
# Full rust toolchain chain (rsproxy mirror), run detached:
#   rustup install -> wasm32-unknown-unknown target -> cargo rsproxy config
#   -> cargo fetch (src-tauri) -> cargo install wasm-tools
# Logs to /tmp/rust-chain.log. Prints RUST_CHAIN_DONE on success.
set -x
export RUSTUP_DIST_SERVER="https://rsproxy.cn"
export RUSTUP_UPDATE_ROOT="https://rsproxy.cn/rustup"

if [ ! -x "$HOME/.cargo/bin/rustc" ]; then
  curl -sSfL "https://rsproxy.cn/rustup/dist/x86_64-unknown-linux-gnu/rustup-init" -o /tmp/rustup-init || { echo "RUSTUP_INIT_DOWNLOAD_FAILED"; exit 1; }
  chmod +x /tmp/rustup-init
  /tmp/rustup-init -y --no-modify-path --default-toolchain stable --profile minimal || { echo "RUSTUP_INSTALL_FAILED"; exit 1; }
fi

export PATH="$HOME/.cargo/bin:$PATH"
rustup target add wasm32-unknown-unknown || { echo "TARGET_ADD_FAILED"; exit 1; }
rustc -V || exit 1

mkdir -p "$HOME/.cargo"
cat > "$HOME/.cargo/config.toml" <<'EOF'
[source.crates-io]
replace-with = 'rsproxy-sparse'

[source.rsproxy-sparse]
registry = "sparse+https://rsproxy.cn/index/"

[net]
git-fetch-with-cli = true
EOF

cd /home/z/my-project/c-chat/src-tauri || { echo "SRC_NOT_FOUND"; exit 1; }
cargo fetch || echo "CARGO_FETCH_HAD_ERRORS"
command -v wasm-tools >/dev/null 2>&1 || cargo install wasm-tools --locked || echo "WASMTOLS_INSTALL_FAILED"
wasm-tools --version
echo "RUST_CHAIN_DONE"
