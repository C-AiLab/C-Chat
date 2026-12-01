#!/usr/bin/env python3
"""Resolve + parallel-download the sysroot .deb set.

`fast-debs.sh` passes all 472 package names to one `apt-get install
--print-uris` call, which dies silently if ANY name fails to resolve.
This variant resolves package-by-package (local apt index lookups, fast),
skips files already in /tmp/debs, then downloads with 16 parallel curl jobs.

Resumable: rerun any time; existing files are skipped by exact filename.
"""
import concurrent.futures as cf
import os
import re
import subprocess
import sys
import urllib.parse

LIST = sys.argv[1] if len(sys.argv) > 1 else "/tmp/pkglist-remaining.txt"
DEB_DIR = "/tmp/debs"
os.makedirs(DEB_DIR, exist_ok=True)

pkgs = [p.strip() for p in open(LIST) if p.strip() and not p.startswith("#")]
print(f"resolving {len(pkgs)} packages…")

URI_RE = re.compile(r"^'([^']+)' (\S+) ", re.M)
urls: dict[str, str] = {}  # filename -> url
unresolved: list[str] = []

for i, pkg in enumerate(pkgs):
    try:
        out = subprocess.run(
            ["apt-get", "install", "--print-uris", "--yes", "--no-install-recommends", pkg],
            capture_output=True, text=True, timeout=60,
        ).stdout
    except subprocess.TimeoutExpired:
        unresolved.append(pkg)
        continue
    for url, name in URI_RE.findall(out):
        # Only keep the package's own deb plus dev deps — everything apt
        # lists for that single package belongs to the closure anyway.
        urls.setdefault(name, url)
    if (i + 1) % 50 == 0:
        print(f"  resolved {i + 1}/{len(pkgs)}, {len(urls)} debs so far")

print(f"closure: {len(urls)} debs total; unresolved packages: {len(unresolved)}")
for p in unresolved:
    print(f"  UNRESOLVED: {p}")

# The full closure may exceed the list (deps); download everything not present.
todo = {n: u for n, u in urls.items() if not os.path.exists(os.path.join(DEB_DIR, n))}
print(f"to download: {len(todo)} (have {len(urls) - len(todo)})")


def fetch(item: tuple[str, str]) -> tuple[str, int]:
    name, url = item
    dest = os.path.join(DEB_DIR, name)
    # %2b style escapes in URL need the decoded name for the local file —
    # apt prints the decoded name in field 2, so use it verbatim.
    rc = subprocess.run(
        ["curl", "-sSfL", "--retry", "3", "-o", dest, url],
        capture_output=True, timeout=600,
    ).returncode
    if rc != 0 and os.path.exists(dest):
        os.remove(dest)
    return name, rc


ok = fail = 0
with cf.ThreadPoolExecutor(max_workers=16) as ex:
    for name, rc in ex.map(fetch, todo.items()):
        if rc == 0:
            ok += 1
        else:
            fail += 1
        done = ok + fail
        if done % 50 == 0 or done == len(todo):
            print(f"  downloaded {done}/{len(todo)} (failed {fail})")

have = len([f for f in os.listdir(DEB_DIR) if f.endswith(".deb")])
print(f"PARALLEL_DOWNLOAD_DONE have={have} failed={fail}")
if fail:
    sys.exit(1)
