#!/usr/bin/env python3
"""Fix 404 deb URIs by scraping the pool directory listing and picking the
newest available version of each package. Writes corrected |URL lines to
/tmp/deb-todo.txt and prints a summary."""
import os, re, sys, urllib.request

BASE = "http://deb.debian.org/debian/"
have = set(os.listdir("/tmp/debs"))

# (name-on-disk we wanted, pool-dir relative path)
failed = []
for line in open("/tmp/deb-failed.txt"):
    n = line.strip()
    if n:
        failed.append(n)

# Map wanted filename -> pool dir via the resolved cache
cache = {}
for block in open("/tmp/aptcache.txt").read().split("\n\n"):
    pkg = fn = None
    for ln in block.splitlines():
        if ln.startswith("Package:"):
            pkg = ln.split(": ", 1)[1]
        elif ln.startswith("Filename:"):
            fn = ln.split(": ", 1)[1]
    if pkg and fn:
        cache.setdefault(pkg, fn)

def verkey(name):
    # pkg_version_arch.deb -> sortable version tuple
    m = re.match(r"^[a-z0-9][a-z0-9+.-]*_(.*)_([a-z0-9]+)\.deb$", name)
    return m.group(1) if m else ""

out = []
for want in failed:
    pkgname = re.match(r"^([a-z0-9][a-z0-9+.-]*?)_\d", want).group(1)
    # find pool dir from the cache filename
    ref = cache.get(pkgname)
    if not ref:
        print(f"NO_CACHE {want}")
        continue
    dirurl = BASE + ref.rsplit("/", 1)[0] + "/"
    try:
        listing = urllib.request.urlopen(dirurl, timeout=60).read().decode()
    except Exception:
        # security-updates packages live under the debian-security pool
        dirurl = dirurl.replace(
            "http://deb.debian.org/debian/pool/updates/",
            "http://deb.debian.org/debian-security/pool/updates/",
        )
        try:
            listing = urllib.request.urlopen(dirurl, timeout=60).read().decode()
        except Exception as e:
            print(f"LIST_FAIL {dirurl}: {e}")
            continue
    prefix = pkgname + "_"
    cands = re.findall(r'href="([^"]+\.deb)"', listing)
    cands = [c for c in cands if c.startswith(prefix)]
    if not cands:
        print(f"NO_MATCH {pkgname} in {dirurl}")
        continue
    best = max(cands, key=lambda c: [int(x) if x.isdigit() else x for x in re.split(r"[.~+-]", verkey(c))])
    url = dirurl + best
    if best in have:
        print(f"ALREADY_HAVE {best}")
        continue
    out.append(f"{url}|{best}")

with open("/tmp/deb-todo.txt", "a") as f:
    for line in out:
        f.write(line + "\n")
print(f"fixed URIs written: {len(out)}")
