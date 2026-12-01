#!/bin/bash
# A0 diagnostic (2026-11-19): frontend double-build determinism probe for c-chat.
# Answers one question: is `npm ci && npm run build` byte-reproducible on the
# same machine right now? Evidence feeds REPRO_AUDIT.md. Research-only script.
set -u
cd /home/z/my-project/c-chat || exit 2

echo "== env: node=$(node -v) npm=$(npm -v) TAURI_DEBUG=${TAURI_DEBUG:-<unset>}"

if [ ! -d node_modules/vite ]; then
  echo "== npm ci (fresh install from package-lock.json)"
  npm ci --no-audit --no-fund || exit 3
  node node_modules/esbuild/install.js && echo "esbuild: ok"
fi
echo "== versions: vite=$(node -p "require('vite/package.json').version") \
esbuild=$(node -p "require('esbuild/package.json').version") \
typescript=$(node -p "require('typescript/package.json').version")"

rm -rf /tmp/fe-a /tmp/fe-b

echo "== build A"
npm run build >/tmp/fe-a.log 2>&1 || { tail -20 /tmp/fe-a.log; exit 4; }
cp -r dist /tmp/fe-a

echo "== build B (same env, second run)"
npm run build >/tmp/fe-b.log 2>&1 || { tail -20 /tmp/fe-b.log; exit 5; }
cp -r dist /tmp/fe-b

hash_tree() { (cd "$1" && find . -type f | sort | xargs sha256sum | sha256sum | cut -d' ' -f1); }
A=$(hash_tree /tmp/fe-a); B=$(hash_tree /tmp/fe-b)
echo "== tree hash A: $A"
echo "== tree hash B: $B"
echo "== files: A=$(find /tmp/fe-a -type f | wc -l)  B=$(find /tmp/fe-b -type f | wc -l)"

if diff -rq /tmp/fe-a /tmp/fe-b >/dev/null 2>&1; then
  echo "FRONTEND_DOUBLE_BUILD_IDENTICAL"
else
  echo "FRONTEND_DOUBLE_BUILD_DIFFERS"
  diff -rq /tmp/fe-a /tmp/fe-b | head -20
fi
echo "-- dist file list --"
(cd /tmp/fe-a && find . -type f | sort)
