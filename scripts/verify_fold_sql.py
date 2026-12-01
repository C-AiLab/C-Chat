#!/usr/bin/env python3
"""Semantics check for the message-folding SQL (migration 006 + batch update).

Mirrors exactly what the Rust layer does, against a throwaway DB that first
replicates the PRE-migration schema (as an existing user's database), then
applies migration 006 the same way Database::run_migrations does.
"""
import sqlite3
import tempfile
import os

# Pre-migration schema of `messages` (subset of real columns is enough to
# validate the ALTER semantics).
OLD_SCHEMA = """
CREATE TABLE messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    chat_id TEXT NOT NULL,
    chat_type TEXT NOT NULL DEFAULT 'direct',
    sender_peer_id TEXT NOT NULL,
    sender_username TEXT,
    content_type TEXT NOT NULL DEFAULT 'text',
    content TEXT NOT NULL,
    timestamp TEXT NOT NULL DEFAULT (datetime('now')),
    is_sent INTEGER NOT NULL DEFAULT 1
);
"""
MIGRATION_006 = "ALTER TABLE messages ADD COLUMN is_folded INTEGER NOT NULL DEFAULT 0;"

d = tempfile.mkdtemp()
db = sqlite3.connect(os.path.join(d, "t.db"))
db.executescript(OLD_SCHEMA)
for i in range(4):
    db.execute("INSERT INTO messages (chat_id, sender_peer_id, sender_username, content, timestamp) "
               "VALUES ('PEER','PEER','alice',?,datetime('now'))", (f"m{i}",))
db.commit()

# --- apply migration 006 ---
db.executescript(MIGRATION_006)

# Default value applies to existing rows.
flags = [r[0] for r in db.execute("SELECT is_folded FROM messages ORDER BY id")]
assert flags == [0, 0, 0, 0], f"existing rows should default unfolded, got {flags}"

# New inserts also default to 0 without naming the column.
db.execute("INSERT INTO messages (chat_id, sender_peer_id, sender_username, content, timestamp) "
           "VALUES ('PEER','PEER','bob','new',datetime('now'))")

# --- the exact batch-update statement the Rust command builds ---
ids = [2, 3]
placeholders = ", ".join("?" for _ in ids)
sql = f"UPDATE messages SET is_folded = ?1 WHERE id IN ({placeholders})"
params = [1] + ids
n = db.execute(sql, params).rowcount
db.commit()
assert n == 2, f"expected 2 rows updated, got {n}"

rows = list(db.execute("SELECT id, is_folded, content FROM messages ORDER BY id"))
assert len(rows) == 5, "folding must never delete rows"
got = [r[1] for r in rows]
assert got == [0, 1, 1, 0, 0], f"fold flags wrong: {got}"

# --- unfold (flag = 0) ---
db.execute(sql, [0] + ids)
got = [r[0] for r in db.execute("SELECT is_folded FROM messages ORDER BY id")]
assert got == [0, 0, 0, 0, 0], f"unfold failed: {got}"

# --- history query shape: the SELECT used by get_messages includes the column ---
db.execute("CREATE TABLE file_transfers (id TEXT PRIMARY KEY, status TEXT, file_path TEXT)")
sel = ("SELECT m.id, m.is_folded FROM messages m "
       "LEFT JOIN file_transfers ft ON ft.id = '' WHERE m.chat_id = 'PEER' ORDER BY m.id DESC LIMIT 100")
assert len(list(db.execute(sel))) == 5

print("PASS: migration 006 + toggle_fold SQL semantics verified (5 rows intact, flags [0,1,1,0,0])")
