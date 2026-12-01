#!/bin/bash
# Host-side test build runner (multi-round friendly):
# the sandbox reclaims background processes between calls, so each call
# runs cargo in the FOREGROUND and lets incremental compilation resume.
# Env comes from the persistent build-cache zone (survives resets).
source /home/z/my-project/scripts/host-sysroot-env.sh
cd /home/z/my-project/c-chat/src-tauri || exit 1
# $1 = test filter (optional); --lib skips integration-test binaries.
exec cargo test --bin main ${1:+-- "$1" --nocapture}
