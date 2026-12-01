#!/bin/bash
# Frontend-only round: build inside the persistent zone (node_modules in the
# repo dir keeps getting reclaimed), copy dist back. Skips the rust side —
# use fe-test-round.sh for the full round.
set -e
FE=/home/z/my-project/build-cache/fe
REPO=/home/z/my-project/c-chat
mkdir -p "$FE"
rsync -a --delete --exclude node_modules --exclude dist --exclude src-tauri \
  --exclude .git --exclude plugins \
  "$REPO"/ "$FE"/
cd "$FE"
if [ ! -x node_modules/.bin/tsc ] || [ ! -x node_modules/.bin/vite ]; then
  npm install --no-audit --no-fund --loglevel=error
fi
npm run build
rm -rf "$REPO/dist"
cp -r "$FE/dist" "$REPO/dist"
echo "[fe] dist restored: $(ls "$REPO/dist" | tr '\n' ' ')"
