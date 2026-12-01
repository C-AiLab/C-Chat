#!/bin/bash
# Rebuild ~/sysroot from the saved package list (no sudo).
# Extracts every .deb into ~/sysroot/root, then repairs dangling dev
# symlinks by copying real files from the system /usr/lib dir.
#
# Modes (the sandbox kills background processes, so run foreground in
# resumable chunks):
#   --download-only  just fetch missing debs (resumable, skips existing)
#   --extract        extract all debs + repair symlinks (run when downloads done)
#   (default)         download, then extract
set -u
MODE="--all"
LIST=""
for arg in "$@"; do
  case "$arg" in
    --download-only|--extract|--all) MODE="$arg" ;;
    *) LIST="$arg" ;;
  esac
done
[ -n "$LIST" ] || LIST=/tmp/pkglist.txt
[ -f "$LIST" ] || LIST=/home/z/my-project/scripts/pkglist-deb13.txt
mkdir -p /tmp/debs ~/sysroot/root
cd /tmp/debs || exit 1

# Reuse the big webkit runtime deb kept in the project dir if present.
if [ -f /home/z/my-project/libwebkit2gtk-4.1-0_2.54.0-1~deb13u3_amd64.deb ]; then
  cp -n /home/z/my-project/libwebkit2gtk-4.1-0_2.54.0-1~deb13u3_amd64.deb . 2>/dev/null || true
fi
if [ -f /home/z/my-project/jscore0.deb ]; then
  cp -n /home/z/my-project/jscore0.deb . 2>/dev/null || true
fi

if [ "$MODE" != "--extract" ]; then
  NEED_FILE=/tmp/pkglist-remaining.txt
  : > "$NEED_FILE"
  while read -r pkg; do
    [ -z "$pkg" ] && continue
    if ls -- "${pkg}"_*.deb >/dev/null 2>&1; then continue; fi
    echo "$pkg" >> "$NEED_FILE"
  done < "$LIST"
  TOTAL=$(wc -l < "$NEED_FILE")
  echo "still to download: $TOTAL"
  if [ "$TOTAL" -gt 0 ]; then
    CHUNK=50
    rm -f /tmp/pkgchunk.*
    split -l "$CHUNK" "$NEED_FILE" /tmp/pkgchunk.
    for chunk in /tmp/pkgchunk.*; do
      # shellcheck disable=SC2046
      apt download $(cat "$chunk") >> /tmp/debs-download.log 2>&1 \
        || echo "FAILED chunk: $chunk" >> /tmp/debs-failed.txt
      echo "downloaded: $(ls *.deb 2>/dev/null | wc -l) debs"
    done
    rm -f /tmp/pkgchunk.*
  fi
fi

if [ "$MODE" = "--download-only" ]; then
  echo "DOWNLOAD_PHASE_DONE"
  exit 0
fi

for f in *.deb; do
  [ -e "$f" ] || continue
  dpkg-deb -x "$f" ~/sysroot/root 2>>/tmp/debs-extract.log || echo "EXTRACT_FAILED: $f" >> /tmp/debs-failed.txt
done

# Repair dangling symlinks (dev packages ship .so -> versioned-lib links).
fixed=0
while IFS= read -r -d '' lnk; do
  tgt=$(readlink "$lnk")
  [ -z "$tgt" ] && continue
  if [ ! -e "$lnk" ]; then
    name=$(basename "$tgt")
    [ -z "$name" ] && continue
    src=$(ls "/usr/lib/x86_64-linux-gnu/$name" 2>/dev/null || ls "/usr/lib/$name" 2>/dev/null || true)
    if [ -n "$src" ]; then
      rm -f "$lnk"
      cp -L "$src" "$lnk"
      fixed=$((fixed+1))
    fi
  fi
done < <(find ~/sysroot/root/usr/lib -type l -print0 2>/dev/null)
echo "dangling symlinks repaired: $fixed"

echo "sysroot rebuilt at ~/sysroot/root"
ls ~/sysroot/root/usr/lib/x86_64-linux-gnu/pkgconfig/ 2>/dev/null | wc -l
echo "SYSROOT_DONE"
