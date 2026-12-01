#!/usr/bin/env python3
"""search-perf bench: trigram FTS5 vs LIKE baseline.

方法论镜像 2026-11-21 配对实验：同进程、同数据、交替采样、p50、两轮看漂移。
N ∈ {1000, 5000, 20000, 50000}，查询类：高命中×2 / 零命中 / CJK / file_name / JOIN 陷阱。
语义断言（不计时）：trigram 子串语义、<3 字符下限、unicode61 反例、大小写折叠。
成本：rebuild 耗时、磁盘增量、触发器写放大。

引擎：python sqlite3（报告版本）；产品引擎为 libsqlite3-sys 0.28.0 bundled（FTS5 已确认开启）。
"""
import os
import random
import shutil
import sqlite3
import statistics
import time

BASE = "/tmp/searchbench"
NS = [1000, 5000, 20000, 50000]
LIMIT = 30
SAMPLES_MAIN = 100
SAMPLES_TRAP = 30

SENTENCES = [
    "lorem ipsum dolor sit amet, this message explains the relay protocol in detail",
    "lorem ipsum consectetur adipiscing elit, the message queue drained after the retry",
    "lorem ipsum sed do eiusmod tempor, a message arrived while the socket was reconnecting",
    "lorem ipsum ut labore et dolore, the message was queued behind a large file transfer",
    "lorem ipsum incididunt ut labore, every message carries a sequence number now",
    "lorem ipsum quis nostrud exercitation, the message log rotated at midnight",
    "lorem ipsum duis aute irure dolor, one message got duplicated across the bridge",
    "lorem ipsum excepteur sint occaecat, the message was signed before delivery",
    "lorem ipsum sunt in culpa qui officia, a stale message was finally acked today",
    "lorem ipsum mollit anim id est laborum, this message closes the sync handshake",
]
CJK_HIT = "今天天气很好"
CJK_FILLER = [
    "我们讨论一下这个方案吧，晚上同步结论",
    "文档我看过了，有两处细节需要再确认",
    "这个版本先发灰度，观察一天再说",
    "会议纪要整理好了，稍后发你一份",
]
FILE_NAMES = [f"report-{k}.pdf" for k in range(10)] + [f"attachment-{k}.zip" for k in range(6)]

DDL = """
CREATE TABLE messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    chat_id TEXT NOT NULL,
    chat_type TEXT NOT NULL DEFAULT 'direct',
    sender_peer_id TEXT NOT NULL,
    sender_username TEXT,
    content_type TEXT NOT NULL DEFAULT 'text',
    content TEXT NOT NULL,
    file_name TEXT,
    file_size INTEGER,
    thumbnail TEXT,
    timestamp TEXT NOT NULL DEFAULT (datetime('now')),
    is_sent INTEGER NOT NULL DEFAULT 1,
    is_recalled INTEGER NOT NULL DEFAULT 0,
    msg_id TEXT
);
CREATE INDEX idx_messages_chat_id ON messages(chat_id, timestamp);
CREATE INDEX idx_messages_msg_id ON messages(msg_id);
"""

TRI_FTS = """
CREATE VIRTUAL TABLE message_fts USING fts5(
    content, file_name,
    content='messages', content_rowid='id',
    tokenize='trigram'
);
"""

TRIGGERS = """
CREATE TRIGGER messages_fts_ai AFTER INSERT ON messages BEGIN
  INSERT INTO message_fts(rowid, content, file_name) VALUES (new.id, new.content, new.file_name);
END;
CREATE TRIGGER messages_fts_ad AFTER DELETE ON messages BEGIN
  INSERT INTO message_fts(message_fts, rowid, content, file_name)
  VALUES ('delete', old.id, old.content, old.file_name);
END;
CREATE TRIGGER messages_fts_au AFTER UPDATE OF content, file_name ON messages BEGIN
  INSERT INTO message_fts(message_fts, rowid, content, file_name)
  VALUES ('delete', old.id, old.content, old.file_name);
  INSERT INTO message_fts(rowid, content, file_name) VALUES (new.id, new.content, new.file_name);
END;
"""

LIKE_SQL = (
    "SELECT id, content, file_name FROM messages "
    "WHERE is_recalled = 0 AND (content LIKE ?1 ESCAPE '\\' OR file_name LIKE ?1 ESCAPE '\\') "
    "ORDER BY id DESC LIMIT ?2"
)
STAGE1_SQL = (
    "SELECT rowid FROM message_fts WHERE message_fts MATCH ?1 "
    "ORDER BY rowid DESC LIMIT ?2"
)
TRAP_SQL = (
    "SELECT m.id, m.content FROM messages m "
    "JOIN message_fts f ON f.rowid = m.id "
    "WHERE message_fts MATCH ?1 ORDER BY m.id DESC LIMIT 30"
)
INS_SQL = ("INSERT INTO messages (chat_id, chat_type, sender_peer_id, sender_username, content_type,"
           " content, file_name, file_size, thumbnail, timestamp, is_sent, is_recalled, msg_id)"
           f" VALUES ({','.join(['?'] * 13)})")


def like_pattern(q: str) -> str:
    return "%" + q.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_") + "%"


def match_str(q: str) -> str:
    return '"' + q.replace('"', '""') + '"'


def make_rows(n, rng):
    rows = []
    for i in range(n):
        body = rng.choice(SENTENCES)
        if rng.random() < 0.30:  # 偶尔双句，拉开行长分布
            body = body + ". " + rng.choice(SENTENCES)
        if rng.random() < 0.12:
            body = CJK_HIT + "，" + rng.choice(CJK_FILLER) + ". " + body
        elif rng.random() < 0.10:
            body = rng.choice(CJK_FILLER) + ". " + body
        fname = rng.choice(FILE_NAMES) if rng.random() < 0.12 else None
        rows.append((
            f"chat-{i % 40}", "direct" if i % 3 else "group",
            f"peer-{i % 17}", f"user-{i % 23}", "text", body, fname,
            (len(fname) * 37) if fname else None, None,
            "2026-11-21 12:00:00", 1, 0, f"mid-{i:07d}",
        ))
    return rows


def timed(conn, sql, params):
    t0 = time.perf_counter_ns()
    cur = conn.execute(sql, params)
    cur.fetchall()
    return (time.perf_counter_ns() - t0) / 1e6


def two_stage(conn, q):
    t0 = time.perf_counter_ns()
    ids = [r[0] for r in conn.execute(STAGE1_SQL, (match_str(q), LIMIT)).fetchall()]
    if not ids:
        return (time.perf_counter_ns() - t0) / 1e6, 0
    ph = ",".join("?" * len(ids))
    conn.execute(
        f"SELECT id, content, timestamp FROM messages WHERE id IN ({ph}) ORDER BY id DESC",
        ids,
    ).fetchall()
    return (time.perf_counter_ns() - t0) / 1e6, len(ids)


def build_db(path, n, rng_seed, fts):
    if os.path.exists(path):
        os.remove(path)
    for suffix in ("-wal", "-shm"):
        if os.path.exists(path + suffix):
            os.remove(path + suffix)
    conn = sqlite3.connect(path)
    conn.execute("PRAGMA journal_mode=WAL")
    conn.executescript(DDL)
    conn.executemany(INS_SQL, make_rows(n, random.Random(rng_seed)))
    conn.commit()
    if fts:
        t0 = time.perf_counter_ns()
        conn.executescript(TRI_FTS)
        conn.execute("INSERT INTO message_fts(message_fts) VALUES('rebuild')")
        conn.commit()
        build_ms = (time.perf_counter_ns() - t0) / 1e6
    else:
        build_ms = None
    conn.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    size = os.path.getsize(path)
    return conn, build_ms, size


def main():
    shutil.rmtree(BASE, ignore_errors=True)
    os.makedirs(BASE)
    print(f"engine: sqlite {sqlite3.sqlite_version} (python {__import__('sys').version.split()[0]})")
    rng_seed = 20261121
    results = {}

    for n in NS:
        print(f"\n===== N={n} =====")
        # --- LIKE 基线（无 FTS 的干净副本）---
        conn_like, _, size_base = build_db(f"{BASE}/like_{n}.db", n, rng_seed, fts=False)
        # --- trigram ---
        conn_tri, tri_ms, size_tri = build_db(f"{BASE}/tri_{n}.db", n, rng_seed, fts=True)
        print(f"size base={size_base/1e6:.1f}MB tri={size_tri/1e6:.1f}MB "
              f"(+{(size_tri-size_base)/size_base*100:.0f}%)  rebuild={tri_ms:.0f}ms")

        # --- unicode61 对照（语义反例 + 体积）---
        conn_tri.executescript(
            "CREATE VIRTUAL TABLE message_fts_u61 USING fts5(content, file_name,"
            " content='messages', content_rowid='id');"
        )
        t0 = time.perf_counter_ns()
        conn_tri.execute("INSERT INTO message_fts_u61(message_fts_u61) VALUES('rebuild')")
        conn_tri.commit()
        u61_ms = (time.perf_counter_ns() - t0) / 1e6
        conn_tri.execute("PRAGMA wal_checkpoint(TRUNCATE)")
        size_u61 = os.path.getsize(f"{BASE}/tri_{n}.db")
        print(f"u61 rebuild={u61_ms:.0f}ms  size(after add)={size_u61/1e6:.1f}MB")

        # --- 语义断言（50k 一次即可，其余 N 跳过）---
        if n == NS[-1]:
            m = match_str
            n_tri_lorem = conn_tri.execute(
                "SELECT count(*) FROM message_fts WHERE message_fts MATCH ?", (m("lorem"),)).fetchone()[0]
            n_u61_lorem = conn_tri.execute(
                "SELECT count(*) FROM message_fts_u61 WHERE message_fts_u61 MATCH ?", (m("lorem"),)).fetchone()[0]
            n_like_lorem = conn_like.execute(
                "SELECT count(*) FROM messages WHERE content LIKE ?", ("%lorem%",)).fetchone()[0]
            n_tri_orem = conn_tri.execute(
                "SELECT count(*) FROM message_fts WHERE message_fts MATCH ?", (m("orem"),)).fetchone()[0]
            n_u61_orem = conn_tri.execute(
                "SELECT count(*) FROM message_fts_u61 WHERE message_fts_u61 MATCH ?", (m("orem"),)).fetchone()[0]
            n_tri_cjk2 = conn_tri.execute(
                "SELECT count(*) FROM message_fts WHERE message_fts MATCH ?", (m("天气"),)).fetchone()[0]
            n_like_cjk2 = conn_like.execute(
                "SELECT count(*) FROM messages WHERE content LIKE ?", (("%天气%"),)).fetchone()[0]
            n_tri_cjk4 = conn_tri.execute(
                "SELECT count(*) FROM message_fts WHERE message_fts MATCH ?", (m("天气很好"),)).fetchone()[0]
            n_tri_case = conn_tri.execute(
                "SELECT count(*) FROM message_fts WHERE message_fts MATCH ?", (m("LOREM IPSUM DOLOR"),)).fetchone()[0]
            n_tri_file = conn_tri.execute(
                "SELECT count(*) FROM message_fts WHERE message_fts MATCH ?", (m("port-3"),)).fetchone()[0]
            n_like_file = conn_like.execute(
                "SELECT count(*) FROM messages WHERE file_name LIKE ?", ("%port-3%",)).fetchone()[0]
            print("SEMANTIC: substring 'orem' tri=%d u61=%d | 'lorem' tri=%d u61=%d like=%d"
                  % (n_tri_orem, n_u61_orem, n_tri_lorem, n_u61_lorem, n_like_lorem))
            print("SEMANTIC: CJK2 '天气' tri=%d like=%d | CJK4 '天气很好' tri=%d | case-fold %d | file 'port-3' tri=%d like=%d"
                  % (n_tri_cjk2, n_like_cjk2, n_tri_cjk4, n_tri_case, n_tri_file, n_like_file))
            for title, sql, params in (
                ("stage1 plan", "EXPLAIN QUERY PLAN " + STAGE1_SQL, (match_str("message"), LIMIT)),
                ("trap plan", "EXPLAIN QUERY PLAN " + TRAP_SQL, (match_str("message"),)),
            ):
                plan = [r[3] for r in conn_tri.execute(sql, params).fetchall()]
                print(f"EQP {title}: " + " | ".join(plan))

        # --- 交替采样（run1 / run2）---
        classes = [
            ("like_hi1 'message'", lambda c: timed(c, LIKE_SQL, (like_pattern("message"), LIMIT))),
            ("like_hi2 'lorem ipsum'", lambda c: timed(c, LIKE_SQL, (like_pattern("lorem ipsum"), LIMIT))),
            ("like_zz 'absent_token_zzz'", lambda c: timed(c, LIKE_SQL, (like_pattern("absent_token_zzz"), LIMIT))),
            ("tri2s_hi1 'message'", lambda c: two_stage(c, "message")[0]),
            ("tri2s_hi2 'lorem ipsum'", lambda c: two_stage(c, "lorem ipsum")[0]),
            ("tri2s_zz 'absent_token_zzz'", lambda c: two_stage(c, "absent_token_zzz")[0]),
            ("tri2s_cjk4 '天气很好'", lambda c: two_stage(c, "天气很好")[0]),
            ("tri2s_cjkzz '不存在的组合'", lambda c: two_stage(c, "不存在的组合")[0]),
            ("tri2s_file 'port-3'", lambda c: two_stage(c, "port-3")[0]),
            ("like_cjk2 '天气'(回退)", lambda c: timed(c, LIKE_SQL, (like_pattern("天气"), LIMIT))),
        ]
        runs = {}
        for run in (1, 2):
            samples = {name: [] for name, _ in classes}
            for _ in range(SAMPLES_MAIN):
                for name, fn in classes:
                    samples[name].append(fn(conn_tri if name.startswith("tri") else conn_like))
            # JOIN 陷阱单独少量采样
            trap = []
            for _ in range(SAMPLES_TRAP):
                trap.append(timed(conn_tri, TRAP_SQL, (match_str("message"),)))
            runs[run] = ({name: statistics.median(v) for name, v in samples.items()},
                         statistics.median(trap))
        r1, t1 = runs[1]
        r2, t2 = runs[2]
        print(f"{'query':34s} {'run1 p50':>9s} {'run2 p50':>9s}")
        for name, _ in classes:
            print(f"  {name:32s} {r1[name]:9.3f} {r2[name]:9.3f}")
        trap_label = "TRAP join+order <message>"
        print(f"  {trap_label:32s} {t1:9.3f} {t2:9.3f}  (n={SAMPLES_TRAP})")
        results[n] = (r1, r2, t1, t2, size_base, size_tri, tri_ms)

        # --- 写放大：触发器开 vs 关 ---
        conn_nofts = sqlite3.connect(f"{BASE}/like_{n}.db")
        conn_tri.executescript(TRIGGERS)
        extra = make_rows(3000, random.Random(rng_seed + 1))
        ins = INS_SQL
        for conn, label in ((conn_nofts, "nofts"), (conn_tri, "tri+trig")):
            t0 = time.perf_counter_ns()
            conn.executemany(ins, extra)
            conn.commit()
            results.setdefault("insert", {})[f"{n}/{label}"] = (time.perf_counter_ns() - t0) / 1e6 / 3000 * 1000
        print(f"insert µs/row: nofts={results['insert'][f'{n}/nofts']:.0f}  "
              f"tri+triggers={results['insert'][f'{n}/tri+trig']:.0f}")
        conn_like.close()
        conn_tri.close()
        conn_nofts.close()

    print("\nBENCH DONE")


if __name__ == "__main__":
    main()
