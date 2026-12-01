#!/bin/bash
# Build the frontend INSIDE the persistent zone (node_modules in the repo
# dir keeps getting reclaimed between calls), copy dist back, then run the
# host test build in the SAME call — generate_context! only needs dist on
# disk at compile time.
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
# now the rust side, same call
exec bash /home/z/my-project/scripts/test-round.sh "$@"
