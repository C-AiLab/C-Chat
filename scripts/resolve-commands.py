#!/usr/bin/env python3
"""Resolve commands/mod.rs (4 blocks): mine's AccountManager pattern +
master's retry/abort commands adapted; drop master's get_network_status
(mine has get_net_status)."""
import sys

P = "/home/z/my-project/mwt/src-tauri/src/commands/mod.rs"
src = open(P).read()

def rep(old, new):
    global src
    if old not in src:
        sys.exit(f"pattern not found:\n{old[:150]}")
    src = src.replace(old, new)

# Block 594: mine (mentions-aware group send)
rep("""<<<<<<< cb78aae
        messaging::send_group(&state, &app, &chat_id, content).await
=======
        messaging::send_group_typed(&state, &app, &chat_id, "text", content, mentions)
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee""",
"""        messaging::send_group_typed(&state, &app, &chat_id, "text", content, mentions)""")

# Block 615: mine's three commands + master's retry_message (mgr-adapted)
rep("""<<<<<<< cb78aae
/// Retry an outgoing message that is still pending/failed. Direct text
/// messages reuse their original row; group messages keep their original
/// id/msg_id, so the receiver deduplicates the re-publish.
#[tauri::command]
pub async fn retry_message(
    state: State<'_, Arc<AppState>>,
    app: tauri::AppHandle,
    message_id: i64,
) -> Result<messaging::MessageRow, String> {
    let row = messaging::get_message(&state.db, message_id)
        .ok_or_else(|| "message not found".to_string())?;
    if row.sender_peer_id != state.peer_id_str {
        return Err("can only retry your own messages".into());
    }
    match row.chat_type.as_str() {
        "direct" => messaging::resend_direct_message(&state, &app, message_id).await?,
        "group" => messaging::resend_group_message(&state, &app, message_id).await?,
        _ => return Err("unsupported chat type".into()),
    }
    Ok(messaging::get_message(&state.db, message_id).unwrap_or(row))
}

/// Current real transport state ("online" | "reconnecting" | "offline").
#[tauri::command]
pub fn get_network_status(state: State<'_, Arc<AppState>>) -> String {
    state.network_status().as_str().to_string()
=======
""",
"""/// Retry an outgoing message that is still pending/failed. Direct text
/// messages reuse their original row; group messages keep their original
/// id/msg_id, so the receiver deduplicates the re-publish.
#[tauri::command]
pub async fn retry_message(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    message_id: i64,
) -> Result<messaging::MessageRow, String> {
    let state = mgr.current();
    let row = messaging::get_message(&state.db, message_id)
        .ok_or_else(|| "message not found".to_string())?;
    if row.sender_peer_id != state.peer_id_str {
        return Err("can only retry your own messages".into());
    }
    match row.chat_type.as_str() {
        "direct" => messaging::resend_direct_message(&state, &app, message_id).await?,
        "group" => messaging::resend_group_message(&state, &app, message_id).await?,
        _ => return Err("unsupported chat type".into()),
    }
    Ok(messaging::get_message(&state.db, message_id).unwrap_or(row))
}

""")

# Block 701: mine's send_group_file signature (already resolved in a
# separate pass if missing)
if """<<<<<<< cb78aae
pub async fn send_group_file(""" in src:
    rep("""<<<<<<< cb78aae
pub async fn send_group_file(
    state: State<'_, Arc<AppState>>,
=======
pub fn send_group_file(
    mgr: State<'_, Arc<AccountManager>>,
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee""",
"""pub fn send_group_file(
    mgr: State<'_, Arc<AccountManager>>,""")

# Block 712: mine's body + master's retry/abort (mgr-adapted)
rep("""<<<<<<< cb78aae
    files::send_group_file(&state, &app, &chat_id, &file_path).await
}

/// Retry a failed direct file transfer in place, or re-broadcast a group file
/// as a new message (group retries must create a fresh message/bubble).
#[tauri::command]
pub async fn retry_file_transfer(
    state: State<'_, Arc<AppState>>,
    app: tauri::AppHandle,
    transfer_id: String,
) -> Result<files::TransferInfo, String> {
    let (chat_id, chat_type): (String, String) = state
        .db
        .query_row(
            "SELECT chat_id, chat_type FROM messages WHERE transfer_id = ?1 ORDER BY id DESC LIMIT 1",
            &[&transfer_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| "transfer message not found".to_string())?;
    if chat_type == "group" {
        let file_path: String = state
            .db
            .query_row(
                "SELECT COALESCE(file_path, '') FROM file_transfers WHERE id = ?1",
                &[&transfer_id],
                |r| r.get(0),
            )
            .map_err(|_| "transfer not found".to_string())?;
        if file_path.is_empty() {
            return Err("source file is gone".into());
        }
        files::send_group_file(&state, &app, &chat_id, &file_path).await
    } else {
        files::retry_direct_transfer(&state, &app, &transfer_id).await
    }
}

/// Abort an outgoing file transfer (pending offer or active chunk stream).
#[tauri::command]
pub fn abort_file_transfer(
    state: State<'_, Arc<AppState>>,
    app: tauri::AppHandle,
    transfer_id: String,
) -> Result<(), String> {
    files::abort_file_transfer(&state, &app, &transfer_id)
=======
    let state = mgr.current();
    files::send_group_file(&state, &app, &chat_id, &file_path)
>>>>>>> baac8347bda54ec139fce43878bdc7e0e143d5ee""",
"""    let state = mgr.current();
    files::send_group_file(&state, &app, &chat_id, &file_path)
}

/// Retry a failed direct file transfer in place, or re-broadcast a group file
/// as a new message (group retries must create a fresh message/bubble).
#[tauri::command]
pub async fn retry_file_transfer(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    transfer_id: String,
) -> Result<files::TransferInfo, String> {
    let state = mgr.current();
    let (chat_id, chat_type): (String, String) = state
        .db
        .query_row(
            "SELECT chat_id, chat_type FROM messages WHERE transfer_id = ?1 ORDER BY id DESC LIMIT 1",
            &[&transfer_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| "transfer message not found".to_string())?;
    if chat_type == "group" {
        let file_path: String = state
            .db
            .query_row(
                "SELECT COALESCE(file_path, '') FROM file_transfers WHERE id = ?1",
                &[&transfer_id],
                |r| r.get(0),
            )
            .map_err(|_| "transfer not found".to_string())?;
        if file_path.is_empty() {
            return Err("source file is gone".into());
        }
        files::send_group_file(&state, &app, &chat_id, &file_path).await
    } else {
        files::retry_direct_transfer(&state, &app, &transfer_id).await
    }
}

/// Abort an outgoing file transfer (pending offer or active chunk stream).
#[tauri::command]
pub fn abort_file_transfer(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    transfer_id: String,
) -> Result<(), String> {
    let state = mgr.current();
    files::abort_file_transfer(&state, &app, &transfer_id)""")

open(P, "w").write(src)
bad = [l for l in src.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
print("commands markers left:", len(bad))
for probe in ["retry_message", "retry_file_transfer", "abort_file_transfer",
              "get_net_status", "resend_direct_message", "resend_group_message",
              "retry_direct_transfer", "send_group_typed"]:
    print(probe, ":", src.count(probe))
print("get_network_status left:", src.count("get_network_status"))
print("AppState refs:", src.count("Arc<AppState>"))
