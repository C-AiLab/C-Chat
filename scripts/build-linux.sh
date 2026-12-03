#!/usr/bin/env bash
# Build the Linux desktop app: a runnable binary plus a .deb.
#
#   sudo ./scripts/build-linux.sh                    # deps + debug build + deb
#   RELEASE=1 sudo ./scripts/build-linux.sh          # optimised build
#   SKIP_APT=1 ./scripts/build-linux.sh              # deps already installed
#
# To reuse an existing cargo cache (much faster on a second run):
#   CARGO_TARGET_DIR=$HOME/c-chat-build/src-tauri/target ./scripts/build-linux.sh
#
# The web bundle in c-chat/dist is embedded into the binary at compile time;
# it is rebuilt here when node_modules is present and reused otherwise.

# No root, or a host whose system layer resets between shells? Build the GTK /
# WebKit dev packages into a private sysroot instead:
#   bash scripts/setup-linux-sysroot.sh
#   PKG_CONFIG_SYSROOT_DIR=$HOME/linux-sysroot \
#   PKG_CONFIG_PATH=$HOME/linux-sysroot/usr/lib/x86_64-linux-gnu/pkgconfig:$HOME/linux-sysroot/usr/share/pkgconfig \
#   LIBRARY_PATH=$HOME/linux-sysroot/usr/lib/x86_64-linux-gnu:$HOME/linux-sysroot/lib/x86_64-linux-gnu \
#   SKIP_APT=1 bash scripts/build-linux.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Works both from the repository root (app in ./c-chat) and from a standalone
# copy of the app directory (script in ./scripts, sources right beside it).
if [ -d "$ROOT/c-chat/src-tauri" ]; then
  APP="$ROOT/c-chat"
elif [ -d "$ROOT/src-tauri" ]; then
  APP="$ROOT"
else
  echo "cannot locate the c-chat app directory under $ROOT" >&2
  exit 2
fi
TAURI="$APP/src-tauri"
PROFILE_DIR="debug"
CARGO_FLAGS=()

if [ "${RELEASE:-0}" = "1" ]; then
  PROFILE_DIR="release"
  CARGO_FLAGS+=(--release)
fi

# --- system dependencies ---------------------------------------------------
if [ "${SKIP_APT:-0}" != "1" ]; then
  sudo apt-get update
  sudo DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    libwebkit2gtk-4.1-dev libjavascriptcoregtk-4.1-dev libgtk-3-dev \
    libsoup-3.0-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev \
    libssl-dev build-essential pkg-config
fi

# --- frontend --------------------------------------------------------------
if [ -d "$APP/node_modules" ] && command -v npm >/dev/null 2>&1; then
  ( cd "$APP" && npm run build )
fi
[ -f "$APP/dist/index.html" ] || {
  echo "c-chat/dist is missing - build the frontend on a machine with node first" >&2
  exit 2
}

# --- backend ---------------------------------------------------------------
( cd "$TAURI" && cargo build "${CARGO_FLAGS[@]}" )

TARGET_DIR="${CARGO_TARGET_DIR:-$TAURI/target}"
BIN="$TARGET_DIR/$PROFILE_DIR/main"
[ -x "$BIN" ] || { echo "expected binary missing: $BIN" >&2; exit 3; }

# --- package ---------------------------------------------------------------
VER="$(sed -n 's/^version = "\(.*\)"/\1/p' "$TAURI/Cargo.toml" | head -1)"
OUT="$ROOT/build/linux"
PKG="$OUT/c-chat_${VER}_amd64"
rm -rf "$PKG"
mkdir -p "$PKG/DEBIAN" "$PKG/usr/bin" "$PKG/usr/share/applications" \
  "$PKG/usr/share/icons/hicolor/128x128/apps"
install -m 755 "$BIN" "$PKG/usr/bin/c-chat"
install -m 644 "$TAURI/icons/128x128.png" "$PKG/usr/share/icons/hicolor/128x128/apps/c-chat.png"

cat > "$PKG/usr/share/applications/c-chat.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=C-Chat
Comment=Peer-to-peer chat
Exec=c-chat
Icon=c-chat
Terminal=false
Categories=Network;Chat;
EOF

SIZE="$(du -sk "$PKG" | cut -f1)"
cat > "$PKG/DEBIAN/control" <<EOF
Package: c-chat
Version: $VER
Section: net
Priority: optional
Architecture: amd64
Installed-Size: $SIZE
Maintainer: C-Space <dev@c-space.local>
Depends: libwebkit2gtk-4.1-0, libgtk-3-0
Description: C-Chat - peer-to-peer desktop chat
 Direct and group chat over QUIC with end-to-end encryption,
 local-first history and a plugin platform.
EOF

dpkg-deb --build --root-owner-group "$PKG" "$OUT/c-chat_${VER}_amd64.deb"
echo "binary: $BIN"
echo "deb:    $OUT/c-chat_${VER}_amd64.deb"
