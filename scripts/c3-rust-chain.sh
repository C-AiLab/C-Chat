#!/bin/bash
# C3 no-context verification env: toolchain 1.100.0 + wasm32 target + wasm-tools.
# Idempotent/resumable. Persists under build-cache/ (gitignored, disposable).
# Prints C3_CHAIN_DONE on success.
set -x
BC=/home/z/my-project/build-cache
export CARGO_HOME="$BC/cargo-home"
export RUSTUP_HOME="$BC/rustup-home"
export PATH="$CARGO_HOME/bin:$PATH"
export RUSTUP_DIST_SERVER="https://rsproxy.cn"
export RUSTUP_UPDATE_ROOT="https://rsproxy.cn/rustup"

mkdir -p "$BC"

# 1. rustup + pinned toolchain (repo rust-toolchain.toml pins 1.100.0)
if [ ! -x "$CARGO_HOME/bin/rustc" ]; then
  curl -sSfL "https://rsproxy.cn/rustup/dist/x86_64-unknown-linux-gnu/rustup-init" -o /tmp/rustup-init \
    || { echo RUSTUP_INIT_FAILED; exit 1; }
  chmod +x /tmp/rustup-init
  /tmp/rustup-init -y --no-modify-path --default-toolchain 1.100.0 \
    --profile minimal --target wasm32-unknown-unknown \
    || { echo RUSTUP_INSTALL_FAILED; exit 1; }
fi
rustup target add wasm32-unknown-unknown || { echo TARGET_ADD_FAILED; exit 1; }
rustc -V || exit 1
rustc -Vv | grep host

# 2. cargo registry: rsproxy sparse (sandbox network reality)
cat > "$CARGO_HOME/config.toml" <<'EOF'
[source.crates-io]
replace-with = 'rsproxy-sparse'

[source.rsproxy-sparse]
registry = "sparse+https://rsproxy.cn/index/"

[net]
git-fetch-with-cli = true
EOF

# 3. wasm-tools: prebuilt release if fetchable, else cargo install --locked
if ! command -v wasm-tools >/dev/null 2>&1; then
  VER=$(curl -sSfL --max-time 20 https://api.github.com/repos/bytecodealliance/wasm-tools/releases/latest \
        | grep -m1 '"tag_name"' | cut -d'"' -f4 || true)
  if [ -n "$VER" ]; then
    echo "trying prebuilt wasm-tools $VER"
    if curl -sSfL --max-time 120 -o /tmp/wt.tar.gz \
        "https://github.com/bytecodealliance/wasm-tools/releases/download/${VER}/wasm-tools-${VER#v}-x86_64-linux.tar.gz"; then
      tar -xzf /tmp/wt.tar.gz -C /tmp || echo TAR_FAILED
      BIN=$(find /tmp -maxdepth 2 -name wasm-tools -type f 2>/dev/null | head -1 || true)
      if [ -n "$BIN" ]; then
        mkdir -p "$CARGO_HOME/bin"
        cp "$BIN" "$CARGO_HOME/bin/wasm-tools" && chmod +x "$CARGO_HOME/bin/wasm-tools"
      fi
    fi
  fi
fi
if ! command -v wasm-tools >/dev/null 2>&1; then
  echo "falling back to cargo install wasm-tools --locked"
  export CARGO_TARGET_DIR="$BC/wt-target"   # persistent → resumable across calls
  cargo install wasm-tools --locked || { echo WASM_TOOLS_INSTALL_FAILED; exit 1; }
fi
wasm-tools --version || exit 1
echo C3_CHAIN_DONE
