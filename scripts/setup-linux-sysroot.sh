#!/bin/bash
# 把 GTK/WebKit 的开发包装进 ~/linux-sysroot，不需要 root 常驻、也不依赖系统层
# 是否保留这些包。适合「每次执行系统层都会重置」的云容器，或者不想动宿主机的场合。
#
#   bash scripts/setup-linux-sysroot.sh
#   export PKG_CONFIG_SYSROOT_DIR=$HOME/linux-sysroot
#   export PKG_CONFIG_PATH=$HOME/linux-sysroot/usr/lib/x86_64-linux-gnu/pkgconfig:$HOME/linux-sysroot/usr/share/pkgconfig
#   export LIBRARY_PATH=$HOME/linux-sysroot/usr/lib/x86_64-linux-gnu:$HOME/linux-sysroot/lib/x86_64-linux-gnu
#   SKIP_APT=1 bash scripts/build-linux.sh
#
# 为什么还复制运行库：apt --download-only 只会下载「本机没装」的包，运行时库
# （libgtk-3.so.0 之类）已经在系统里，于是 sysroot 里的 .so 符号链接会悬空。
# 链接阶段按名字找库，悬空就等于没有，所以这里把同名文件从宿主补进 sysroot。
set -euo pipefail

SYSROOT="${SYSROOT:-$HOME/linux-sysroot}"
DEBS="${DEBS:-$HOME/linux-debs}"
PKGS=(
  libwebkit2gtk-4.1-dev
  libjavascriptcoregtk-4.1-dev
  libgtk-3-dev
  libsoup-3.0-dev
  libayatana-appindicator3-dev
  librsvg2-dev
  libxdo-dev
  libssl-dev
  pkg-config
)

mkdir -p "$DEBS" "$SYSROOT"

if [ "${SKIP_DOWNLOAD:-0}" != "1" ]; then
  # apt 的包列表在一次性容器里也会丢，所以 update 和 download 必须在同一次执行里
  sudo apt-get update -qq
  sudo apt-get install -y --no-install-recommends --download-only "${PKGS[@]}"
  sudo cp /var/cache/apt/archives/*.deb "$DEBS"/
fi

for d in "$DEBS"/*.deb; do
  dpkg-deb -x "$d" "$SYSROOT"
done

# 补运行库：sysroot 里悬空的 .so 指向的文件如果在宿主存在，就复制进来
python3 - "$SYSROOT" <<'PY'
import os, shutil, subprocess, sys

root = sys.argv[1]
host = "/usr/lib/x86_64-linux-gnu"
copied = 0
for _ in range(3):
    dangling = subprocess.run(["find", root, "-xtype", "l"], capture_output=True, text=True).stdout.split()
    if not dangling:
        break
    for link in dangling:
        target = os.path.basename(os.readlink(link))
        src = os.path.join(host, target)
        dst = os.path.join(os.path.dirname(link), target)
        if os.path.exists(src) and not os.path.exists(dst):
            shutil.copy2(src, dst)
            copied += 1
print(f"runtime libraries copied: {copied}")
PY

export PKG_CONFIG_SYSROOT_DIR="$SYSROOT"
export PKG_CONFIG_PATH="$SYSROOT/usr/lib/x86_64-linux-gnu/pkgconfig:$SYSROOT/usr/share/pkgconfig"
for m in webkit2gtk-4.1 javascriptcoregtk-4.1 gtk+-3.0 glib-2.0 libsoup-3.0 gdk-3.0; do
  printf '%-24s %s\n' "$m" "$(pkg-config --modversion "$m" 2>&1 | head -1)"
done
echo "sysroot ready: $SYSROOT"
