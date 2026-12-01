#!/bin/bash
# Rootless GTK/WebKit sysroot for `cargo check` on the C-Chat sandbox.
#
# The sandbox has no root/sudo and its base image lacks GTK3/WebKit2GTK dev
# packages. cargo check never links, so only pkg-config .pc metadata matters:
# download the dev .debs (user-writable apt state), extract them into a local
# sysroot and point PKG_CONFIG_PATH at it. Re-run any time the sandbox resets.
set -e

SR=/tmp/sysroot
mkdir -p /tmp/aptlists/partial /tmp/aptetc/sources.list.d /tmp/aptcache/archives/partial /tmp/debs "$SR"
echo 'deb http://deb.debian.org/debian trixie main
 deb http://deb.debian.org/debian trixie-updates main
deb http://security.debian.org/debian-security trixie-security main' > /tmp/aptetc/sources.list
sed -i ':a;N;$!ba;s/\n /\n/g' /tmp/aptetc/sources.list

APT_OPTS="-o Dir::Etc::sourcelist=/tmp/aptetc/sources.list \
  -o Dir::Etc::sourceparts=/tmp/aptetc/sources.list.d \
  -o Dir::State::lists=/tmp/aptlists \
  -o Dir::Cache=/tmp/aptcache \
  -o APT::Get::List-Cleanup=0"

echo '== apt update (rootless state) =='
apt-get $APT_OPTS update -qq

echo '== download dev packages =='
cd /tmp/debs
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
MISSING=0
for p in $PKGS; do
  if ! apt-get $APT_OPTS download "$p" > /dev/null 2>&1; then
    echo "MISS: $p"
    MISSING=1
  fi
done
ls *.deb 2>/dev/null | wc -l | xargs echo 'downloaded debs:'

echo '== extract into sysroot =='
shopt -s nullglob
for f in *.deb; do dpkg -x "$f" "$SR"; done
echo "extracted $(ls *.deb | wc -l) debs into $SR"

echo '== post-fix: Debian trixie renamed soup-3.0.pc =='
ln -sf libsoup-3.0.pc "$SR/usr/lib/x86_64-linux-gnu/pkgconfig/soup-3.0.pc"

# System already ships glib/gdk-pixbuf .pc files — keep them on the path.
export PKG_CONFIG_PATH="$SR/usr/lib/x86_64-linux-gnu/pkgconfig:$SR/usr/lib/pkgconfig:$SR/usr/share/pkgconfig:/usr/lib/x86_64-linux-gnu/pkgconfig:/usr/share/pkgconfig"

echo '== smoke test =='
pkg-config --modversion gtk+-3.0 gdk-3.0 webkit2gtk-4.1 soup-3.0 javascriptcoregtk-4.1 wayland-client egl cloudproviders

echo 'PKG_CONFIG_PATH for cargo check:'
echo "$PKG_CONFIG_PATH"
