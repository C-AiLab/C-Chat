#!/usr/bin/env python3
"""Resolve db/mod.rs: union migrations, master's delivery_state -> 012."""
import sys

P = "/home/z/my-project/mwt/src-tauri/src/db/mod.rs"
src = open(P).read()

OLD1 = """<<<<<<< cb78aae
    ("006_message_delivery_state", MESSAGE_DELIVERY_STATE_SQL),
=======
    ("006_message_folding", MESSAGE_FOLDING_SQL),
    ("007_plugin_system", PLUGIN_SYSTEM_SQL),
    ("008_permission_states", PERMISSION_STATES_SQL),
    ("009_privileged_extensions", PRIVILEGED_EXTENSIONS_SQL),
    ("010_message_recall", MESSAGE_RECALL_SQL),
    ("011_message_mentions", MESSAGE_MENTIONS_SQL),
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee"""
NEW1 = """    ("006_message_folding", MESSAGE_FOLDING_SQL),
    ("007_plugin_system", PLUGIN_SYSTEM_SQL),
    ("008_permission_states", PERMISSION_STATES_SQL),
    ("009_privileged_extensions", PRIVILEGED_EXTENSIONS_SQL),
    ("010_message_recall", MESSAGE_RECALL_SQL),
    ("011_message_mentions", MESSAGE_MENTIONS_SQL),
    ("012_message_delivery_state", MESSAGE_DELIVERY_STATE_SQL),"""

OLD2 = """<<<<<<< cb78aae
// Migration 006: per-message delivery state. Outgoing messages start as
// "pending" and only flip to "sent" once the transport (direct) or a group
// receipt confirms delivery. "failed" is surfaced in the UI as a retryable
// red exclamation mark.
const MESSAGE_DELIVERY_STATE_SQL: &str = r#"
ALTER TABLE messages ADD COLUMN delivery_state TEXT NOT NULL DEFAULT '';
UPDATE messages SET delivery_state = 'sent' WHERE is_sent = 1;
UPDATE messages SET delivery_state = 'pending' WHERE is_sent = 0;
=======
// Migration 006: message folding (UI-only hiding of clutter)."""
NEW2 = """// Migration 006: message folding (UI-only hiding of clutter)."""

if OLD1 not in src or OLD2 not in src:
    sys.exit("db/mod.rs patterns not found")
src = src.replace(OLD1, NEW1).replace(OLD2, NEW2)

# append master's const (renumbered) right before the MIGRATIONS array doc
ANCHOR = "/// Each entry is (name, sql). Migrations are applied in order, skipping any"
CONST = """// Migration 012: per-message delivery state (privacy/hardening line).
// Outgoing messages start as "pending" and only flip to "sent" once the
// transport (direct) or a group receipt confirms delivery. "failed" is
// surfaced in the UI as a retryable red exclamation mark.
const MESSAGE_DELIVERY_STATE_SQL: &str = r#"
ALTER TABLE messages ADD COLUMN delivery_state TEXT NOT NULL DEFAULT '';
UPDATE messages SET delivery_state = 'sent' WHERE is_sent = 1;
UPDATE messages SET delivery_state = 'pending' WHERE is_sent = 0;
"#;

"""
if ANCHOR not in src:
    sys.exit("anchor not found")
src = src.replace(ANCHOR, CONST + ANCHOR, 1)

# drop the trailing marker of block 2
lines = [l for l in src.split("\n") if not l.startswith(">>>>>>> baac8347")]
src = "\n".join(lines)
open(P, "w").write(src)

bad = [l for l in src.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
print("db/mod.rs markers left:", len(bad))
for probe in ["012_message_delivery_state", "MESSAGE_DELIVERY_STATE_SQL", "011_message_mentions"]:
    print(probe, "present:", probe in src)
