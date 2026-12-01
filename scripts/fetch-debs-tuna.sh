#!/bin/bash
# Download .debs directly from the TUNA mirror (much faster than apt download
# in this sandbox). Verifies each file size against the apt metadata.
# Usage: bash fetch-debs-tuna.sh pkg1 pkg2 ...   (missing ones are skipped)
cd /tmp/debs || exit 1
MIRROR="https://mirrors.tuna.tsinghua.edu.cn/debian"
MIRROR_SEC="https://mirrors.tuna.tsinghua.edu.cn/debian-security"
for p in "$@"; do
  if ls -- "${p}"_*.deb >/dev/null 2>&1; then continue; fi
  META=$(apt-cache show "$p" 2>/dev/null | grep -m1 -E "^Filename:" | awk '{print $2}')
  if [ -z "$META" ]; then echo "NO_META: $p"; continue; fi
  if [[ "$META" == pool/updates/* ]]; then BASE="$MIRROR_SEC"; else BASE="$MIRROR"; fi
  OUT="/tmp/debs/$(basename "$META")"
  curl -sSfL --retry 2 -o "$OUT.tmp" "$BASE/$META" || { echo "DL_FAIL: $p"; rm -f "$OUT.tmp"; continue; }
  EXPECT=$(apt-cache show "$p" 2>/dev/null | grep -m1 -E "^Size:" | awk '{print $2}')
  GOT=$(stat -c%s "$OUT.tmp")
  if [ -n "$EXPECT" ] && [ "$GOT" != "$EXPECT" ]; then
    echo "SIZE_FAIL: $p ($GOT != $EXPECT)"; rm -f "$OUT.tmp"; continue
  fi
  mv "$OUT.tmp" "$OUT"
  echo "OK: $p ($(numfmt --to=iec "$GOT" 2>/dev/null || echo "$GOT") )"
done
echo "TOTAL_DEBS: $(ls *.deb | wc -l)"
