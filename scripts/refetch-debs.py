#!/usr/bin/env python3
"""Re-download the corrupt .debs listed in /tmp/corrupt-debs.txt (serial,
retrying, size-verified via dpkg-deb -c)."""
import re
import subprocess
import sys
import os

DEB_DIR = "/tmp/debs"
bad = []
for l in open("/tmp/corrupt-debs.txt"):
    f = l.strip()
    if not f:
        continue
    dest = os.path.join(DEB_DIR, f)
    # Skip files that were already re-fetched and verified by a previous run.
    if os.path.exists(dest) and subprocess.run(
        ["dpkg-deb", "-c", dest], capture_output=True, timeout=300
    ).returncode == 0:
        continue
    bad.append(f)
print(f"re-fetching {len(bad)} debs")

# filename -> package name (strip _version_arch.deb)
NAME_RE = re.compile(r"^([a-z0-9][a-z0-9+-.]*?)_\d.*$", re.I)
for f in bad:
    m = NAME_RE.match(f)
    if not m:
        print(f"  SKIP (cannot parse package name): {f}")
        continue
    pkg = m.group(1)
    out = subprocess.run(
        ["apt-get", "install", "--print-uris", "--yes", "--no-install-recommends", pkg],
        capture_output=True, text=True,
    ).stdout
    # pick the URI whose filename matches exactly
    hit = None
    for url, name in re.findall(r"^'([^']+)' (\S+) ", out, re.M):
        if name == f:
            hit = url
            break
    if hit is None:
        print(f"  NO URI for {f} (pkg {pkg}) — skipped")
        continue
    dest = os.path.join(DEB_DIR, f)
    for attempt in range(1, 5):
        rc = subprocess.run(
            ["curl", "-sSfL", "--retry", "2", "-o", dest, hit],
            capture_output=True, timeout=1200,
        ).returncode
        if rc == 0:
            # verify the data member actually decompresses
            v = subprocess.run(["dpkg-deb", "-c", dest], capture_output=True, timeout=300)
            if v.returncode == 0:
                print(f"  OK {f} (attempt {attempt})")
                break
            os.remove(dest)
        print(f"  retry {f} (attempt {attempt} failed)")
    else:
        print(f"  FAILED {f}")

print("REFETCH_DONE")
