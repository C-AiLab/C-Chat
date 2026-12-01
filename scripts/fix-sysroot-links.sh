#!/bin/bash
# Repair dangling dev symlinks in the persistent sysroot.
#
# `apt-get install --print-uris` skips runtime packages that are ALREADY
# installed on the host (the sandbox has the runtime .so.0 files but not the
# -dev symlinks), so dpkg -x of the -dev packages leaves symlinks whose
# targets never land in the sysroot. For every dangling `*.so -> *.so.N`
# link under the sysroot, retarget it at the matching runtime library on the
# host (absolute link). Idempotent; safe to re-run after every deb top-up.
set -u
SYS=/home/z/my-project/build-cache/sysroot
fixed=0
dangling=0
for dir in "$SYS/usr/lib/x86_64-linux-gnu" "$SYS/usr/lib"; do
  [ -d "$dir" ] || continue
  for link in "$dir"/*.so; do
    [ -L "$link" ] || continue
    if [ -e "$link" ]; then continue; fi   # not dangling
    dangling=$((dangling+1))
    base="$(readlink "$link")"
    for cand in "/usr/lib/x86_64-linux-gnu/$base" "/usr/lib/$base" "$dir/$base"; do
      if [ -e "$cand" ]; then
        ln -sf "$cand" "$link"
        fixed=$((fixed+1))
        break
      fi
    done
  done
done
echo "fix-sysroot-links: $dangling dangling, $fixed retargeted at host runtime libs"
