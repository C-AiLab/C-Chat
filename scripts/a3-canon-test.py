#!/usr/bin/env python3
"""a3-canon-test.py — A3 preflight-1 unit test for scripts/canon_pe_guid.py.

Builds four synthetic PE32+ files with a hand-rolled debug directory and runs
the tool on each, asserting the A3 fail-loud contract:

  t1_stub          RSDS + random GUID with "LLD PDB." tail  -> exit 0, GUID == CANON
  t2_mismatch      RSDS + fully random GUID (no tail)        -> exit 3 + stderr message
  t3_already       RSDS + GUID already == CANON             -> exit 0, no-op (idempotent)
  t4_nodebug       no debug directory at all                -> exit 0, no-op

The synthetic PE layout matches what canon_pe_guid.py parses:
  0x000  DOS header (e_lfanew at 0x3C -> 0x80)
  0x080  PE\0\0 + COFF (20B) + PE32+ optional header (240B incl. 16 data dirs)
  0x188  section table (1 entry: .rdata, vaddr 0x1000, raw 0x400)
  0x400  IMAGE_DEBUG_DIRECTORY_ENTRY (28B, dtype=2 CODEVIEW, raw ptr 0x440)
  0x440  CV blob: b"RSDS" + GUID(16) + age(4) + b"main.pdb\\0"
"""
import hashlib
import os
import struct
import subprocess
import sys

TOOL = "/home/z/my-project/c-chat/scripts/canon_pe_guid.py"
CANON = hashlib.sha256(b"cchat/pe-cv-guid-canonicalization/v1").digest()[:16]
OUT = "/tmp/a3-canon"


def build_pe(guid: bytes, with_debug: bool) -> bytes:
    assert len(guid) == 16
    buf = bytearray(0x480)
    buf[0:2] = b"MZ"
    struct.pack_into("<I", buf, 0x3C, 0x80)                      # e_lfanew
    buf[0x80:0x84] = b"PE\0\0"
    struct.pack_into("<HHIIIHH", buf, 0x84,
                     0x8664,   # machine AMD64
                     1,        # numberOfSections
                     0,        # timeDateStamp
                     0, 0,     # ptrSymTab, numSymbols
                     240,      # sizeOfOptionalHeader
                     0x0022)   # characteristics EXECUTABLE_IMAGE|LARGE_ADDRESS_AWARE
    opt = 0x98
    struct.pack_into("<H", buf, opt, 0x20B)                       # PE32+ magic
    struct.pack_into("<Q", buf, opt + 16, 0x1000)                 # entry point-ish
    struct.pack_into("<Q", buf, opt + 24, 0x1000)                 # image base
    # data dir 6 (DEBUG) at opt+112+6*8
    if with_debug:
        struct.pack_into("<II", buf, opt + 112 + 48, 0x1000, 28)  # rva, size
    sectbl = opt + 240
    buf[sectbl:sectbl + 8] = b".rdata\0\0"
    struct.pack_into("<IIII", buf, sectbl + 8, 0x80, 0x1000, 0x80, 0x400)  # vsz vaddr rsz rptr
    struct.pack_into("<I", buf, sectbl + 36, 0x40000040)          # INITIALIZED_DATA|READ
    if with_debug:
        dbg = 0x400
        struct.pack_into("<IIHHIIII", buf, dbg,
                         0, 0, 0, 0, 2, 34, 0x1040, 0x440)       # dtype=2, raw=0x440
        cv = 0x440
        buf[cv:cv + 4] = b"RSDS"
        buf[cv + 4:cv + 20] = guid
        struct.pack_into("<I", buf, cv + 20, 1)                   # age
        buf[cv + 24:cv + 24 + 9] = b"main.pdb\0"                  # 8 chars + NUL
    return bytes(buf)


def run(path):
    p = subprocess.run([sys.executable, TOOL, path], capture_output=True, text=True)
    return p.returncode, p.stdout, p.stderr


def main():
    os.makedirs(OUT, exist_ok=True)
    failures = []

    def check(name, cond, detail=""):
        print(f"  {name}: {'OK' if cond else 'FAIL'}{(' — ' + detail) if detail and not cond else ''}")
        if not cond:
            failures.append(name)

    # t1: proper lld stub -> patched
    stub_guid = bytes(range(8)) + b"LLD PDB."
    p1 = f"{OUT}/t1_stub.exe"
    open(p1, "wb").write(build_pe(stub_guid, True))
    rc, out, err = run(p1)
    d = open(p1, "rb").read()
    check("t1 exit 0", rc == 0, f"rc={rc} err={err}")
    check("t1 GUID replaced by CANON", d[0x444:0x454] == CANON)
    check("t1 file size unchanged", len(d) == 0x480)

    # t2: fingerprint mismatch -> exit 3, stderr message, file untouched
    bad_guid = bytes((i * 7 + 3) & 0xFF for i in range(16))
    assert bad_guid[8:] != b"LLD PDB." and bad_guid != CANON
    p2 = f"{OUT}/t2_mismatch.exe"
    orig2 = build_pe(bad_guid, True)
    open(p2, "wb").write(orig2)
    rc, out, err = run(p2)
    check("t2 exit NON-ZERO (fail-loud)", rc != 0, f"rc={rc}")
    check("t2 exit == 3 (fingerprint mismatch)", rc == 3, f"rc={rc}")
    check("t2 stderr has 'LLD stub fingerprint mismatch'", "LLD stub fingerprint mismatch" in err, f"err={err!r}")
    check("t2 stderr has 'canon_pe_guid.py needs update'", "canon_pe_guid.py needs update" in err)
    check("t2 file untouched (all-or-nothing)", open(p2, "rb").read() == orig2)

    # t3: already canonical -> exit 0 no-op, bytes unchanged
    p3 = f"{OUT}/t3_already.exe"
    orig3 = build_pe(CANON, True)
    open(p3, "wb").write(orig3)
    rc, out, err = run(p3)
    check("t3 exit 0 (idempotent)", rc == 0, f"rc={rc} err={err}")
    check("t3 'already canonical' reported", "already canonical" in out, f"out={out!r}")
    check("t3 bytes unchanged", open(p3, "rb").read() == orig3)

    # t4: no debug directory -> exit 0 no-op
    p4 = f"{OUT}/t4_nodebug.exe"
    open(p4, "wb").write(build_pe(b"\0" * 16, False))
    rc, out, err = run(p4)
    check("t4 exit 0 (no debug dir)", rc == 0, f"rc={rc} err={err}")

    print(f"\n{'ALL 13 CHECKS PASS' if not failures else 'FAILURES: ' + ', '.join(failures)}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
