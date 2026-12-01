#!/bin/bash
# Persistent-zone sysroot rebuild (survives sandbox reclaims).
# Same flow as rebuild-sysroot.sh but every artifact lands under
# /home/z/my-project/build-cache/ — pair with rust-env-persist.sh.
#   --download-only | --extract | (default) both
set -u
BC=/home/z/my-project/build-cache
DEBS="$BC/debs"
SYSROOT="$BC/sysroot"
MODE="--all"
LIST=""
for arg in "$@"; do
  case "$arg" in
    --download-only|--extract|--all) MODE="$arg" ;;
    *) LIST="$arg" ;;
  esac
done
[ -n "$LIST" ] || LIST=/home/z/my-project/scripts/pkglist-deb13.txt
mkdir -p "$DEBS" "$SYSROOT" "$BC/tmp"
cd "$DEBS" || exit 1

# Reuse the big webkit runtime debs kept in the project dir if present.
for f in /home/z/my-project/libwebkit2gtk-4.1-0_2.54.0-1~deb13u3_amd64.deb /home/z/my-project/jscore0.deb; do
  [ -f "$f" ] && cp -n "$f" . 2>/dev/null || true
done

if [ "$MODE" != "--extract" ]; then
  NEED_FILE="$BC/tmp/pkglist-remaining.txt"
  : > "$NEED_FILE"
  while read -r pkg; do
    [ -z "$pkg" ] && continue
    case "$pkg" in \#*) continue ;; esac
    if ls -- "${pkg}"_*.deb >/dev/null 2>&1; then continue; fi
    echo "$pkg" >> "$NEED_FILE"
  done < "$LIST"
  TOTAL=$(wc -l < "$NEED_FILE")
  echo "still to download: $TOTAL"
  if [ "$TOTAL" -gt 0 ]; then
    CHUNK=50
    rm -f "$BC/tmp/pkgchunk."*
    split -l "$CHUNK" "$NEED_FILE" "$BC/tmp/pkgchunk."
    for chunk in "$BC/tmp/pkgchunk."*; do
      # shellcheck disable=SC2046
      apt download $(cat "$chunk") >> "$BC/tmp/debs-download.log" 2>&1 \
        || echo "FAILED chunk: $chunk" >> "$BC/tmp/debs-failed.txt"
      echo "downloaded: $(ls ./*.deb 2>/dev/null | wc -l) debs"
    done
    rm -f "$BC/tmp/pkgchunk."*
  fi
fi

if [ "$MODE" = "--download-only" ]; then
  echo "DOWNLOAD_PHASE_DONE"
  exit 0
fi

for f in ./*.deb; do
  [ -e "$f" ] || continue
  dpkg-deb -x "$f" "$SYSROOT" 2>>"$BC/tmp/debs-extract.log" || echo "EXTRACT_FAILED: $f" >> "$BC/tmp/debs-failed.txt"
done

# Repair dangling dev symlinks with real files from the system lib dirs.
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
done < <(find "$SYSROOT/usr/lib" -type l -print0 2>/dev/null)
echo "dangling symlinks repaired: $fixed"
echo "sysroot rebuilt at $SYSROOT"
ls "$SYSROOT/usr/lib/x86_64-linux-gnu/pkgconfig/" 2>/dev/null | wc -l
echo "SYSROOT_DONE"
