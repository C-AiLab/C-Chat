#!/usr/bin/env bash
# repro_verify.sh — verify that the official/released exe is reproducible (A3).
#
#   scripts/repro_verify.sh <reference.exe> [--resume]
#
# Flow:
#   1. SHA-256 the reference (the released artifact you want to verify).
#   2. Rebuild locally from THIS source tree via scripts/repro_build.sh —
#      ALWAYS a full clean rebuild. There is deliberately NO skip-the-rebuild
#      option (the former --reuse-local was removed in A3.1): the point of
#      verification is proving the recipe reproduces the bytes, so an
#      already-present local exe is never trusted as the "local" side.
#      --resume only continues an interrupted round (cargo reuses
#      byte-identical prior outputs — recovery, not a shortcut).
#   3. Compare hashes. On mismatch, print an attribution report: PE
#      timestamp, differing byte ranges mapped to PE sections, strings
#      present in only one build, registry-flavor counts, CV-GUID state —
#      i.e. the known failure modes from REPRO_AUDIT.md, named on sight.
#   4. HARD PATH-RESIDUE ASSERTIONS on the local rebuild (the reference may
#      legitimately predate remapping — v0.9.0 does): no '/home/' paths, no
#      '/tmp/' paths, no build-machine workspace path, no 'build-cache'.
#      Any hit = FAIL, with the offending strings printed.
#   5. Verdict + attribution + recipe version; the LAST stdout line is
#      machine-readable: REPRO_VERIFY_JSON={...}
#
# Exit codes: 0 PASS · 1 FAIL (hash mismatch or path residue) · 2 usage/env.
set -u
ROOT="$(cd "$(dirname "$0")/.." && pwd)"     # c-chat/
RECIPE_VERSION="v1"                          # keep in sync with repro_build.sh
EXE="$ROOT/src-tauri/target/x86_64-pc-windows-msvc/release/main.exe"

REF=""; RESUME_ARG=""
while [ $# -gt 0 ]; do
  case "$1" in
    --reuse-local) echo "repro_verify: --reuse-local was removed in A3.1 — v1 has no skip-the-rebuild path; the local side is always a fresh clean rebuild (--resume only continues an interrupted one)" >&2; exit 2 ;;
    --resume) RESUME_ARG="--resume"; shift ;;
    -h|--help) sed -n '2,26p' "$0"; exit 0 ;;
    *) REF="$1"; shift ;;
  esac
done
[ -n "$REF" ] && [ -f "$REF" ] || { echo "usage: repro_verify.sh <reference.exe> [--resume]" >&2; exit 2; }

sha() { sha256sum "$1" | cut -d' ' -f1; }

REF_SHA="$(sha "$REF")"
echo "== repro_verify (recipe $RECIPE_VERSION)"
echo "  reference: $REF"
echo "  reference sha256: $REF_SHA"

# --- 2. local rebuild (ALWAYS a clean rebuild — no --reuse-local in v1) -------
echo "== rebuilding locally (repro_build.sh — full clean build${RESUME_ARG:+ $RESUME_ARG})"
# shellcheck disable=SC2086 — RESUME_ARG is a single controlled word
bash "$ROOT/scripts/repro_build.sh" $RESUME_ARG || exit 2
LOCAL="$EXE"
[ -f "$LOCAL" ] || { echo "repro_verify: local exe missing: $LOCAL" >&2; exit 2; }
LOCAL_SHA="$(sha "$LOCAL")"
echo "  local:     $LOCAL"
echo "  local sha256:     $LOCAL_SHA"

# --- 3. compare ---------------------------------------------------------------
cmp_ok=0
if [ "$REF_SHA" = "$LOCAL_SHA" ]; then
  echo "== hash compare: MATCH"
  cmp_ok=1
else
  echo "== hash compare: MISMATCH — attribution:"
  python3 - "$REF" "$LOCAL" <<'PYEOF'
import struct, subprocess, sys

def pe(path):
    d = open(path, 'rb').read()
    off = struct.unpack_from('<I', d, 0x3C)[0]
    mach, nsec = struct.unpack_from('<HH', d, off + 4)
    ts = struct.unpack_from('<I', d, off + 8)[0]
    opt = off + 24
    sectbl = opt + struct.unpack_from('<H', d, off + 20)[0]
    secs = []
    for i in range(nsec):
        s = sectbl + i * 40
        name = d[s:s+8].rstrip(b'\0').decode('latin1')
        vsize, vaddr, rawsize, rawptr = struct.unpack_from('<IIII', d, s + 8)
        secs.append((name, rawptr, rawptr + max(rawsize, 1)))
    return d, ts, secs

a, tsa, seca = pe(sys.argv[1]); b, tsb, secb = pe(sys.argv[2])
print(f"  PE TimeDateStamp: reference={tsa} ({hex(tsa)})  local={tsb} ({hex(tsb)})  same={tsa==tsb}")
if tsa != tsb:
    print("    -> different SOURCE_DATE_EPOCH: builds from different commits, or one side")
    print("       did not export SOURCE_DATE_EPOCH (a non-git source tarball needs it manually).")
print(f"  sizes: reference={len(a)}  local={len(b)}  same={len(a)==len(b)}")

def where(off, secs):
    for n, p, q in secs:
        if p <= off < q: return n
    return 'headers/debug'

n = min(len(a), len(b)); ranges = []; i = 0
while i < n and len(ranges) < 24:
    if a[i] != b[i]:
        start = i
        while i < n and a[i] != b[i]: i += 1
        ranges.append((start, i))
    else:
        i += 1
if ranges:
    print("  first differing ranges (offset -> PE section):")
    for s, e in ranges:
        print(f"    {s:#010x}..{e:#010x}  ({e-s} B)  in {where(s, seca)}   ref={a[s:s+8].hex()}  local={b[s:s+8].hex()}")
else:
    print("  no differing byte in the common prefix (length mismatch only?)")

def strings_of(p):
    out = subprocess.run(['strings', '-n', '8', p], capture_output=True, text=True).stdout
    return set(out.splitlines())
sa, sb = strings_of(sys.argv[1]), strings_of(sys.argv[2])
only_a = sorted(sa - sb)[:16]; only_b = sorted(sb - sa)[:16]
if only_a:
    print("  strings ONLY in reference (first 16):")
    for s in only_a: print(f"    {s[:160]}")
if only_b:
    print("  strings ONLY in local (first 16):")
    for s in only_b: print(f"    {s[:160]}")
if not only_a and not only_b and ranges:
    print("  (no string-level differences — differing bytes are not path text)")

# known flavor: registry source name differs per mirror (stage-2 limitation)
for tag, pat in (("rsproxy.cn", "rsproxy.cn-"), ("crates.io", "index.crates.io-")):
    na = sum(1 for s in sa if pat in s); nb = sum(1 for s in sb if pat in s)
    if na or nb:
        print(f"  registry flavor '{pat}': reference={na} strings, local={nb} strings")
        if na != nb:
            print("    -> registry source-name difference (known cross-machine stage-2 item,")
            print("       docs/REPRODUCIBLE_BUILD.md Known Limitations #1).")

# known flavor: uncanonicalized lld stub GUID
for label, blob in (("reference", a), ("local", b)):
    idx = blob.find(b"RSDS")
    if idx != -1 and blob[idx+12:idx+20] == b"LLD PDB.":
        print(f"  {label} still carries an UNPATCHED lld stub GUID (canon_pe_guid.py did not run)")
PYEOF
fi

# --- 4. hard path-residue assertions (on the LOCAL rebuild) -------------------
# The published artifact must carry no build-machine specifics. These are
# HARD assertions: any hit fails the verification even when hashes match.
residue=0
echo "== path-residue assertions (local rebuild):"
for pat in '/home/' '/tmp/' "$ROOT" 'build-cache'; do
  hits="$(strings -n 8 "$LOCAL" | grep -F -m 3 "$pat" || true)"
  if [ -n "$hits" ]; then
    residue=1
    echo "  RESIDUE HIT [$pat]:" >&2
    while IFS= read -r line; do echo "    $line" >&2; done <<< "$hits"
  else
    echo "  clean: no '$pat' string"
  fi
done

# --- 5. verdict ----------------------------------------------------------------
SDE="${SOURCE_DATE_EPOCH:-$(git -C "$ROOT" log -1 --pretty=%ct 2>/dev/null || echo '?')}"
GIT_HEAD="$(git -C "$ROOT" rev-parse HEAD 2>/dev/null || echo no-git)"
if [ "$cmp_ok" = 1 ] && [ "$residue" = 0 ]; then
  echo "== repro_verify: PASS (recipe $RECIPE_VERSION) — local rebuild is byte-identical to the reference and carries no build-machine paths"
  echo "REPRO_VERIFY_JSON={\"recipe\":\"$RECIPE_VERSION\",\"result\":\"PASS\",\"reference_sha256\":\"$REF_SHA\",\"local_sha256\":\"$LOCAL_SHA\",\"path_residue\":\"clean\",\"source_date_epoch\":$SDE,\"git_head\":\"$GIT_HEAD\"}"
  exit 0
fi
REASON=""
[ "$cmp_ok" = 0 ] && REASON="hash-mismatch"
[ "$residue" = 1 ] && REASON="${REASON:+$REASON+}path-residue"
echo "== repro_verify: FAIL ($REASON) — see the attribution above; report per docs/REPRODUCIBLE_BUILD.md" >&2
echo "REPRO_VERIFY_JSON={\"recipe\":\"$RECIPE_VERSION\",\"result\":\"FAIL\",\"reason\":\"$REASON\",\"reference_sha256\":\"$REF_SHA\",\"local_sha256\":\"$LOCAL_SHA\",\"source_date_epoch\":$SDE,\"git_head\":\"$GIT_HEAD\"}"
exit 1
