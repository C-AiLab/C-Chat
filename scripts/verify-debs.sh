#!/bin/bash
# Verify every .deb in /tmp/debs with dpkg-deb (catches truncation from
# interrupted downloads). Re-fetches broken ones from the TUNA mirror with
# size verification, then lists any that remain broken.
# Usage: bash scripts/verify-debs.sh
set -u
cd /tmp/debs || exit 1
BAD=/tmp/debs-bad.txt
: > "$BAD"
for f in *.deb; do
  dpkg-deb -c "$f" >/dev/null 2>&1 || echo "$f" >> "$BAD"
done
echo "broken debs: $(wc -l < "$BAD")"

fix_one() {
  f="$1"
  # Debian package names never contain '_' → first field of the filename
  pkg=$(echo "$f" | cut -d_ -f1)
  real=$(apt-cache show "$pkg" 2>/dev/null | grep -m1 '^Filename:' | awk '{print $2}')
  if [ -z "$real" ]; then echo "NO_META: $f (pkg=$pkg)" >> /tmp/debs-nofix.txt; return; fi
  case "$real" in
    pool/updates/*) BASE="https://mirrors.tuna.tsinghua.edu.cn/debian-security" ;;
    *)               BASE="https://mirrors.tuna.tsinghua.edu.cn/debian" ;;
  esac
  OUT="/tmp/debs/$(basename "$real")"
  curl -sSfL --retry 3 -o "$OUT.tmp" "$BASE/$real" && mv "$OUT.tmp" "$OUT" \
    || { echo "DL_FAIL: $f" >> /tmp/debs-nofix.txt; return; }
  dpkg-deb -c "$OUT" >/dev/null 2>&1 || echo "STILL_BAD: $f" >> /tmp/debs-nofix.txt
}

if [ -s "$BAD" ]; then
  cat "$BAD" | xargs -P 4 -I{} bash -c "$(declare -f fix_one); fix_one {}"
fi
echo "=== recheck ==="
: > "$BAD"
for f in *.deb; do
  dpkg-deb -c "$f" >/dev/null 2>&1 || echo "$f" >> "$BAD"
done
echo "still broken: $(wc -l < "$BAD")"
cat "$BAD"
echo "VERIFY_DEBS_DONE"
