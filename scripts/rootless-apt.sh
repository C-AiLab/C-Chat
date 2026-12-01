#!/bin/bash
# Rootless apt: user-zone lists + USTC mirror, then print .deb URIs for the
# tauri Linux dev stack (dpkg-deb -x into a user sysroot needs no root).
set -e
APTROOT=/home/z/my-project/build-cache/apt
SYSROOT=/home/z/my-project/build-cache/sysroot-host
mkdir -p "$APTROOT/lists/partial" "$APTROOT/cache/archives/partial" "$SYSROOT"
cat > "$APTROOT/sources.list" <<'EOF'
deb [trusted=yes] https://mirrors.ustc.edu.cn/debian trixie main
deb [trusted=yes] https://mirrors.ustc.edu.cn/debian trixie-updates main
deb [trusted=yes] https://mirrors.ustc.edu.cn/debian-security trixie-security main
EOF
AOPTS="-o Dir::Etc::SourceList=$APTROOT/sources.list -o Dir::State::Lists=$APTROOT/lists -o Dir::Cache=$APTROOT/cache -o Dir::Etc::SourceParts=- -o APT::Get::List-Cleanup=0"
case "${1:-}" in
  update)
    exec apt-get $AOPTS update ;;
  uris)
    exec apt-get $AOPTS install --print-uris -y "${@:2}" ;;
  fetch)  # fetch <pkg...>: download + extract into $SYSROOT
    shift
    cd "$APTROOT"
    mkdir -p "$APTROOT/debs"
    apt-get $AOPTS install --print-uris -y "$@" | grep -E "^'" | sed -E "s/^'([^']+)' .*/\1/" > urls.txt
    echo "URLs: $(wc -l < urls.txt)"
    while read -r u; do
      f=$(basename "$u")
      if [ -s "debs/$f" ]; then echo "cached: $f"; continue; fi
      echo "GET $f"
      curl -fsSL --retry 3 -o "debs/$f.new" "$u" && mv "debs/$f.new" "debs/$f" || { rm -f "debs/$f.new"; echo "FAIL $u"; }
    done < urls.txt
    for d in debs/*.deb; do
      dpkg-deb -x "$d" "$SYSROOT" && echo "extracted: $(basename "$d")"
    done
    echo "sysroot: $SYSROOT"
    ;;
  *)
    echo "usage: $0 update | uris <pkg..> | fetch <pkg..>" ;;
esac
