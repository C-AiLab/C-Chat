"""把 npm 生态的"本项目相关"漏洞抓进本地库。

npm 的全量快照太大（zip 按 GB 计），离线整包下载不现实。这里换一个方向：
先用锁文件里真实存在的 包@版本 去问 OSV 的批量接口，命中的公告再逐条拉全文，
写进本地库。跑一次之后，这些公告就在本地了，同一批依赖再查不需要联网。

边界说清楚：这是"本项目的 npm 依赖闭包"的漏洞库，不是整个 npm 宇宙。
"""

import json
import sys
import urllib.request

from build import open_db

BATCH = "https://api.osv.dev/v1/querybatch"
DETAIL = "https://api.osv.dev/v1/vulns/"


def _retry(fn, *a, **kw):
    """OSV 偶发会掐 TLS 连接（EOF），退避重试三次再认输。"""
    import time
    last = None
    for i in range(3):
        try:
            return fn(*a, **kw)
        except Exception as e:  # noqa: BLE001 - 网络层什么都可能抛
            last = e
            time.sleep(1.5 * (i + 1))
    raise last


def post_json(url, payload):
    req = urllib.request.Request(
        url,
        data=json.dumps(payload).encode(),
        headers={"content-type": "application/json", "user-agent": "cchat-security-lab"},
    )
    def go():
        with urllib.request.urlopen(req, timeout=120) as r:
            return json.loads(r.read())
    return _retry(go)


def get_json(url):
    def go():
        req = urllib.request.Request(url, headers={"user-agent": "cchat-security-lab"})
        with urllib.request.urlopen(req, timeout=60) as r:
            return json.loads(r.read())
    return _retry(go)


def lock_packages(lock_path):
    data = json.load(open(lock_path, encoding="utf-8"))
    out = []
    for path, meta in (data.get("packages") or {}).items():
        if not path or "node_modules/" not in path:
            continue
        name = meta.get("name") or path.split("node_modules/")[-1]
        version = (meta.get("version") or "").lstrip("v")
        if name and version:
            out.append((name, version))
    return out


def ingest(conn, doc):
    sev = ""
    for s in doc.get("severity") or []:
        if isinstance(s, dict) and s.get("score"):
            sev = s["score"]
            break
    if not sev and (doc.get("database_specific") or {}).get("severity"):
        sev = str(doc["database_specific"]["severity"])
    conn.execute(
        "INSERT OR REPLACE INTO advisory"
        " (id, ecosystem, summary, details, severity, aliases, published, modified, source)"
        " VALUES (?,?,?,?,?,?,?,?,?)",
        (doc["id"], "npm", doc.get("summary", ""), doc.get("details", ""), sev,
         json.dumps(doc.get("aliases") or []), doc.get("published", ""),
         doc.get("modified", ""), "osv-api"),
    )
    n = 0
    for af in doc.get("affected") or []:
        pkg = (af.get("package") or {}).get("name")
        if not pkg:
            continue
        conn.execute(
            "INSERT INTO affected (advisory_id, package, ecosystem, ranges, versions)"
            " VALUES (?,?,?,?,?)",
            (doc["id"], pkg, (af.get("package") or {}).get("ecosystem") or "npm",
             json.dumps(af.get("ranges") or []), json.dumps(af.get("versions") or [])),
        )
        n += 1
    return n


def main():
    db, lock_path = sys.argv[1], sys.argv[2]
    pkgs = lock_packages(lock_path)
    print(f"lock has {len(pkgs)} packages")
    conn = open_db(db)
    ids = set()
    CHUNK = 500
    for i in range(0, len(pkgs), CHUNK):
        part = pkgs[i:i + CHUNK]
        payload = {"queries": [{"package": {"name": n, "ecosystem": "npm"}, "version": v}
                               for n, v in part]}
        res = post_json(BATCH, payload)
        for (name, ver), r in zip(part, res.get("results", [])):
            for v in r.get("vulns") or []:
                ids.add(v["id"])
    print(f"advisories referenced: {len(ids)}")
    rows = 0
    for vid in sorted(ids):
        doc = get_json(DETAIL + vid)
        rows += ingest(conn, doc)
    conn.commit()
    print(f"ingested {len(ids)} npm advisories, {rows} affected rows -> {db}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
