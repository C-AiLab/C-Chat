#!/usr/bin/env python3
"""Fix the 10 cargo errors + 3 warnings found in the merged tree."""
import subprocess
import sys

MW = "/home/z/my-project/mwt"

def rep(path, old, new):
    src = open(path).read()
    if old not in src:
        if new in src:
            return  # already applied (idempotent replay)
        sys.exit(f"{path}: pattern not found:\n{old[:150]}")
    open(path, "w").write(src.replace(old, new))

# 1. events.rs: drop the duplicate PRIVACY_REJECTED (keep master's at the top)
rep(f"{MW}/src-tauri/src/events.rs",
"""pub const GROUP_RECEIPT: &str = "group-receipt";
/// A peer refused our connection because its privacy mode forbids relayed
/// traffic. The payload is the peer id (string).
pub const PRIVACY_REJECTED: &str = "privacy-rejected";
""",
"""pub const GROUP_RECEIPT: &str = "group-receipt";
""")
print("1. events.rs: duplicate PRIVACY_REJECTED removed")

# 2a. network: dedupe shutdown_reply declaration
rep(f"{MW}/src-tauri/src/network/mod.rs",
"""    let mut shutdown_reply: Option<oneshot::Sender<()>> = None;

    let mut shutdown_reply: Option<oneshot::Sender<()>> = None;
    loop {""",
"""    let mut shutdown_reply: Option<oneshot::Sender<()>> = None;
    loop {""")
print("2a. network: duplicate shutdown_reply removed")

# 2b. network: Ordering import -> test-only, fully qualified at the 2 use sites
rep(f"{MW}/src-tauri/src/network/mod.rs",
"use std::sync::atomic::Ordering;\n", "")
rep(f"{MW}/src-tauri/src/network/mod.rs",
"            self.accepted.fetch_add(1, Ordering::SeqCst);",
"            self.accepted\n                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);")
rep(f"{MW}/src-tauri/src/network/mod.rs",
"            accepted.load(Ordering::SeqCst),",
"            accepted.load(std::sync::atomic::Ordering::SeqCst),")
print("2b. network: Ordering import removed, test uses qualified")

# 3. main.rs: re-add the tray section (dropped with mine's block-962 side)
mine_main = subprocess.run(
    ["git", "-C", "/home/z/my-project", "show", "f179634:c-chat/src-tauri/src/main.rs"],
    capture_output=True, text=True, check=True).stdout
lines = mine_main.split("\n")
start = next(n for n, l in enumerate(lines)
             if l.startswith("// ---") and "Tray" in lines[n + 1])
# section runs to build_tray's closing '}' (first ^} after the fn)
fn_line = next(n for n in range(start, len(lines)) if lines[n].startswith("fn build_tray"))
end = next(n for n in range(fn_line, len(lines)) if lines[n] == "}")
tray = "\n".join(lines[start:end + 1])
src = open(f"{MW}/src-tauri/src/main.rs").read()
if "fn build_tray" not in src:
    if not src.endswith("\n"):
        src += "\n"
    src += "\n" + tray + "\n"
    open(f"{MW}/src-tauri/src/main.rs", "w").write(src)
print("3. main.rs: tray section re-added")

# 4a. messaging: add file_message_id (master helper used by files/mod.rs)
rep(f"{MW}/src-tauri/src/messaging/mod.rs",
"""/// Fetch a single message row (used to return the authoritative delivery state
/// after a queued send/retry).""",
"""/// The local message-row id associated with a file transfer (for the
/// file-status event when an offer fails to route).
pub fn file_message_id(db: &Database, transfer_id: &str) -> Option<i64> {
    db.query_row(
        "SELECT id FROM messages WHERE transfer_id = ?1 ORDER BY id DESC LIMIT 1",
        &[&transfer_id],
        |r| r.get(0),
    )
    .ok()
}

/// Fetch a single message row (used to return the authoritative delivery state
/// after a queued send/retry).""")
print("4a. messaging: file_message_id added")

# 4b. messaging: get_message — extend SQL + mapping with my line's columns
rep(f"{MW}/src-tauri/src/messaging/mod.rs",
"""        "SELECT m.id, m.chat_id, m.chat_type, m.sender_peer_id, m.sender_username, m.content_type,
                m.content, m.file_name, m.file_size, m.thumbnail, m.timestamp, m.is_sent, m.msg_id, m.transfer_id,
                m.delivery_state, ft.status, ft.file_path
         FROM messages m
         LEFT JOIN file_transfers ft ON ft.id = m.transfer_id AND m.transfer_id != ''
         WHERE m.id = ?1",
        &[&id],
        |r| Ok(MessageRow {
            id: r.get(0)?,
            chat_id: r.get(1)?,
            chat_type: r.get(2)?,
            sender_peer_id: r.get(3)?,
            sender_username: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            content_type: r.get(5)?,
            content: r.get(6)?,
            file_name: r.get(7)?,
            file_size: r.get::<_, Option<i64>>(8)?.map(|v| v as u64),
            thumbnail: r.get(9)?,
            timestamp: r.get(10)?,
            is_sent: r.get::<_, i64>(11)? != 0,
            msg_id: r.get(12)?,
            transfer_id: r.get(13)?,
            delivery_state: r.get::<_, Option<String>>(14)?.unwrap_or_default(),
            file_status: r.get(15)?,
            transfer_path: r.get(16)?,
        }),
    )""",
"""        "SELECT m.id, m.chat_id, m.chat_type, m.sender_peer_id, m.sender_username, m.content_type,
                m.content, m.file_name, m.file_size, m.thumbnail, m.timestamp, m.is_sent, m.msg_id, m.transfer_id,
                m.delivery_state, ft.status, ft.file_path,
                m.is_folded, m.is_recalled, m.recalled_at, m.mentions
         FROM messages m
         LEFT JOIN file_transfers ft ON ft.id = m.transfer_id AND m.transfer_id != ''
         WHERE m.id = ?1",
        &[&id],
        |r| Ok(MessageRow {
            id: r.get(0)?,
            chat_id: r.get(1)?,
            chat_type: r.get(2)?,
            sender_peer_id: r.get(3)?,
            sender_username: r.get::<_, Option<String>>(4)?.unwrap_or_default(),
            content_type: r.get(5)?,
            content: r.get(6)?,
            file_name: r.get(7)?,
            file_size: r.get::<_, Option<i64>>(8)?.map(|v| v as u64),
            thumbnail: r.get(9)?,
            timestamp: r.get(10)?,
            is_sent: r.get::<_, i64>(11)? != 0,
            msg_id: r.get(12)?,
            transfer_id: r.get(13)?,
            delivery_state: r.get::<_, Option<String>>(14)?.unwrap_or_default(),
            file_status: r.get(15)?,
            transfer_path: r.get(16)?,
            is_folded: r.get::<_, i64>(17)? != 0,
            is_recalled: r.get::<_, i64>(18)? != 0,
            recalled_at: r.get(19)?,
            mentions: parse_mentions(r.get(20)?),
            queued: None,
        }),
    )""")
print("4b. messaging: get_message extended")

# 4c. messaging: resend_direct_message ChatPayload — msg_id/mentions from the row
rep(f"{MW}/src-tauri/src/messaging/mod.rs",
"""        sender_peer_id: state.peer_id_str.clone(),
        sender_username: row.sender_username.clone(),
        timestamp: row.timestamp.clone(),
    };""",
"""        sender_peer_id: state.peer_id_str.clone(),
        sender_username: row.sender_username.clone(),
        timestamp: row.timestamp.clone(),
        msg_id: row.msg_id.clone(),
        mentions: row.mentions.clone(),
    };""")
print("4c. messaging: resend ChatPayload completed")

# 4d. messaging: resend_group_message GroupPayload — mentions from the row
rep(f"{MW}/src-tauri/src/messaging/mod.rs",
"""        timestamp: row.timestamp.clone(),
        msg_id: row.msg_id.clone(),
        roster_version: group.roster_version,
        signature: String::new(),
    };""",
"""        timestamp: row.timestamp.clone(),
        msg_id: row.msg_id.clone(),
        roster_version: group.roster_version,
        signature: String::new(),
        mentions: row.mentions.clone(),
    };""")
print("4d. messaging: resend GroupPayload completed")

# 4e. messaging: sync publish_group_envelope — Publish now carries `reply`
rep(f"{MW}/src-tauri/src/messaging/mod.rs",
"""    let Ok(data) = serde_json::to_vec(&envelope) else { return };
    let _ = state.net_tx.send(NetCommand::Publish {
        topic: topic.to_string(),
        data,
    });
}""",
"""    let Ok(data) = serde_json::to_vec(&envelope) else { return };
    let _ = state.net_tx.send(NetCommand::Publish {
        topic: topic.to_string(),
        data,
        reply: None,
    });
}""")
print("4e. messaging: sync Publish carries reply: None")

# 5. commands: group branch needs .await (send_group_typed is async)
rep(f"{MW}/src-tauri/src/commands/mod.rs",
'        messaging::send_group_typed(&state, &app, &chat_id, "text", content, mentions)\n',
'        messaging::send_group_typed(&state, &app, &chat_id, "text", content, mentions).await\n')
print("5. commands: send_group_typed .await")

# 6. account.rs: capture the privacy flag before the struct moves `database`
rep(f"{MW}/src-tauri/src/account.rs",
"""    let (net_tx, net_rx) = mpsc::unbounded_channel();
    let state = Arc::new(AppState {""",
"""    let (net_tx, net_rx) = mpsc::unbounded_channel();
    // Privacy-mode snapshot: the relay mode is bound when the endpoint
    // starts, so a runtime toggle only applies after a restart.
    let privacy_mode =
        crate::user::get_setting(&database, "privacy_mode").as_deref() == Some("1");
    let state = Arc::new(AppState {""")
rep(f"{MW}/src-tauri/src/account.rs",
"""        privacy_mode_active: std::sync::atomic::AtomicBool::new(
            crate::user::get_setting(&database, "privacy_mode").as_deref() == Some("1"),
        ),""",
"""        privacy_mode_active: std::sync::atomic::AtomicBool::new(privacy_mode),""")
print("6. account.rs: privacy flag captured before move")
print("\nALL RUST FIXES APPLIED")
