#!/bin/bash
# Parallel sysroot deb fetch, v2: per-chunk `apt-get install --print-uris`
# (the full 509-name set breaks the resolver, small chunks resolve fine),
# dedupe by filename, then 16-way parallel curl. Resumable at every step.
set -u
LIST=/tmp/pkglist-remaining.txt
cd /tmp/debs || exit 1

CHUNK=40
if [ -s /tmp/deb-uris.txt ]; then
  echo "reusing resolved URIs: $(wc -l < /tmp/deb-uris.txt) lines"
else
  rm -f /tmp/pkgchunk.*
  split -l "$CHUNK" "$LIST" /tmp/pkgchunk.

  : > /tmp/deb-uris.txt
  for chunk in /tmp/pkgchunk.*; do
    NAMES=$(grep -v '^#' "$chunk" | grep -v '^$' | tr '\n' ' ')
    [ -z "$NAMES" ] && continue
    apt-get install --print-uris --yes --no-install-recommends $NAMES 2>/dev/null \
      | grep "^'" >> /tmp/deb-uris.txt \
      || echo "CHUNK_URI_FAIL: $chunk" >> /tmp/debs-failed.txt
  done
fi
echo "uri lines: $(wc -l < /tmp/deb-uris.txt)"

# Dedupe by deb filename, skip files we already have.
: > /tmp/deb-todo.txt
awk '{print $2}' /tmp/deb-uris.txt | sort -u | while read -r name; do
  [ -f "/tmp/debs/$name" ] && continue
  grep -m1 "' [^ ]* $name " /tmp/deb-uris.txt 2>/dev/null | head -1 \
    | sed -E "s/^'([^']+)'.*/\1/" | sed "s|^|$name|" >> /dev/null 2>&1 || true
  url=$(grep -m1 "^[^ ]* [^ ]* $name " /tmp/deb-uris.txt | sed -E "s/^'([^']+)'.*/\1/")
  [ -n "$url" ] && echo "$url|$name" >> /tmp/deb-todo.txt
done
# The awk line-shape above is fragile; rebuild todo purely from grep on the raw file.
: > /tmp/deb-todo.txt
while read -r line; do
  url=$(echo "$line" | sed -E "s/^'([^']+)'.*/\1/")
  name=$(echo "$line" | awk '{print $2}')
  [ -f "/tmp/debs/$name" ] && continue
  echo "$url|$name"
done < <(sort -u -k2,2 /tmp/deb-uris.txt) > /tmp/deb-todo.txt

TODO=$(wc -l < /tmp/deb-todo.txt)
echo "to download: $TODO (have $(ls *.deb 2>/dev/null | wc -l))"

if [ "$TODO" -gt 0 ]; then
  cat /tmp/deb-todo.txt | xargs -P 16 -I{} bash -c '
    IFS="|" read -r url name <<< "{}"
    curl -sSfL --retry 3 -o "/tmp/debs/$name.part" "$url" && mv "/tmp/debs/$name.part" "/tmp/debs/$name" || echo "$name" >> /tmp/deb-failed.txt
  '
fi
echo "now have: $(ls *.deb 2>/dev/null | wc -l) debs"
[ -f /tmp/deb-failed.txt ] && echo "FAILED: $(wc -l < /tmp/deb-failed.txt): $(head -5 /tmp/deb-failed.txt | tr '\n' ' ')"
echo "PARALLEL_DEBS_V2_DONE"
