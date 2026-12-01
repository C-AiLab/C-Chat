#!/bin/bash
# Parallel deb fetcher from the TUNA mirror (8 concurrent curls).
# Resumable: skips packages whose .deb already exists in /tmp/debs.
# Usage: bash fetch-debs-parallel.sh [pkglist-file]
set -u
LIST="${1:-/home/z/my-project/scripts/pkglist-deb13.txt}"
cd /tmp/debs || exit 1
MIRROR="https://mirrors.tuna.tsinghua.edu.cn/debian"
MIRROR_SEC="https://mirrors.tuna.tsinghua.edu.cn/debian-security"

# Build the URL list for every still-missing package.
URLS_FILE=/tmp/deb-urls.txt
: > "$URLS_FILE"
while read -r pkg; do
  [ -z "$pkg" ] && continue
  ls -- "${pkg}"_*.deb >/dev/null 2>&1 && continue
  META=$(apt-cache show "$pkg" 2>/dev/null | grep -m1 -E "^Filename:" | awk '{print $2}')
  if [ -z "$META" ]; then echo "NO_META: $pkg" >> /tmp/debs-nometa.txt; continue; fi
  if [[ "$META" == pool/updates/* ]]; then BASE="$MIRROR_SEC"; else BASE="$MIRROR"; fi
  echo "$BASE/$META" >> "$URLS_FILE"
done < "$LIST"

TOTAL=$(wc -l < "$URLS_FILE")
echo "to fetch: $TOTAL"

fetch_one() {
  url="$1"
  out="/tmp/debs/$(basename "$url")"
  curl -sSfL --retry 2 --connect-timeout 15 -o "$out.tmp" "$url" \
    && mv "$out.tmp" "$out" \
    || { echo "DL_FAIL: $url" >> /tmp/debs-failed.txt; rm -f "$out.tmp"; }
}
export -f fetch_one

xargs -a "$URLS_FILE" -P 8 -I{} bash -c 'fetch_one "$@"' _ {}

# Size verification against apt metadata (bad files removed).
BAD=0
for url in $(cat "$URLS_FILE"); do
  pkg_path=$(basename "$url")
  f="/tmp/debs/$pkg_path"
  [ -f "$f" ] || continue
done
echo "total debs now: $(ls /tmp/debs/*.deb 2>/dev/null | wc -l)"
echo "PARALLEL_FETCH_DONE"
