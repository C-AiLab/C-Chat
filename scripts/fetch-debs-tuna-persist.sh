#!/bin/bash
# Parallel TUNA-mirror deb fetch into the PERSISTENT zone (build-cache/debs).
# Resumable: existing <pkg>_*.deb files are skipped. Size-verified.
set -u
BC=/home/z/my-project/build-cache
DEBS="$BC/debs"
LIST=/home/z/my-project/scripts/pkglist-deb13.txt
MIRROR="https://mirrors.tuna.tsinghua.edu.cn/debian"
MIRROR_SEC="https://mirrors.tuna.tsinghua.edu.cn/debian-security"
mkdir -p "$DEBS"
cd "$DEBS" || exit 1

# Remaining packages (not yet present as <pkg>_*.deb).
: > "$BC/tmp/tuna-todo.txt"
while read -r p; do
  [ -z "$p" ] && continue
  case "$p" in \#*) continue ;; esac
  ls -- "${p}"_*.deb >/dev/null 2>&1 && continue
  echo "$p"
done < "$LIST" > "$BC/tmp/tuna-todo.txt"
echo "todo: $(wc -l < "$BC/tmp/tuna-todo.txt") (have $(ls ./*.deb 2>/dev/null | wc -l))"

# Resolve metadata serially (fast, local), download 12-way parallel.
: > "$BC/tmp/tuna-urls.txt"
while read -r p; do
  META=$(apt-cache show "$p" 2>/dev/null | grep -m1 -E "^Filename:" | awk '{print $2}')
  SIZE=$(apt-cache show "$p" 2>/dev/null | grep -m1 -E "^Size:" | awk '{print $2}')
  [ -z "$META" ] && { echo "NO_META $p" >> "$BC/tmp/tuna-failed.txt"; continue; }
  case "$META" in
    pool/updates/*) BASE="$MIRROR_SEC" ;;
    *) BASE="$MIRROR" ;;
  esac
  echo "$BASE/$META|$(basename "$META")|${SIZE:-0}"
done < "$BC/tmp/tuna-todo.txt" >> "$BC/tmp/tuna-urls.txt"

cat "$BC/tmp/tuna-urls.txt" | xargs -P 12 -I{} bash -c '
  IFS="|" read -r url name expect <<< "{}"
  [ -f "./$name" ] && exit 0
  if curl -sSfL --retry 3 --connect-timeout 15 -o "./$name.part" "$url"; then
    GOT=$(stat -c%s "./$name.part" 2>/dev/null || echo 0)
    if [ "$expect" != "0" ] && [ "$GOT" != "$expect" ]; then
      echo "SIZE_FAIL $name ($GOT != $expect)"; rm -f "./$name.part"
    else
      mv "./$name.part" "./$name"
    fi
  else
    echo "DL_FAIL $name"; rm -f "./$name.part"
  fi
'
echo "now have: $(ls ./*.deb 2>/dev/null | wc -l) debs"
[ -f "$BC/tmp/tuna-failed.txt" ] && echo "meta fails: $(wc -l < "$BC/tmp/tuna-failed.txt")"
echo "TUNA_FETCH_DONE"
