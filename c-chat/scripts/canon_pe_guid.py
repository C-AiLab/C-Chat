#!/usr/bin/env python3
"""canon_pe_guid.py — canonicalize the linker's minimal CodeView GUID (A2).

Why this exists (REPRO_AUDIT.md N8/N12 boundary): rust-lld, when linking
without /DEBUG, still emits a minimal CodeView debug-directory entry of the
form  "RSDS" + GUID(16) + Age(4) + "LLD PDB."  — and the GUID is RANDOM per
link. That randomness defeats byte-for-byte reproducibility even after path
remapping: on the 2026-11-20 A2 baseline it was the ONLY remaining diff
between two otherwise identical builds (8 differing bytes, the first half of
the GUID; PE header, timestamps and sizes were already equal).

What this does: parses the PE debug directory properly (no string search),
locates the IMAGE_DEBUG_TYPE_CODEVIEW entry and inspects its 16-byte GUID.
rust-lld's no-PDB stub GUID has a distinctive fingerprint: the FIRST 8 bytes
are random per link (the repro killer) while the LAST 8 bytes are always the
ASCII bytes b"LLD PDB.". The 16 bytes are replaced with a fixed constant
derived from sha256("cchat/pe-cv-guid-canonicalization/v1") and the
OptionalHeader CheckSum is not recomputed because rust-lld leaves it at 0
(verified on the A2 baseline); the file size is unchanged.

FAIL-LOUD CONTRACT (A3): this tool is a load-bearing step of the official
recipe, run by scripts/build_windows.sh and scripts/repro_diff.sh right
after link. If a future rust-lld changes its stub layout, a silent no-op
would quietly reintroduce per-link randomness. Therefore: any CodeView
entry that is neither already canonical (GUID == the fixed constant) nor
matching the b"LLD PDB." stub fingerprint makes the tool exit NON-ZERO with
"LLD stub fingerprint mismatch, canon_pe_guid.py needs update" — the
recipe then fails loudly instead of shipping an unnormalized GUID. This
also means a genuine /DEBUG-linked exe (fully random GUID + real .pdb on
disk) trips the assertion BY DESIGN: patching a real PDB GUID would break
debug-info matching, so refusing loudly is correct. Do not feed this tool
PDB-carrying artifacts; it exists for the official no-/DEBUG recipe.
When a mismatch is found NO bytes are written (all-or-nothing).

Exit codes: 0 patched / already canonical / nothing to do · 1 malformed PE ·
2 I/O error · 3 stub fingerprint mismatch (fail-loud; update this tool).
Both scripts/build_windows.sh and scripts/repro_diff.sh run this on the exe
immediately after link and treat ANY non-zero exit as a build failure, so
every captured artifact is canonical.
"""
import hashlib
import struct
import sys

CANON = hashlib.sha256(b"cchat/pe-cv-guid-canonicalization/v1").digest()[:16]


def rva_to_offset(d, rva, sections):
    for vsz, vaddr, rsz, rptr in sections:
        if vaddr <= rva < vaddr + max(vsz, rsz, 1):
            return rptr + (rva - vaddr)
    return None


def main(path):
    try:
        with open(path, "rb") as f:
            d = f.read()
    except OSError as e:
        print(f"canon_pe_guid: cannot read {path}: {e}", file=sys.stderr)
        return 2

    if d[:2] != b"MZ":
        print("canon_pe_guid: not an MZ file", file=sys.stderr)
        return 1
    pe_off = struct.unpack_from("<I", d, 0x3C)[0]
    if d[pe_off:pe_off + 4] != b"PE\0\0":
        print("canon_pe_guid: bad PE signature", file=sys.stderr)
        return 1
    opt = pe_off + 24
    magic = struct.unpack_from("<H", d, opt)[0]
    if magic not in (0x10B, 0x20B):
        print(f"canon_pe_guid: unexpected optional header magic {magic:#x}", file=sys.stderr)
        return 1
    num_sec = struct.unpack_from("<H", d, pe_off + 6)[0]
    opt_size = struct.unpack_from("<H", d, pe_off + 20)[0]
    sectbl = opt + opt_size
    sections = []
    for i in range(num_sec):
        b = sectbl + i * 40
        vsz, vaddr, rsz, rptr = struct.unpack_from("<IIII", d, b + 8)
        sections.append((vsz, vaddr, rsz, rptr))

    dd_off = opt + (96 if magic == 0x10B else 112)  # data dirs start
    dbg_rva, dbg_size = struct.unpack_from("<II", d, dd_off + 6 * 8)  # dir 6 = DEBUG
    if dbg_rva == 0 or dbg_size == 0:
        print("canon_pe_guid: no debug directory (nothing to canonicalize)")
        return 0
    dbg_off = rva_to_offset(d, dbg_rva, sections)
    if dbg_off is None:
        print("canon_pe_guid: debug dir RVA not resolvable", file=sys.stderr)
        return 1

    patched = 0
    already = 0
    mismatches = []
    out = bytearray(d)
    for i in range(dbg_size // 28):
        e = dbg_off + i * 28
        # IMAGE_DEBUG_DIRECTORY_ENTRY: IIHHIIII = 4+4+2+2+4+4+4+4 = 28 bytes
        _chars, _ts, _maj, _min, dtype, _sz, rva, raw = struct.unpack_from("<IIHHIIII", d, e)
        if dtype != 2:  # IMAGE_DEBUG_TYPE_CODEVIEW
            continue
        cv_off = raw if raw else rva_to_offset(d, rva, sections)
        if cv_off is None or d[cv_off:cv_off + 4] != b"RSDS":
            mismatches.append(f"entry {i}: CV signature is not RSDS "
                              f"({d[cv_off:cv_off + 4].hex() if cv_off is not None else 'unresolvable'})")
            continue
        guid = d[cv_off + 4:cv_off + 20]
        if guid == CANON:  # already canonicalized — idempotent re-run
            already += 1
            continue
        if guid[8:] != b"LLD PDB.":  # expected rust-lld stub fingerprint is
            # absent → the linker's stub layout changed (or this is not a
            # no-/DEBUG lld link). Fail loud, do NOT silently skip.
            age = struct.unpack_from("<I", d, cv_off + 20)[0]
            name = d[cv_off + 24:cv_off + 24 + 64].split(b"\0")[0]
            mismatches.append(f"entry {i}: guid={guid.hex()} name={name!r} age={age} "
                              "(expected tail 'LLD PDB.' missing)")
            continue
        age = struct.unpack_from("<I", d, cv_off + 20)[0]
        name = d[cv_off + 24:cv_off + 24 + 64].split(b"\0")[0]
        out[cv_off + 4:cv_off + 20] = CANON
        patched += 1
        print(f"canon_pe_guid: lld CV stub (path={name!r}, age={age}) GUID {guid.hex()} -> {CANON.hex()}")

    if mismatches:
        # FAIL-LOUD (A3): an unexplained CodeView entry means rust-lld's stub
        # behavior changed; patching nothing and returning 0 would silently
        # reintroduce per-link randomness. Refuse the whole file instead.
        print("canon_pe_guid: LLD stub fingerprint mismatch, canon_pe_guid.py needs update", file=sys.stderr)
        for m in mismatches:
            print(f"canon_pe_guid:   {m}", file=sys.stderr)
        print("canon_pe_guid: no bytes were written (all-or-nothing)", file=sys.stderr)
        return 3

    if patched == 0:
        if already:
            print(f"canon_pe_guid: {already} CV stub GUID(s) already canonical (idempotent re-run)")
        else:
            print("canon_pe_guid: no lld CV stub entry found (nothing to canonicalize)")
        return 0
    try:
        with open(path, "wb") as f:
            f.write(out)
    except OSError as e:
        print(f"canon_pe_guid: cannot write {path}: {e}", file=sys.stderr)
        return 2
    print(f"canon_pe_guid: {patched} stub GUID(s) canonicalized in {path}")
    return 0


if __name__ == "__main__":
    if len(sys.argv) != 2:
        print("usage: canon_pe_guid.py <exe>", file=sys.stderr)
        sys.exit(2)
    sys.exit(main(sys.argv[1]))
