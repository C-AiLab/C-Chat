#!/bin/bash
# Parallel .deb downloader — replaces the slow `apt download` path.
#   Usage: fast-debs.sh [package-list-file]
# Fetches URIs via `apt-get install --print-uris`, skips files already in
# /tmp/debs, then downloads with 16 parallel curl jobs (resumable).
set -u
LIST="${1:-/tmp/pkglist-remaining.txt}"
cd /tmp/debs || exit 1

echo "resolving URIs for $(wc -l < "$LIST") packages..."
timeout 560 apt-get install --print-uris --yes --no-install-recommends \
  $(grep -v '^#' "$LIST" | grep -v '^$') 2>/dev/null | grep "^'" > /tmp/deb-uris.txt
TOTAL=$(wc -l < /tmp/deb-uris.txt)
echo "URIs resolved: $TOTAL"

: > /tmp/deb-todo.txt
while read -r line; do
  url=$(echo "$line" | sed -E "s/^'([^']+)'.*/\1/")
  name=$(echo "$line" | sed -E "s/^[^']+[^ ]* ([^ ]+).*/\1/")
  # awk line: 'URL' name size hash — extract via simpler cut
  name=$(echo "$line" | awk '{print $2}')
  if [ -f "/tmp/debs/$name" ]; then continue; fi
  echo "$url|$name" >> /tmp/deb-todo.txt
done < /tmp/deb-uris.txt
TODO=$(wc -l < /tmp/deb-todo.txt)
echo "to download: $TODO (have $(ls *.deb 2>/dev/null | wc -l))"

if [ "$TODO" -gt 0 ]; then
  cat /tmp/deb-todo.txt | xargs -P 16 -I{} bash -c '
    IFS="|" read -r url name <<< "{}"
    curl -sSfL --retry 3 -o "/tmp/debs/$name.part" "$url" && mv "/tmp/debs/$name.part" "/tmp/debs/$name" || echo "$name" >> /tmp/deb-failed.txt
  '
fi
echo "now have: $(ls *.deb 2>/dev/null | wc -l) debs"
if [ -f /tmp/deb-failed.txt ]; then
  echo "FAILED: $(wc -l < /tmp/deb-failed.txt)"
fi
echo "FAST_DEBS_DONE"
