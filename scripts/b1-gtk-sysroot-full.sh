#!/usr/bin/env bash
# b1-gtk-sysroot-full.sh — make the private GTK sysroot SELF-CONTAINED:
# download the full dependency closure (including packages already installed
# system-wide) and extract everything, then build with
# PKG_CONFIG_SYSROOT_DIR=$sysroot so every -L/-I path resolves inside it.
# This avoids the dev-symlink → system-runtime mismatch (libgdk-3.so lives
# in the sysroot but libgdk-3.so.0 only on the system, etc.).
set -e
S="$HOME/.cchat-gtk-sysroot"
D="$HOME/.cchat-gtk-debs"
MIRROR="${CCHAT_DEB_MIRROR:-https://mirrors.ustc.edu.cn}"
mkdir -p "$S" "$D/apt-lists" "$D/apt-cache/partial"
cd "$D"

APT_OPTS=(
  -o Dir::Etc::sourcelist="$D/mirror.list"
  -o Dir::Etc::sourceparts=-
  -o Dir::State::lists="$D/apt-lists"
  -o Dir::Cache="$D/apt-cache"
  -o APT::Get::AllowUnauthenticated=true
  -o Acquire::Retries=3
)
[ -f mirror.list ] || { cat > mirror.list <<EOF
deb [trusted=yes] $MIRROR/debian trixie main
deb [trusted=yes] $MIRROR/debian trixie-updates main
deb [trusted=yes] $MIRROR/debian-security trixie-security main
EOF
}

SEEDS="libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev libayatana-appindicator3-dev libxdo-dev librsvg2-dev libssl-dev libglib2.0-dev"

apt-cache "${APT_OPTS[@]}" depends --recurse --no-recommends --no-suggests \
  --no-conflicts --no-breaks --no-replaces --no-enhances $SEEDS 2>/dev/null \
  | grep -E '^[A-Za-z0-9]' | sed 's/[<|].*//' | tr -d ' ' | sort -u > pkgs.all

echo "[gtk-full] closure: $(wc -l < pkgs.all) packages"
: > misses.txt
while read -r p; do
  [ -n "$p" ] || continue
  if ls "${p}"_*.deb >/dev/null 2>&1; then continue; fi
  apt-get "${APT_OPTS[@]}" download "$p" >/dev/null 2>>download.err || echo "$p" >> misses.txt
done < pkgs.all
echo "[gtk-full] download misses: $(wc -l < misses.txt)"

n=0
for f in *.deb; do dpkg -x "$f" "$S" 2>/dev/null && n=$((n+1)); done
echo "[gtk-full] extracted $n debs into $S"

# Debian names the file libsoup-3.0.pc while consumers ask for soup-3.0.
ln -sf libsoup-3.0.pc "$S/usr/lib/x86_64-linux-gnu/pkgconfig/soup-3.0.pc"

export PKG_CONFIG_PATH="$S/usr/lib/x86_64-linux-gnu/pkgconfig:$S/usr/lib/pkgconfig:$S/usr/share/pkgconfig"
export PKG_CONFIG_SYSROOT_DIR="$S"
ok=1
for pc in gdk-3.0 gtk+-3.0 webkit2gtk-4.1 soup-3.0 javascriptcoregtk-4.1 glib-2.0 gio-2.0 atk librsvg-2.0 ayatana-appindicator3-0.1; do
  if pkg-config --exists "$pc" 2>/dev/null; then
    echo "[gtk-full] ok: $pc $(pkg-config --modversion $pc)"
  else
    echo "[gtk-full] MISSING: $pc"; ok=0
  fi
done
# prove the .so chain resolves inside the sysroot (linker view)
for lib in gdk-3 atk-1.0 webkit2gtk-4.1 soup-3.0 javascriptcoregtk-4.1 gtk-3; do
  if [ -e "$S/usr/lib/x86_64-linux-gnu/lib${lib}.so" ]; then
    echo "[gtk-full] so ok: lib${lib}.so"
  else
    echo "[gtk-full] so MISSING: lib${lib}.so"; ok=0
  fi
done
[ "$ok" = 1 ] && echo "[gtk-full] READY" || exit 2
