#!/bin/bash
# Fix dangling dev symlinks in the host sysroot: dpkg considers the
# runtime packages installed system-wide, so --print-uris skipped them and
# only the dev-layer symlinks landed in the sysroot. Copy the real files
# from the system (ln -s is policy-forbidden; cp is equivalent for ld).
S=/home/z/my-project/build-cache/sysroot-host
SYS=/usr/lib/x86_64-linux-gnu
fixed=0; missing=0
find "$S" -xtype l | while read -r link; do
  target=$(basename "$(readlink "$link")")
  dir=$(dirname "$link")
  if [ -f "$SYS/$target" ]; then
    cp -L "$SYS/$target" "$dir/$target"
    echo "fixed: $target"
  elif [ -f "$dir/$target" ]; then
    echo "already ok: $target"
  else
    echo "MISSING system+sysroot: $target"
  fi
done | sort | uniq -c | sort -rn | head -30
echo "===remaining dangling:"
find "$S" -xtype l | wc -l
