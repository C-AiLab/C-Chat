#!/usr/bin/env python3
"""Resolve messaging/mod.rs (8 blocks)."""
import subprocess
import sys

P = "/home/z/my-project/mwt/src-tauri/src/messaging/mod.rs"
src = open(P).read()

def rep(old, new, count=1):
    global src
    if old not in src:
        sys.exit(f"pattern not found:\n{old[:150]}")
    src = src.replace(old, new, count)

# ---- block 1: INSERT with delivery_state + mentions ------------------------
rep("""<<<<<<< cb78aae
    let delivery_state = if is_sent { "sent" } else { "pending" };
    let id = db
        .insert(
            "INSERT INTO messages (chat_id, chat_type, sender_peer_id, sender_username,
                 content_type, content, file_name, file_size, thumbnail, timestamp, is_sent, delivery_state, msg_id, transfer_id)
=======
    // `metadata.mentions` persisted as a JSON array ("[]" when empty).
    let mentions_json = serde_json::to_string(mentions).unwrap_or_else(|_| "[]".into());
    let id = db
        .insert(
            "INSERT INTO messages (chat_id, chat_type, sender_peer_id, sender_username,
                 content_type, content, file_name, file_size, thumbnail, timestamp, is_sent, msg_id, transfer_id, mentions)
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",""",
"""    let delivery_state = if is_sent { "sent" } else { "pending" };
    // `metadata.mentions` persisted as a JSON array ("[]" when empty).
    let mentions_json = serde_json::to_string(mentions).unwrap_or_else(|_| "[]".into());
    let id = db
        .insert(
            "INSERT INTO messages (chat_id, chat_type, sender_peer_id, sender_username,
                 content_type, content, file_name, file_size, thumbnail, timestamp, is_sent, delivery_state, msg_id, transfer_id, mentions)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",""")

# ---- block 2: SELECT column list --------------------------------------------
rep("""<<<<<<< cb78aae
                m.delivery_state, ft.status, ft.file_path
=======
                ft.status, ft.file_path, m.is_folded, m.is_recalled, m.recalled_at, m.mentions
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee""",
"""                m.delivery_state, ft.status, ft.file_path, m.is_folded, m.is_recalled, m.recalled_at, m.mentions""")

# ---- block 3: row mapping ----------------------------------------------------
rep("""<<<<<<< cb78aae
            delivery_state: r.get::<_, Option<String>>(14)?.unwrap_or_default(),
            file_status: r.get(15)?,
            transfer_path: r.get(16)?,
=======
            file_status: r.get(14)?,
            transfer_path: r.get(15)?,
            is_folded: r.get::<_, i64>(16)? != 0,
            is_recalled: r.get::<_, i64>(17)? != 0,
            recalled_at: r.get(18)?,
            mentions: parse_mentions(r.get(19)?),
            queued: None,
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee""",
"""            delivery_state: r.get::<_, Option<String>>(14)?.unwrap_or_default(),
            file_status: r.get(15)?,
            transfer_path: r.get(16)?,
            is_folded: r.get::<_, i64>(17)? != 0,
            is_recalled: r.get::<_, i64>(18)? != 0,
            recalled_at: r.get(19)?,
            mentions: parse_mentions(r.get(20)?),
            queued: None,""")

# ---- blocks 4-8 need line surgery -------------------------------------------
lines = src.split("\n")

def find_blocks():
    out, n = [], 0
    while n < len(lines):
        if lines[n].startswith("<<<<<<<"):
            m = n + 1
            while not lines[m].startswith("======="):
                m += 1
            q = m + 1
            while not lines[q].startswith(">>>>>>>"):
                q += 1
            out.append((n, m, q))
            n = q + 1
        else:
            n += 1
    return out

blocks = find_blocks()
assert len(blocks) == 5, [b[0]+1 for b in blocks]  # 4,5,6,7,8

# block 4: BOTH sides (ours' delivery machinery + '}' + mine's image/fold)
i, m, q = blocks[0]
ours, theirs = lines[i+1:m], lines[m+1:q]
lines[i:q+1] = ours + ["}", ""] + theirs

# block 5: telemetry capture + encrypt_chat (then patch size_bytes below)
i, m, q = find_blocks()[0]
theirs = lines[m+1:q]
head = [l for l in theirs if "tel_msg_id" in l or "payload.msg_id.clone()" in l or "payload.sender_peer_id.clone(), payload.chat_id.clone()" in l]
# ours: let Ok(req) = encrypt_chat(...) else { return;
lines[i:q+1] = [
    "    // Telemetry keys captured before the payload is moved into the request.",
    "    let (tel_msg_id, tel_sender, tel_receiver) =",
    "        (payload.msg_id.clone(), payload.sender_peer_id.clone(), payload.chat_id.clone());",
    "    let Ok(req) = encrypt_chat(&session, payload) else {",
    "        return;",
]

# block 6: async wrapper
i, m, q = find_blocks()[0]
lines[i:q+1] = [
    "/// Convenience text-only wrapper (live_tests). The command layer goes",
    "/// through [`send_group_typed`] so it can carry `metadata.mentions`.",
    "#[allow(dead_code)]",
    "pub async fn send_group<R: Runtime>(",
]

# block 7: ours' machinery + theirs' send_plugin_message (with .await)
i, m, q = find_blocks()[0]
ours, theirs = lines[i+1:m], lines[m+1:q]
theirs = [l for l in theirs]
fixed = []
for l in theirs:
    fixed.append(l)
lines[i:q+1] = ours + fixed

src = "\n".join(lines)

# send_plugin_message group path needs .await now that send_group_typed is async
rep("""    if chat_type == "group" {
        send_group_typed(state, app, chat_id, content_type, content, Vec::new())
    } else {""",
"""    if chat_type == "group" {
        send_group_typed(state, app, chat_id, content_type, content, Vec::new()).await
    } else {""")

# block 8: Result signature + master's encode + mine's telemetry
rep("""<<<<<<< cb78aae
) -> Result<(), String> {
    let plain = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
    let ct = e2e::encrypt_with_key(msg_key, &plain).map_err(|e| e.to_string())?;
=======
) {
    let Ok(plain) = serde_json::to_vec(payload) else { return };
    let Ok(ct) = e2e::encrypt_with_key(msg_key, &plain) else { return };
    // Dev telemetry for the group send: gossip mesh transport, ciphertext
    // size on the wire, group-session AES-256-GCM.
    state.telemetry.record(crate::telemetry::MessageTelemetry {
        msg_id: payload.msg_id.clone(),
        direction: "sent".into(),
        sender: payload.sender_peer_id.clone(),
        receiver: topic.to_string(),
        transport: "gossip".into(),
        size_bytes: ct.len() as u64,
        latency_ms: None,
        encryption: "AES-256-GCM / Group session".into(),
        timestamp: chrono::Utc::now().to_rfc3339(),
    });
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee""",
""") -> Result<(), String> {
    let plain = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
    let ct = e2e::encrypt_with_key(msg_key, &plain).map_err(|e| e.to_string())?;
    // Dev telemetry for the group send: gossip mesh transport, ciphertext
    // size on the wire, group-session AES-256-GCM.
    state.telemetry.record(crate::telemetry::MessageTelemetry {
        msg_id: payload.msg_id.clone(),
        direction: "sent".into(),
        sender: payload.sender_peer_id.clone(),
        receiver: topic.to_string(),
        transport: "gossip".into(),
        size_bytes: ct.len() as u64,
        latency_ms: None,
        encryption: "AES-256-GCM / Group session".into(),
        timestamp: chrono::Utc::now().to_rfc3339(),
    });""")

# ---- async-ify send_group_typed + wrapper body + callers ---------------------
rep("pub fn send_group_typed<R: Runtime>(", "pub async fn send_group_typed<R: Runtime>(")
rep('    send_group_typed(state, app, topic, "text", content, Vec::new())\n}',
    '    send_group_typed(state, app, topic, "text", content, Vec::new()).await\n}')

# deliver_encrypted telemetry: ct no longer in scope (encrypt_chat wraps it) —
# report the b64 ciphertext length that actually goes on the wire.
rep("""    // Dev telemetry: record the outgoing message the moment it enters the
    // pipeline. Transport starts as "queued" — the network layer refines it
    // (lan/direct/relay) once the frame is actually on the wire, and adds the
    // measured write→ack latency there too.
    state.telemetry.record(crate::telemetry::MessageTelemetry {
        msg_id: tel_msg_id,
        direction: "sent".into(),
        sender: tel_sender,
        receiver: tel_receiver,
        transport: "queued".into(),
        size_bytes: ct.len() as u64,""",
"""    let wire_bytes = match &req {
        WireRequest::Encrypted { ciphertext } => ciphertext.len() as u64,
        _ => 0,
    };
    // Dev telemetry: record the outgoing message the moment it enters the
    // pipeline. Transport starts as "queued" — the network layer refines it
    // (lan/direct/relay) once the frame is actually on the wire, and adds the
    // measured write→ack latency there too.
    state.telemetry.record(crate::telemetry::MessageTelemetry {
        msg_id: tel_msg_id,
        direction: "sent".into(),
        sender: tel_sender,
        receiver: tel_receiver,
        transport: "queued".into(),
        size_bytes: wire_bytes,""")

# ---- re-add the sync fire-and-forget publish (recall path uses it) ----------
mine_orig = subprocess.run(
    ["git", "-C", "/home/z/my-project", "show",
     "f179634:c-chat/src-tauri/src/messaging/mod.rs"],
    capture_output=True, text=True, check=True).stdout
# find the exact doc + fn of the non-ack publish in my line
s = mine_orig.index("pub fn publish_group_envelope(")
# back up to its doc comment
doc_start = mine_orig.rindex("///", 0, s)
doc_start = mine_orig.rindex("\n", 0, doc_start) + 1
# find function end: the closing "}" at column 0 after s
e = mine_orig.index("\n}\n", s) + 3
publish_fn = mine_orig[doc_start:e]

anchor = """/// Encrypt a signed RosterOp with the op key, wrap in a k=1 envelope, publish."""
if anchor not in src:
    sys.exit("publish_group_op anchor not found")
src = src.replace(anchor, publish_fn + "\n" + anchor, 1)

open(P, "w").write(src)
bad = [l for l in src.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
print("messaging markers left:", len(bad))
for probe in ["delivery_state", "publish_group_envelope_ack", "send_plugin_message",
              "read_image_data", "toggle_fold_messages", "resend_group_message",
              "resend_direct_message", "flush_group_queue", "mark_delivered_by_msg_id",
              "emit_message_status", "set_message_delivery", "get_message(",
              "parse_mentions", "wire_bytes", "async fn send_group_typed"]:
    print(probe, ":", src.count(probe))
