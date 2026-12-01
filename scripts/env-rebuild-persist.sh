#!/bin/bash
# Persistent-zone environment rebuild (round 4 of the sandbox reclaiming
# $HOME/.cargo, $HOME/sysroot and /tmp). Everything lands under
# /home/z/my-project/build-cache/ which IS preserved between messages and is
# already gitignored. Run the three tracks in parallel inside ONE tool call;
# every track is resumable and skips work that already exists.
#
#   track A: rust toolchain  -> build-cache/{cargo-home,rustup-home}
#   track B: npm ci          -> c-chat/node_modules (+ manual esbuild install)
#   track C: sysroot debs    -> build-cache/{debs,sysroot}
#
# After it completes, source scripts/rust-env-persist.sh before cargo/tsc.
set -u
BC=/home/z/my-project/build-cache
mkdir -p "$BC"
cd /home/z/my-project

# --- track A: rust chain into the persistent zone --------------------------
(
  export CARGO_HOME="$BC/cargo-home"
  export RUSTUP_HOME="$BC/rustup-home"
  export RUSTUP_DIST_SERVER="https://rsproxy.cn"
  export RUSTUP_UPDATE_ROOT="https://rsproxy.cn/rustup"
  export PATH="$CARGO_HOME/bin:$PATH"
  if [ ! -x "$CARGO_HOME/bin/rustc" ]; then
    curl -sSfL "https://rsproxy.cn/rustup/dist/x86_64-unknown-linux-gnu/rustup-init" -o /tmp/rustup-init \
      || { echo "RUSTUP_INIT_DOWNLOAD_FAILED"; exit 1; }
    chmod +x /tmp/rustup-init
    /tmp/rustup-init -y --no-modify-path --default-toolchain stable --profile minimal \
      || { echo "RUSTUP_INSTALL_FAILED"; exit 1; }
  fi
  rustup target add wasm32-unknown-unknown || { echo "TARGET_ADD_FAILED"; exit 1; }
  rustc -V || exit 1
  mkdir -p "$CARGO_HOME"
  cat > "$CARGO_HOME/config.toml" <<'EOF'
[source.crates-io]
replace-with = 'rsproxy-sparse'

[source.rsproxy-sparse]
registry = "sparse+https://rsproxy.cn/index/"

[net]
git-fetch-with-cli = true
EOF
  cd /home/z/my-project/c-chat/src-tauri || { echo "SRC_NOT_FOUND"; exit 1; }
  cargo fetch || echo "CARGO_FETCH_HAD_ERRORS"
  echo "RUST_CHAIN_DONE"
) > /tmp/rust-chain.log 2>&1 &
PID_A=$!

# --- track B: npm ci --------------------------------------------------------
(
  cd /home/z/my-project/c-chat || exit 1
  [ -d node_modules/vite ] && echo "npm: already present" && exit 0
  npm ci --no-audit --no-fund 2>&1 | tail -5
  node node_modules/esbuild/install.js && echo "esbuild: ok"
) > /tmp/npmci.log 2>&1 &
PID_B=$!

# --- track C: sysroot debs --------------------------------------------------
(
  SR="$BC/sysroot"
  DL="$BC/debs"
  mkdir -p /tmp/aptlists/partial /tmp/aptetc/sources.list.d /tmp/aptcache/archives/partial "$SR" "$DL"
  echo 'deb http://deb.debian.org/debian trixie main
 deb http://debian.org/debian trixie main
deb http://security.debian.org/debian-security trixie-security main' > /tmp/aptetc/sources.list
  sed -i ':a;N;$!ba;s/\n /\n/g' /tmp/aptetc/sources.list
  APT_OPTS="-o Dir::Etc::sourcelist=/tmp/aptetc/sources.list \
    -o Dir::Etc::sourceparts=/tmp/aptetc/sources.list.d \
    -o Dir::State::lists=/tmp/aptlists \
    -o Dir::Cache=/tmp/aptcache \
    -o APT::Get::List-Cleanup=0"
  apt-get $APT_OPTS update -qq || echo "APT_UPDATE_SOFT_FAIL"
  cd "$DL" || exit 1
  PKGS="libgtk-3-dev libwebkit2gtk-4.1-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev \
    libxdo-dev libpango1.0-dev libcairo2-dev libatk1.0-dev libharfbuzz-dev \
    libfribidi-dev libfontconfig-dev libfreetype-dev libpng-dev libpixman-1-dev \
    libx11-dev libxext-dev libxfixes-dev libxcursor-dev libxrandr-dev \
    libxinerama-dev libxi-dev libxcomposite-dev libxdamage-dev libxrender-dev \
    libxcb1-dev libxcb-shm0-dev libxcb-render0-dev libxau-dev libxdmcp-dev \
    libxkbcommon-dev libepoxy-dev libsqlite3-dev libpsl-dev libnghttp2-dev \
    libbrotli-dev zlib1g-dev \
    libwayland-dev libegl-dev libgl-dev libglx-dev libglvnd-dev libopengl-dev \
    libcloudproviders-dev libzstd-dev libatk-bridge2.0-dev libatspi2.0-dev libdbus-1-dev libsystemd-dev \
    libxtst-dev libayatana-appindicator3-dev libdbusmenu-glib-dev libayatana-indicator3-dev libayatana-ido3-dev"
  timeout 500 apt-get $APT_OPTS install --print-uris --yes --no-install-recommends \
    $PKGS 2>/dev/null | grep "^'" > /tmp/deb-uris.txt
  echo "URIs resolved: $(wc -l < /tmp/deb-uris.txt)"
  : > /tmp/deb-todo.txt
  while read -r line; do
    url=$(echo "$line" | sed -E "s/^'([^']+)'.*/\1/")
    name=$(echo "$line" | awk '{print $2}')
    [ -f "$DL/$name" ] && continue
    echo "$url|$name" >> /tmp/deb-todo.txt
  done < /tmp/deb-uris.txt
  TODO=$(wc -l < /tmp/deb-todo.txt)
  echo "to download: $TODO (have $(ls "$DL"/*.deb 2>/dev/null | wc -l))"
  if [ "$TODO" -gt 0 ]; then
    cat /tmp/deb-todo.txt | xargs -P 16 -I{} bash -c '
      IFS="|" read -r url name <<< "{}"
      curl -sSfL --retry 3 -o "'"$DL"'/$name.part" "$url" && mv "'"$DL"'/$name.part" "'"$DL"'/$name" || echo "$name" >> /tmp/deb-failed.txt
    '
  fi
  echo "now have: $(ls "$DL"/*.deb 2>/dev/null | wc -l) debs"
  shopt -s nullglob
  for f in "$DL"/*.deb; do dpkg -x "$f" "$SR"; done
  ln -sf libsoup-3.0.pc "$SR/usr/lib/x86_64-linux-gnu/pkgconfig/soup-3.0.pc" 2>/dev/null
  # -dev packages ship symlinks whose runtime targets apt considered already
  # installed on the host, so they never landed in the sysroot. Retarget the
  # dangling links at the host runtime copies (see fix-sysroot-links.sh).
  bash /home/z/my-project/scripts/fix-sysroot-links.sh
  echo "SYSROOT_DONE"
) > /tmp/debs.log 2>&1 &
PID_C=$!

wait $PID_A; A=$?
wait $PID_B; B=$?
wait $PID_C; C=$?
echo "track A (rust)   exit=$A"
echo "track B (npm)    exit=$B"
echo "track C (debs)   exit=$C"
echo "=== rust tail ===";    tail -4 /tmp/rust-chain.log
echo "=== npm tail ===";     tail -4 /tmp/npmci.log
echo "=== debs tail ===";    tail -6 /tmp/debs.log
echo "debs kept at: $(ls /home/z/my-project/build-cache/debs/*.deb 2>/dev/null | wc -l)"
