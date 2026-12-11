"""把 OSV 的公开漏洞数据建成一个可离线查询的 SQLite 库。

数据来源：`https://osv-vulnerabilities.storage.googleapis.com/<ecosystem>/all.zip`
（Google 官方按生态打包的 OSV 全量快照）。一个 zip 里是成千上万个
`OSV-XXXX.json`，这里只保留查询真正用得上的字段：

    advisory  一条公告（id 唯一）
    affected  公告 × 包 × 版本区间，一条一行
    ranges    版本区间，用 JSON 原样存，比较逻辑在 query.py 里

设计上刻意不做花活：没有增量、没有索引优化，删库重跑一次 20 秒。
"""

import io
import json
import os
import sqlite3
import sys
import zipfile

SCHEMA = """
CREATE TABLE IF NOT EXISTS advisory (
  id TEXT PRIMARY KEY,
  ecosystem TEXT NOT NULL,
  summary TEXT,
  details TEXT,
  severity TEXT,
  aliases TEXT,
  published TEXT,
  modified TEXT,
  source TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS affected (
  advisory_id TEXT NOT NULL,
  package TEXT NOT NULL,
  ecosystem TEXT NOT NULL,
  ranges TEXT NOT NULL,
  versions TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_affected_pkg ON affected(package, ecosystem);
CREATE INDEX IF NOT EXISTS idx_affected_adv ON affected(advisory_id);
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT);
"""


def open_db(path):
    conn = sqlite3.connect(path)
    conn.executescript(SCHEMA)
    return conn


def ingest_zip(conn, zip_path, ecosystem, source):
    """读一个 OSV 全量 zip，写进库里。返回 (公告数, 受影响条目数)。"""
    n_adv = n_aff = 0
    with zipfile.ZipFile(zip_path) as z:
        for name in z.namelist():
            if not name.endswith(".json"):
                continue
            try:
                doc = json.loads(z.read(name))
            except Exception:
                continue
            vid = doc.get("id")
            if not vid:
                continue
            sev = ""
            for s in doc.get("severity") or []:
                if isinstance(s, dict) and s.get("score"):
                    sev = s["score"]
                    break
            if not sev and doc.get("database_specific", {}).get("severity"):
                sev = str(doc["database_specific"]["severity"])
            conn.execute(
                "INSERT OR REPLACE INTO advisory"
                " (id, ecosystem, summary, details, severity, aliases, published, modified, source)"
                " VALUES (?,?,?,?,?,?,?,?,?)",
                (
                    vid,
                    ecosystem,
                    doc.get("summary", ""),
                    doc.get("details", ""),
                    sev,
                    json.dumps(doc.get("aliases") or []),
                    doc.get("published", ""),
                    doc.get("modified", ""),
                    source,
                ),
            )
            n_adv += 1
            for af in doc.get("affected") or []:
                pkg = (af.get("package") or {}).get("name")
                if not pkg:
                    continue
                conn.execute(
                    "INSERT INTO affected (advisory_id, package, ecosystem, ranges, versions)"
                    " VALUES (?,?,?,?,?)",
                    (
                        vid,
                        pkg,
                        (af.get("package") or {}).get("ecosystem") or ecosystem,
                        json.dumps(af.get("ranges") or []),
                        json.dumps(af.get("versions") or []),
                    ),
                )
                n_aff += 1
    return n_adv, n_aff


def set_meta(conn, key, value):
    conn.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?,?)", (key, str(value)))


def main():
    if len(sys.argv) < 4:
        print(__doc__)
        print("usage: build.py <db.sqlite> <ecosystem> <zip> [<source>]")
        return 2
    db, ecosystem, zip_path = sys.argv[1], sys.argv[2], sys.argv[3]
    source = sys.argv[4] if len(sys.argv) > 4 else "osv-dump"
    if not os.path.exists(zip_path):
        print(f"missing zip: {zip_path}")
        return 1
    conn = open_db(db)
    adv, aff = ingest_zip(conn, zip_path, ecosystem, source)
    conn.commit()
    print(f"{ecosystem}: +{adv} advisories, +{aff} affected rows -> {db}")
    print("totals:", conn.execute("SELECT COUNT(*) FROM advisory").fetchone()[0],
          "advisories,", conn.execute("SELECT COUNT(*) FROM affected").fetchone()[0], "affected")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
