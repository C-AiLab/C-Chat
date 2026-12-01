#!/usr/bin/env bash
# b1-gtk-sysroot.sh — private GTK/webkit2gtk sysroot so `cargo test` runs on
# this no-root Linux sandbox (Tauri's Linux target needs webkit2gtk-4.1,
# soup-3.0, javascriptcoregtk-4.1, gtk-3, appindicator, rsvg, xdo).
#
# Pattern copied from scripts/setup_build_env.sh step_llvm: download .debs,
# dpkg -x into a private prefix, wire PKG_CONFIG_PATH / LD_LIBRARY_PATH.
# Unlike llvm (pinned exact filenames for reproducibility) this test sysroot
# just takes the mirror's current trixie versions — it never ships in the
# product.
#
# Uses a private apt state dir + the USTC mirror (deb.debian.org crawls from
# this sandbox; CCHAT_DEB_MIRROR overrides, cf. setup_build_env.sh).
# Idempotent: re-running only downloads what is missing.
set -e
S="$HOME/.cchat-gtk-sysroot"
D="$HOME/.cchat-gtk-debs"
MIRROR="${CCHAT_DEB_MIRROR:-https://mirrors.ustc.edu.cn}"
mkdir -p "$S" "$D" "$D/apt-lists" "$D/apt-cache/partial"

cat > "$D/mirror.list" <<EOF
deb [trusted=yes] $MIRROR/debian trixie main
deb [trusted=yes] $MIRROR/debian trixie-updates main
deb [trusted=yes] $MIRROR/debian-security trixie-security main
EOF

APT_OPTS=(
  -o Dir::Etc::sourcelist="$D/mirror.list"
  -o Dir::Etc::sourceparts=-
  -o Dir::State::lists="$D/apt-lists"
  -o Dir::Cache="$D/apt-cache"
  -o APT::Get::AllowUnauthenticated=true
  -o Acquire::Retries=3
)

SEEDS="libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev libayatana-appindicator3-dev libxdo-dev librsvg2-dev libssl-dev libglib2.0-dev"

cd "$D"

if [ ! -s apt-lists/*Packages* ] 2>/dev/null || [ ! -e .lists-updated ]; then
  echo "[gtk-sysroot] updating package lists from $MIRROR ..."
  apt-get "${APT_OPTS[@]}" update -o Acquire::Languages=none >/dev/null 2>&1 || true
  touch .lists-updated
fi

# 1. dependency closure of the seeds (package names only, deps are indented)
apt-cache "${APT_OPTS[@]}" depends --recurse --no-recommends --no-suggests \
  --no-conflicts --no-breaks --no-replaces --no-enhances $SEEDS 2>/dev/null \
  | grep -E '^[A-Za-z0-9]' | sed 's/[<|].*//' | tr -d ' ' | sort -u > pkgs.all

# 2. keep only what is NOT already installed and has an amd64/all binary
: > pkgs.need
while read -r p; do
  [ -n "$p" ] || continue
  if dpkg-query -W -f='${db:Status-Abbrev}' "$p" 2>/dev/null | grep -q '^ii'; then
    continue
  fi
  if apt-cache "${APT_OPTS[@]}" show "$p" 2>/dev/null | grep -qE '^Architecture: (amd64|all)'; then
    echo "$p" >> pkgs.need
  fi
done < pkgs.all

echo "[gtk-sysroot] $(wc -l < pkgs.need) packages to fetch (of $(wc -l < pkgs.all) in closure)"

# 3. download missing ones (skip ones we already have a .deb for)
: > misses.txt
while read -r p; do
  [ -n "$p" ] || continue
  if ls "${p}"_*.deb >/dev/null 2>&1; then continue; fi
  apt-get "${APT_OPTS[@]}" download "$p" >/dev/null 2>>download.err \
    || echo "$p" >> misses.txt
done < pkgs.need
miss=$(wc -l < misses.txt)
[ "$miss" -gt 0 ] && echo "[gtk-sysroot] WARN: $miss packages unavailable: $(head -5 misses.txt | tr '\n' ' ')"

# 4. extract every deb (re-entrant)
n=0
for f in *.deb; do
  dpkg -x "$f" "$S" && n=$((n+1))
done
echo "[gtk-sysroot] extracted $n debs into $S"

# 5. verify the pc files the tauri build actually asks for
export PKG_CONFIG_PATH="$S/usr/lib/x86_64-linux-gnu/pkgconfig:$S/usr/lib/pkgconfig:$S/usr/share/pkgconfig:${PKG_CONFIG_PATH:-}"
ok=1
for pc in gdk-3.0 gtk+-3.0 webkit2gtk-4.1 soup-3.0 javascriptcoregtk-4.1 ayatana-appindicator3-0.1 rsvg-2.0 xdo; do
  if pkg-config --exists "$pc" 2>/dev/null; then
    echo "[gtk-sysroot] ok: $pc $(pkg-config --modversion $pc)"
  else
    echo "[gtk-sysroot] MISSING: $pc"
    ok=0
  fi
done
[ "$ok" = 1 ] && echo "[gtk-sysroot] READY" || { echo "[gtk-sysroot] incomplete (see misses.txt)"; exit 2; }
