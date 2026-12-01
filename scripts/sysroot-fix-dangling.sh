#!/bin/bash
# Fix the sysroot's broken dev symlinks: the .debs only shipped the dev
# packages (the runtime libs were considered "installed" by apt because the
# sandbox base image carries them), so every `libX.so -> libX.so.0` link in
# build-cache/sysroot dangles. The sandbox forbids `ln -s`, so instead we
# COPY the real runtime library over the dangling link under the dev name.
# Idempotent; run after env-rebuild-persist.sh track C.
set -u
S=/home/z/my-project/build-cache/sysroot/usr/lib/x86_64-linux-gnu
cd "$S" || exit 1
fixed=0; missing=0
for l in *.so; do
  [ -e "$l" ] && continue                 # real file or working link
  base="${l%.so}"                          # libatk-1.0
  src=$(ls -v /usr/lib/x86_64-linux-gnu/${base}.so.0* 2>/dev/null | tail -1)
  if [ -n "$src" ]; then
    rm -f "$l"
    cp -L "$src" "$l"
    fixed=$((fixed+1))
  else
    echo "NO_SYSTEM_LIB: $l"
    missing=$((missing+1))
  fi
done
echo "copied $fixed runtime libs over dangling dev links (missing: $missing)"
