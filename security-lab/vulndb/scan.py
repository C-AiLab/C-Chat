"""拿本项目的两个锁文件，对着本地漏洞库扫一遍，出 JSON + Markdown。

Cargo.lock / package-lock.json 是"实际会装什么"的唯一事实，所以这里不读
package.json 的版本范围，也不读 Cargo.toml —— 只认锁住的版本。
"""

import json
import os
import sqlite3
import sys

from query import lookup


def scan_cargo(conn, lock_path):
    """Cargo.lock 是 TOML；这里只抠 [[package]] 块里的 name/version，不引入 toml 依赖。"""
    out = []
    name = version = None
    with open(lock_path, encoding="utf-8") as f:
        for line in f:
            line = line.strip()
            if line == "[[package]]":
                if name and version:
                    out.extend(_hits(conn, "crates.io", name, version))
                name = version = None
            elif line.startswith("name = "):
                name = line.split("=", 1)[1].strip().strip('"')
            elif line.startswith("version = "):
                version = line.split("=", 1)[1].strip().strip('"')
    if name and version:
        out.extend(_hits(conn, "crates.io", name, version))
    return out


def scan_npm(conn, lock_path):
    data = json.load(open(lock_path, encoding="utf-8"))
    pkgs = data.get("packages") or {}
    out = []
    for path, meta in pkgs.items():
        if not path or "node_modules/" not in path:
            continue
        name = meta.get("name") or path.split("node_modules/")[-1]
        version = (meta.get("version") or "").lstrip("v")
        if not version:
            continue
        out.extend(_hits(conn, "npm", name, version))
    return out


def _hits(conn, ecosystem, name, version):
    hits = lookup(conn, ecosystem, name, version)
    for h in hits:
        h["package"] = name
        h["version"] = version
        h["ecosystem"] = ecosystem
    return hits


def _dedupe(findings):
    """同一条漏洞在 OSV 里常常有多个 id（GHSA / CVE / RUSTSEC 互为别名），
    按"别名集合里最小的那个 id"归并，免得一个洞报三遍。"""
    groups = {}
    for f in findings:
        key = min([f["id"]] + list(f.get("aliases") or []))
        g = groups.setdefault(key, {"ids": set(), "summary": f["summary"],
                                    "severity": f["severity"], "published": f["published"],
                                    "packages": set()})
        g["ids"].add(f["id"])
        g["ids"].update(f.get("aliases") or [])
        g["packages"].add((f["ecosystem"], f["package"], f["version"]))
    return groups


def main():
    db, cargo_lock, npm_lock, outdir = sys.argv[1:5]
    conn = sqlite3.connect(db)
    findings = []
    if os.path.exists(cargo_lock):
        findings += scan_cargo(conn, cargo_lock)
    if os.path.exists(npm_lock):
        findings += scan_npm(conn, npm_lock)

    groups = _dedupe(findings)
    os.makedirs(outdir, exist_ok=True)
    # 落盘保留原始命中（未归并），方便机器消费
    json.dump(findings, open(os.path.join(outdir, "deps-findings.json"), "w", encoding="utf-8"),
              ensure_ascii=False, indent=2)

    by_pkg = {}
    for (eco, pkg, ver) in {p for f in findings for p in [((f["ecosystem"], f["package"], f["version"]))]}:
        by_pkg[(eco, pkg, ver)] = []

    # 每个包版本上命中的是哪些"洞"（已归并）
    pkg_to_keys = {}
    for f in findings:
        key = min([f["id"]] + list(f.get("aliases") or []))
        pkg_to_keys.setdefault((f["ecosystem"], f["package"], f["version"]), set()).add(key)

    lines = ["# 依赖漏洞扫描", "",
             f"- 命中 {len(findings)} 条原始记录，归并后 **{len(groups)} 个漏洞**",
             f"- 涉及 **{len(pkg_to_keys)} 个包版本**", ""]
    if not findings:
        lines.append("没有命中本地漏洞库里的任何已知漏洞。")
    for (eco, pkg, ver), keys in sorted(pkg_to_keys.items()):
        lines.append(f"## {pkg} {ver} ({eco})")
        for k in sorted(keys):
            g = groups[k]
            ids = ", ".join(sorted(g["ids"]))
            sev = (g["severity"] or "未标注").split("/")[0] if g["severity"] else "未标注"
            lines.append(f"- {k} · {sev} · {g['summary'] or ''} · {ids}")
        lines.append("")
    open(os.path.join(outdir, "deps-report.md"), "w", encoding="utf-8").write("\n".join(lines))
    print(f"{len(findings)} raw / {len(groups)} merged advisories / {len(pkg_to_keys)} package-versions -> {outdir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
