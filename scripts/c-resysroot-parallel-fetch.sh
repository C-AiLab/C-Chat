#!/bin/bash
# Parallel-fetch the REMAINING sysroot debs into ~/.cchat-gtk-debs.
# Resumable; skips files already present. Uses the private apt lists
# (populated against the USTC mirror by b1-gtk-sysroot-full.sh's update).
set -u
D="$HOME/.cchat-gtk-debs"
MIRROR="https://mirrors.ustc.edu.cn/debian"
MIRROR_SEC="https://mirrors.ustc.edu.cn/debian-security"
APT_OPTS=(-o Dir::Etc::sourcelist="$D/mirror.list" -o Dir::Etc::sourceparts=-
  -o Dir::State::lists="$D/apt-lists" -o Dir::Cache="$D/apt-cache"
  -o APT::Get::AllowUnauthenticated=true)

cd "$D" || exit 1
URLS="$D/remaining-urls.txt"
: > "$URLS"
while read -r pkg; do
  [ -z "$pkg" ] && continue
  ls -- "${pkg}"_*.deb >/dev/null 2>&1 && continue
  META=$(apt-cache "${APT_OPTS[@]}" show "$pkg" 2>/dev/null | grep -m1 -E "^Filename:" | awk '{print $2}')
  if [ -z "$META" ]; then echo "NO_META: $pkg" >&2; continue; fi
  if [[ "$META" == pool/updates/* ]]; then BASE="$MIRROR_SEC"; else BASE="$MIRROR"; fi
  echo "$BASE/$META" >> "$URLS"
done < "$D/pkgs.all"

echo "remaining to fetch: $(wc -l < "$URLS")"
xargs -a "$URLS" -P 12 -n 1 curl -sSfL --retry 3 -O
echo "done; debs now: $(ls "$D"/*.deb 2>/dev/null | wc -l)"
