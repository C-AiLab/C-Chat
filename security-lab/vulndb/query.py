"""按 包名@版本 查本地漏洞库。

只做一件事：给定 ecosystem / package / version，判断它是否落在某个已知漏洞的
受影响区间里。版本比较用最朴素的语义化规则（数字段逐一比，遇到 pre-release 时
`-` 后面的部分按字典序且低于正式版），够用，也不假装自己是 cargo 的 resolver。

用法：
    python query.py <db> <ecosystem> <package> <version>     # 单个包
    python query.py <db> --json <lockfile.json>             # 批量（见 scan.py）
"""

import json
import re
import sqlite3
import sys


def vparts(v):
    v = v.strip()
    core, _, pre = v.partition("-")
    core = core.split("+")[0]
    nums = []
    for p in core.split("."):
        m = re.match(r"^(\d+)", p)
        nums.append(int(m.group(1)) if m else 0)
    while len(nums) < 3:
        nums.append(0)
    return nums, pre


def vcmp(a, b):
    """a<b -> -1, a==b -> 0, a>b -> 1。pre-release 低于同号正式版。"""
    na, pa = vparts(a)
    nb, pb = vparts(b)
    for x, y in zip(na, nb):
        if x != y:
            return -1 if x < y else 1
    if pa == pb:
        return 0
    if pa == "":
        return 1
    if pb == "":
        return -1
    return -1 if pa < pb else 1


def in_range(version, rng):
    """OSV range：type=SEMVER/ECOSYSTEM，events 里 introduced/fixed/last_affected。"""
    if rng.get("type") not in ("SEMVER", "ECOSYSTEM"):
        return False
    cur_start = None
    for ev in rng.get("events") or []:
        if "introduced" in ev:
            cur_start = ev["introduced"]
        if "fixed" in ev:
            if cur_start is not None and cur_start != "0":
                if vcmp(version, cur_start) >= 0 and vcmp(version, ev["fixed"]) < 0:
                    return True
            elif cur_start is None or cur_start == "0":
                if vcmp(version, ev["fixed"]) < 0:
                    return True
            cur_start = None
        if "last_affected" in ev:
            if cur_start is not None and cur_start != "0":
                if vcmp(version, cur_start) >= 0 and vcmp(version, ev["last_affected"]) <= 0:
                    return True
            elif vcmp(version, ev["last_affected"]) <= 0:
                return True
            cur_start = None
    return False


def affected_versions_says(version, versions):
    for v in versions:
        if vcmp(v, version) == 0:
            return True
    return False


def lookup(conn, ecosystem, package, version):
    rows = conn.execute(
        "SELECT a.id, a.summary, a.severity, a.aliases, a.published, af.ranges, af.versions"
        " FROM affected af JOIN advisory a ON a.id = af.advisory_id"
        " WHERE af.package = ? AND af.ecosystem = ?",
        (package, ecosystem),
    ).fetchall()
    hits = []
    for vid, summary, sev, aliases, published, ranges, versions in rows:
        hit = False
        for rng in json.loads(ranges or "[]"):
            if in_range(version, rng):
                hit = True
                break
        if not hit and affected_versions_says(version, json.loads(versions or "[]")):
            hit = True
        if hit:
            hits.append({
                "id": vid,
                "summary": summary,
                "severity": sev,
                "aliases": json.loads(aliases or "[]"),
                "published": published,
            })
    return hits


def main():
    if len(sys.argv) < 5:
        print(__doc__)
        return 2
    db, ecosystem, package, version = sys.argv[1:5]
    conn = sqlite3.connect(db)
    hits = lookup(conn, ecosystem, package, version)
    if not hits:
        print(f"{package}@{version}: clean")
        return 0
    for h in hits:
        print(f"{package}@{version}: {h['id']} {h['severity'] or ''} {h['summary'] or ''}"
              f" aliases={','.join(h['aliases'])}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
