// Messaging module
//
// Direct messages (E2E encrypted per-peer sessions) and group messages
// (GossipSub, encrypted with the group key). History lives in SQLite.

use std::sync::Arc;

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use rusqlite::ToSql;
use serde::{Deserialize, Serialize};
use tauri::Runtime;
use tracing::{debug, warn};
use x25519_dalek::PublicKey;

use crate::crypto::e2e::{self, E2eSession};
use crate::db::Database;
use crate::network::{self, ChatPayload, InnerRequest, NetCommand, WireRequest, WireResponse};
use crate::{events, friends, groups, AppState};

pub mod pipeline;
pub use pipeline::{InboundContext, InboundPipeline, MessagePipeline, PipelineOutcome};

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// Snapshot of the message a bubble quotes (stored as JSON in `messages.reply_to`).
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ReplyRef {
    #[serde(default)]
    pub msg_id: String,
    pub sender: String,
    pub content: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct MessageRow {
    pub id: i64,
    pub chat_id: String,
    pub chat_type: String,
    pub sender_peer_id: String,
    pub sender_username: String,
    pub content_type: String,
    pub content: String,
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default)]
    pub file_size: Option<u64>,
    #[serde(default)]
    pub thumbnail: Option<String>,
    pub timestamp: String,
    pub is_sent: bool,
    /// Outgoing delivery lifecycle: "pending" | "sent" | "failed".
    /// Incoming rows use "sent"; an empty string is treated like "sent".
    #[serde(default)]
    pub delivery_state: String,
    /// Stable UUID for group messages (receipts & dedupe).
    #[serde(default)]
    pub msg_id: String,
    /// Out-of-band file-transfer id linking a file/image message to its
    /// `file_transfers` record (used to download/decline pending offers).
    #[serde(default)]
    pub transfer_id: String,
    /// Live status of the linked transfer ("pending"/"accepted"/"declined"/
    /// "completed"/"failed"), for rendering the file bubble badge.
    #[serde(default)]
    pub file_status: Option<String>,
    /// Local path once the file is present on disk (incoming downloads and
    /// outgoing sends), for the save/open actions.
    #[serde(default)]
    pub transfer_path: Option<String>,
    /// UI-only hiding ("folding") of a message, batch-set by the frontend's
    /// multi-select. Rows are never deleted — history always returns them.
    #[serde(default)]
    pub is_folded: bool,
    /// Recall flag: the bubble renders as a compact gray notice and the
    /// content/thumbnail have been cleared. Rows are never deleted, so the
    /// timeline keeps its shape.
    #[serde(default)]
    pub is_recalled: bool,
    /// RFC3339 stamp of when the message was recalled (None while live).
    #[serde(default)]
    pub recalled_at: Option<String>,
    /// Who drafted this message when it was sent on the user's behalf:
    /// `""` = the human, `"assistant"` = the built-in assistant, `"ext:<id>"` =
    /// an extension. `sender_peer_id` still names the conversation owner, so
    /// the bubble side, receipts and recall are untouched by this field.
    #[serde(default)]
    pub via: String,
    /// Transient send-time hint (never persisted, DB reads always None):
    /// Some(true) when a direct message was dispatched while the peer was
    /// unreachable — it sits in the offline queue and is delivered once the
    /// peer comes back. The UI turns this into a friendly toast.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued: Option<bool>,
    /// @-mentions carried by this message (the `metadata.mentions` array):
    /// mentioned Peer IDs (canonical hex) and/or the "all" sentinel for
    /// @所有人. Drives the bubble's highlighted @names and the high-priority
    /// (mute-bypassing) desktop notification.
    #[serde(default)]
    pub mentions: Vec<String>,
    /// Quoted reply snapshot (None when this message is not a reply).
    #[serde(default)]
    pub reply_to: Option<ReplyRef>,
    /// True after the author edited the text; the UI shows an "edited" tag.
    #[serde(default)]
    pub is_edited: bool,
    #[serde(default)]
    pub edited_at: Option<String>,
}

/// Maximum base64 length accepted for a remotely-provided image thumbnail
/// (~48 KiB decoded for 64 KiB of base64). Anything larger is dropped so a
/// malicious peer cannot use thumbnails as a storage bomb. Enforced on the
/// receive path (`files::record_pending_offer`) and as a guard here at DB
/// write time.
pub const MAX_THUMBNAIL_B64_LEN: usize = 64 * 1024;

/// Normalize a remote-provided thumbnail: reject empty or oversized payloads.
pub fn sanitize_thumbnail(thumbnail: Option<&str>) -> Option<&str> {
    match thumbnail {
        Some(t) if !t.is_empty() && t.len() <= MAX_THUMBNAIL_B64_LEN => Some(t),
        _ => None,
    }
}

pub fn insert_message(
    db: &Database,
    chat_id: &str,
    chat_type: &str,
    sender_peer_id: &str,
    sender_username: &str,
    content_type: &str,
    content: &str,
    file_name: Option<&str>,
    file_size: Option<i64>,
    thumbnail: Option<&str>,
    timestamp: &str,
    is_sent: bool,
    msg_id: &str,
) -> MessageRow {
    insert_message_inner(
        db, chat_id, chat_type, sender_peer_id, sender_username, content_type, content,
        file_name, file_size, thumbnail, timestamp, is_sent, msg_id, "", &[], None,
    )
}

/// Text-message variant that carries @-mentions: same shape as
/// [`insert_message`] plus the `metadata.mentions` array (Peer IDs and/or
/// the "all" sentinel), persisted as JSON in `messages.mentions`.
pub fn insert_message_with_mentions(
    db: &Database,
    chat_id: &str,
    chat_type: &str,
    sender_peer_id: &str,
    sender_username: &str,
    content_type: &str,
    content: &str,
    timestamp: &str,
    is_sent: bool,
    msg_id: &str,
    mentions: &[String],
) -> MessageRow {
    insert_message_inner(
        db, chat_id, chat_type, sender_peer_id, sender_username, content_type, content,
        None, None, None, timestamp, is_sent, msg_id, "", mentions, None,
    )
}

/// Text-message variant that also carries a quoted reply snapshot.
pub fn insert_message_with_mentions_reply(
    db: &Database,
    chat_id: &str,
    chat_type: &str,
    sender_peer_id: &str,
    sender_username: &str,
    content_type: &str,
    content: &str,
    timestamp: &str,
    is_sent: bool,
    msg_id: &str,
    mentions: &[String],
    reply_to: Option<&ReplyRef>,
) -> MessageRow {
    insert_message_inner(
        db, chat_id, chat_type, sender_peer_id, sender_username, content_type, content,
        None, None, None, timestamp, is_sent, msg_id, "", mentions, reply_to,
    )
}

pub fn insert_message_with_transfer(
    db: &Database,
    chat_id: &str,
    chat_type: &str,
    sender_peer_id: &str,
    sender_username: &str,
    content_type: &str,
    content: &str,
    file_name: Option<&str>,
    file_size: Option<i64>,
    thumbnail: Option<&str>,
    timestamp: &str,
    is_sent: bool,
    msg_id: &str,
    transfer_id: &str,
) -> MessageRow {
    insert_message_inner(
        db, chat_id, chat_type, sender_peer_id, sender_username, content_type, content,
        file_name, file_size, thumbnail, timestamp, is_sent, msg_id, transfer_id, &[], None,
    )
}

/// Stamp the attribution of a row that was already inserted. Kept out of
/// `insert_message_inner` on purpose: the column is additive and most insert
/// paths (recall notices, transfers, legacy callers) never set it, so a
/// separate write keeps every existing signature untouched.
/// 插入一条消息并立刻补上 `via`（谁起草的）。
///
/// 只有在插入时就知道归属的地方用它（例如测试和助手自己的发言）；普通发送
/// 路径先 `insert_message_inner`、出网前再 `set_message_via`，避免动那条
/// 已经稳定下来的函数签名。
#[allow(dead_code)] // 只在测试与"插入时就知道归属"的场景用
pub fn insert_message_with_via(
    db: &crate::db::Database,
    chat_id: &str,
    chat_type: &str,
    sender_peer_id: &str,
    sender_username: &str,
    content_type: &str,
    content: &str,
    timestamp: &str,
    is_sent: bool,
    msg_id: &str,
    mentions: &[String],
    via: &str,
) -> MessageRow {
    let mut row = insert_message_with_mentions(
        db,
        chat_id,
        chat_type,
        sender_peer_id,
        sender_username,
        content_type,
        content,
        timestamp,
        is_sent,
        msg_id,
        mentions,
    );
    if !via.is_empty() {
        set_message_via(db, row.id, via);
        row.via = via.to_string();
    }
    row
}

pub fn set_message_via(db: &Database, id: i64, via: &str) {
    if via.is_empty() {
        return;
    }
    let _ = db.execute("UPDATE messages SET via = ?1 WHERE id = ?2", &[&via, &id]);
}

fn insert_message_inner(
    db: &Database,
    chat_id: &str,
    chat_type: &str,
    sender_peer_id: &str,
    sender_username: &str,
    content_type: &str,
    content: &str,
    file_name: Option<&str>,
    file_size: Option<i64>,
    thumbnail: Option<&str>,
    timestamp: &str,
    is_sent: bool,
    msg_id: &str,
    transfer_id: &str,
    mentions: &[String],
    reply_to: Option<&ReplyRef>,
) -> MessageRow {
    // Central DB-write guard: never persist an oversized/empty thumbnail, no
    // matter which code path inserts the message.
    let thumbnail = sanitize_thumbnail(thumbnail);
    let delivery_state = if is_sent { "sent" } else { "pending" };
    // `metadata.mentions` persisted as a JSON array ("[]" when empty).
    let mentions_json = serde_json::to_string(mentions).unwrap_or_else(|_| "[]".into());
    let reply_json = reply_to
        .and_then(|r| serde_json::to_string(r).ok())
        .unwrap_or_default();
    let id = db
        .insert(
            "INSERT INTO messages (chat_id, chat_type, sender_peer_id, sender_username,
                 content_type, content, file_name, file_size, thumbnail, timestamp, is_sent, delivery_state, msg_id, transfer_id, mentions, reply_to)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            &[
                &chat_id,
                &chat_type,
                &sender_peer_id,
                &sender_username,
                &content_type,
                &content,
                &file_name,
                &file_size,
                &thumbnail,
                &timestamp,
                &(is_sent as i64),
                &delivery_state,
                &msg_id,
                &transfer_id,
                &mentions_json,
                &reply_json,
            ],
        )
        .unwrap_or(0);
    MessageRow {
        id,
        chat_id: chat_id.to_string(),
        chat_type: chat_type.to_string(),
        sender_peer_id: sender_peer_id.to_string(),
        sender_username: sender_username.to_string(),
        content_type: content_type.to_string(),
        content: content.to_string(),
        file_name: file_name.map(|s| s.to_string()),
        file_size: file_size.map(|v| v as u64),
        thumbnail: thumbnail.map(|s| s.to_string()),
        timestamp: timestamp.to_string(),
        is_sent,
        delivery_state: delivery_state.to_string(),
        msg_id: msg_id.to_string(),
        transfer_id: transfer_id.to_string(),
        file_status: None,
        transfer_path: None,
        is_folded: false,
        is_recalled: false,
        recalled_at: None,
        queued: None,
        mentions: mentions.to_vec(),
        via: String::new(),
        reply_to: reply_to.cloned(),
        is_edited: false,
        edited_at: None,
    }
}

/// Decode the persisted `mentions` JSON column (""/invalid → empty).
fn parse_mentions(json: Option<String>) -> Vec<String> {
    let Some(json) = json.filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    serde_json::from_str(&json).unwrap_or_default()
}

/// Decode the persisted `reply_to` JSON column (""/invalid → None).
fn parse_reply(json: Option<String>) -> Option<ReplyRef> {
    let json = json.filter(|s| !s.is_empty())?;
    serde_json::from_str(&json).ok()
}

/// Build the quote snapshot for replying to `target`.
pub fn make_reply_ref(target: &MessageRow) -> ReplyRef {
    let preview = match target.content_type.as_str() {
        "text" => target.content.clone(),
        "image" => format!("🖼 {}", target.file_name.clone().unwrap_or_default()),
        "file" => format!("📄 {}", target.file_name.clone().unwrap_or_default()),
        _ => target.content.clone(),
    };
    let clipped: String = preview.chars().take(120).collect();
    ReplyRef {
        msg_id: if target.msg_id.is_empty() {
            format!("#{}", target.id)
        } else {
            target.msg_id.clone()
        },
        sender: target.sender_username.clone(),
        content: clipped,
    }
}

pub fn store_incoming_direct(db: &Database, msg: &ChatPayload) -> MessageRow {
    // The payload's chat_id is the receiver's own peer id (the sender's view
    // of the conversation). Store under the SENDER's peer id so it matches
    // the local conversation key used by the UI. File/image payloads keep
    // their meta fields; text payloads carry the @-mentions array.
    let mut row = insert_message_inner(
        db,
        &msg.sender_peer_id,
        "direct",
        &msg.sender_peer_id,
        &msg.sender_username,
        &msg.content_type,
        &msg.content,
        msg.file_name.as_deref(),
        msg.file_size.map(|v| v as i64),
        msg.thumbnail.as_deref(),
        &msg.timestamp,
        true,
        &msg.msg_id,
        "",
        &msg.mentions,
        msg.reply_to.as_ref(),
    );
    set_message_via(db, row.id, msg.via.as_deref().unwrap_or(""));
    row.via = msg.via.clone().unwrap_or_default();
    row
}

/// Conversation type ("direct" | "group") the file transfer belongs to, looked
/// up from the linked message. Lets the transfer layer update the right chat.
pub fn transfer_chat_type(db: &Database, transfer_id: &str) -> Option<String> {
    db.query_row(
        "SELECT chat_type FROM messages WHERE transfer_id = ?1 ORDER BY id DESC LIMIT 1",
        &[&transfer_id],
        |r| r.get(0),
    )
    .ok()
}

pub fn get_messages(db: &Database, chat_id: &str, limit: i64, offset: i64) -> Vec<MessageRow> {
    db.query_all(
        "SELECT m.id, m.chat_id, m.chat_type, m.sender_peer_id, m.sender_username, m.content_type,
                m.content, m.file_name, m.file_size, m.thumbnail, m.timestamp, m.is_sent, m.msg_id, m.transfer_id,
                m.delivery_state, ft.status, ft.file_path, m.is_folded, m.is_recalled, m.recalled_at, m.mentions,
                m.via, m.reply_to, m.is_edited, m.edited_at
         FROM messages m
         LEFT JOIN file_transfers ft ON ft.id = m.transfer_id AND m.transfer_id != ''
         WHERE m.chat_id = ?1
         ORDER BY m.id DESC LIMIT ?2 OFFSET ?3",
        &[&chat_id, &limit, &offset],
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
            via: r.get::<_, Option<String>>(21)?.unwrap_or_default(),
            reply_to: parse_reply(r.get::<_, Option<String>>(22)?),
            is_edited: r.get::<_, Option<i64>>(23)?.unwrap_or(0) != 0,
            edited_at: r.get(24)?,
            queued: None,
        }),
    )
    .unwrap_or_default()
}

/// The local message-row id associated with a file transfer (for the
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
/// after a queued send/retry).
pub fn get_message(db: &Database, id: i64) -> Option<MessageRow> {
    db.query_row(
        "SELECT m.id, m.chat_id, m.chat_type, m.sender_peer_id, m.sender_username, m.content_type,
                m.content, m.file_name, m.file_size, m.thumbnail, m.timestamp, m.is_sent, m.msg_id, m.transfer_id,
                m.delivery_state, ft.status, ft.file_path,
                m.is_folded, m.is_recalled, m.recalled_at, m.mentions, m.via,
                m.reply_to, m.is_edited, m.edited_at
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
            via: r.get::<_, Option<String>>(21)?.unwrap_or_default(),
            reply_to: parse_reply(r.get::<_, Option<String>>(22)?),
            is_edited: r.get::<_, Option<i64>>(23)?.unwrap_or(0) != 0,
            edited_at: r.get(24)?,
            queued: None,
        }),
    )
    .ok()
}

/// Longest excerpt a forwarded card carries. The original may be up to the
/// text-message ceiling; a forward is an excerpt with a name on it, not a
/// second copy of the whole conversation.
pub const FORWARD_MAX_CHARS: usize = 2000;

/// Build the payload for a forwarded message.
///
/// It travels as `content_type = "card"` — the native directive type the slash
/// commands already produce — with `style: "forward"`. That choice is the whole
/// compatibility story: every build, including ones older than this feature,
/// already knows how to parse a card, so a forwarded message shows up as a
/// small titled block instead of raw JSON. `title` carries the original author;
/// the UI supplies the words "forwarded from", so the backend stays language
/// neutral.
pub fn forward_card(sender: &str, body: &str) -> String {
    let clipped: String = body.trim().chars().take(FORWARD_MAX_CHARS).collect();
    serde_json::json!({
        "card": {
            "style": "forward",
            "title": sender.trim(),
            "rows": [{ "type": "text", "text": clipped }]
        }
    })
    .to_string()
}

/// Update a message's delivery state in the database (no UI event).
pub fn set_message_delivery(db: &Database, id: i64, state: &str) {
    let sent = if state == "sent" { 1 } else { 0 };
    let _ = db.execute(
        "UPDATE messages SET is_sent = ?1, delivery_state = ?2 WHERE id = ?3",
        &[&sent, &state, &id],
    );
}

/// Mark a group message delivered after a receipt from a member. Returns the
/// local row id when the state actually changed, so the caller can emit a
/// `message-status` event.
pub fn mark_delivered_by_msg_id(db: &Database, msg_id: &str, sender_peer_id: &str) -> Option<i64> {
    if msg_id.is_empty() {
        return None;
    }
    let id = db
        .query_row(
            "SELECT id FROM messages
             WHERE msg_id = ?1 AND sender_peer_id = ?2 AND chat_type = 'group' AND is_sent = 0
             ORDER BY id DESC LIMIT 1",
            &[&msg_id, &sender_peer_id],
            |r| r.get::<_, i64>(0),
        )
        .ok()?;
    set_message_delivery(db, id, "sent");
    Some(id)
}

/// Maximum image size served to the fullscreen preview (32 MiB). Larger
/// originals fall back to the bubble thumbnail instead of ballooning memory.
const MAX_IMAGE_PREVIEW_BYTES: u64 = 32 * 1024 * 1024;

/// Sniff the image format from magic bytes (never trust a remote filename).
fn sniff_image_mime(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some("image/png")
    } else if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if b.starts_with(b"GIF8") {
        Some("image/gif")
    } else if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        Some("image/webp")
    } else if b.starts_with(b"BM") {
        Some("image/bmp")
    } else {
        None
    }
}

/// Full-size image for the fullscreen viewer: reads the local file behind an
/// image message and returns it as a `data:` URL. The backend process does
/// the file read, so the webview's file scope stays untouched. Senders serve
/// their own original; receivers need the file downloaded first (otherwise
/// the caller falls back to the embedded thumbnail).
pub fn read_image_data(db: &Database, message_id: i64) -> Result<String, String> {
    let (content_type, path): (String, Option<String>) = db
        .query_row(
            "SELECT m.content_type, ft.file_path
             FROM messages m
             LEFT JOIN file_transfers ft ON ft.id = m.transfer_id AND m.transfer_id != ''
             WHERE m.id = ?1",
            &[&message_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|_| "message not found".to_string())?;
    if content_type != "image" {
        return Err("not_image".into());
    }
    let path = path.filter(|p| !p.is_empty()).ok_or("not_available")?;
    let meta = std::fs::metadata(&path).map_err(|_| "not_available")?;
    if meta.len() > MAX_IMAGE_PREVIEW_BYTES {
        return Err("too_large".into());
    }
    let bytes = std::fs::read(&path).map_err(|_| "not_available")?;
    let mime = sniff_image_mime(&bytes).ok_or("not_image")?;
    Ok(format!("data:{};base64,{}", mime, B64.encode(bytes)))
}

/// Batch-set the UI-only fold flag on messages (never deletes rows). Used by
/// the chat window's multi-select to hide clutter behind a placeholder bar.
/// Returns the number of rows actually updated.
pub fn toggle_fold_messages(db: &Database, message_ids: &[i64], is_folded: bool) -> usize {
    if message_ids.is_empty() {
        return 0;
    }
    // `UPDATE ... WHERE id IN (?, ?, ...)`: one placeholder per id; the first
    // bound parameter is the flag, the rest are the ids.
    let placeholders = message_ids.iter().map(|_| "?").collect::<Vec<_>>().join(", ");
    let sql = format!("UPDATE messages SET is_folded = ?1 WHERE id IN ({placeholders})");
    let flag = is_folded as i64;
    let mut params: Vec<&dyn ToSql> = Vec::with_capacity(message_ids.len() + 1);
    params.push(&flag);
    for id in message_ids {
        params.push(id);
    }
    db.execute(&sql, &params).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------

/// Ensure an E2E session exists for a peer. Establishes one from the cached
/// X25519 key, or by performing a Hello exchange as a last resort.
/// 在自己的线程上跑一段"本地、不出网"的异步工作。
///
/// 不用 `tokio::spawn`：它要求 future 是 `Send`，而助手回包路径与发送路径
/// 互相包含（回包 → 模型 → 代发 → 发送），一旦内部再 spawn 回包，auto-trait
/// 就绕成一个编译器无法判定的环，报"future is not Send"。独立线程配单线程
/// 运行时，这个环不需要被证明。每条消息起一个线程，代价只在本地分支上。
fn spawn_local_work<F, Fut>(work: F)
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + 'static,
{
    std::thread::spawn(move || {
        match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt.block_on(work()),
            Err(e) => tracing::warn!(error = %e, "cannot start a runtime for local work"),
        }
    });
}

pub async fn ensure_session(
    state: &Arc<AppState>,
    peer: String,
) -> Result<Arc<E2eSession>, String> {
    if let Some(s) = state.session_for(peer.clone()) {
        return Ok(s);
    }
    // Cached key from a previous profile exchange?
    if let Some(key_bytes) = friends::cached_x_pub(&state.db, &peer) {
        if key_bytes.len() == 32 {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&key_bytes);
            let session = state.create_session(peer.clone(), PublicKey::from(arr));
            return Ok(session);
        }
    }
    // No cached key: ask the peer for its profile (Hello)
    let own = state
        .own_profile()
        .ok_or_else(|| "not logged in".to_string())?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let _ = state.net_tx.send(NetCommand::SendRequest {
        peer: peer.clone(),
        req: WireRequest::Hello(own),
        reply: Some(tx),
    });
    match rx.await {
        Ok(Ok(WireResponse::Hello(profile))) => {
            Ok(state.update_session(peer, &profile))
        }
        Ok(Ok(_)) => Err("unexpected hello response".into()),
        Ok(Err(e)) => Err(format!("peer unreachable: {e}")),
        Err(_) => Err("peer unreachable".into()),
    }
}

// ---------------------------------------------------------------------------
// Direct messages
// ---------------------------------------------------------------------------

/// Convenience text-only wrapper (live_tests). The command layer goes
/// through [`send_direct_typed`] so it can carry `metadata.mentions`.
#[allow(dead_code)]
pub async fn send_direct<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer_id: &str,
    content: &str,
) -> Result<MessageRow, String> {
    send_direct_typed(state, app, peer_id, "text", content, Vec::new()).await
}

/// Typed variant shared by the `text` path and plugin-attributed messages
/// (`content_type = "plugin:<id>/<type>"`). Everything downstream — storage,
/// wire payload, events — carries the same content_type so the receiving
/// side renders it through the plugin renderer without any schema change.
/// `mentions` is the `metadata.mentions` array (@-mentioned Peer IDs and/or
/// the "all" sentinel); it rides inside the E2E-encrypted payload.
/// Send a direct message authored by the human. Thin wrapper over
/// [`send_direct_typed_via`] with no attribution.
pub async fn send_direct_typed<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer_id: &str,
    content_type: &str,
    content: &str,
    mentions: Vec<String>,
) -> Result<MessageRow, String> {
    send_direct_typed_via(state, app, peer_id, content_type, content, mentions, "").await
}

/// Same send path, but the row and the wire payload record who drafted the
/// message (`"assistant"`, `"ext:<id>"`). Attribution never changes the sender:
/// the message still belongs to this account, so receipts, recall, unread
/// counts and the offline queue behave exactly as before.
pub async fn send_direct_typed_via<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer_id: &str,
    content_type: &str,
    content: &str,
    mentions: Vec<String>,
    via: &str,
) -> Result<MessageRow, String> {
    send_direct_typed_full(state, app, peer_id, content_type, content, mentions, via, None).await
}

/// Full direct-send variant that also carries a quoted reply snapshot.
pub async fn send_direct_typed_full<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer_id: &str,
    content_type: &str,
    content: &str,
    mentions: Vec<String>,
    via: &str,
    reply_to: Option<ReplyRef>,
) -> Result<MessageRow, String> {
    let peer = network::canonical_hex(peer_id).ok_or_else(|| "invalid peer id".to_string())?;
    // Captured BEFORE delivery spawns: the authoritative online flag decides
    // whether this message goes straight out or lands in the offline queue
    // (the returned `queued` hint drives the UI's friendly offline toast).
    let peer_online = state.is_online(&peer);
    // Direct messages may only go to accepted friends. This blocks the case
    // where a peer removed us (or we removed them) but a stale conversation is
    // still open. The sentinel is translated to a localized message by the UI.
    if !friends::is_friend(&state.db, &peer) {
        return Err("not_friend".to_string());
    }
    let own_username = state
        .username
        .lock()
        .expect("username mutex")
        .clone()
        .unwrap_or_default();
    let timestamp = chrono::Utc::now().to_rfc3339();
    // Stable UUID: identifies the message across peers (recall targeting,
    // redelivery dedupe). Direct messages historically had no msg_id; since
    // the recall feature every outgoing direct message carries one.
    let msg_id = uuid::Uuid::new_v4().to_string();

    let mut row = insert_message_with_mentions_reply(
        &state.db,
        peer_id,
        "direct",
        &state.peer_id_str,
        &own_username,
        content_type,
        content,
        &timestamp,
        false,
        &msg_id,
        &mentions,
        reply_to.as_ref(),
    );
        if !via.is_empty() {
        set_message_via(&state.db, row.id, via);
        row.via = via.to_string();
    }
events::emit_event(app, events::NEW_MESSAGE, &row);

    // 本地助手：本账户自己人，不出网。
    //
    // 必须卡在 ensure_session 之前——助手没有对端进程，握手等不到任何回应，
    // is_online 也永远为假（消息会掉进离线队列重试）。这里直接转向宿主内的
    // 助手运行时，回包走同一条落库 + NEW_MESSAGE 事件路径。
    if crate::assistant::is_local(&state.db, peer_id) {
        mark_message_sent(state, app, row.id);
        // 回复不在这条发送路径上等：配了模型之后它可能跑几十秒，而用户按回车
        // 后应该立刻看到自己那句话，而不是盯着一个不动的输入框。
        // 独立线程 + current_thread 运行时，而不是 tokio::spawn。
        //
        // 回包路径与发送路径在类型上首尾相接（回包 → 模型 → 代发 → 本函数），
        // 而 `tokio::spawn` 要求 future 是 Send；一旦这个 future 里又 spawn 了
        // 回包，auto-trait 就绕成一个无法判定的环，编译器会直接报"future is
        // not Send"。换到自己的线程上跑，这个环就不必被证明。
        //
        // 代价是每条发给助手的消息一个线程，量级可以忽略：它只在这条本地
        // 分支上发生，永远不出网。
        let st = state.clone();
        let handle = app.clone();
        let text = content.to_string();
        spawn_local_work(move || async move {
            crate::assistant::on_user_message(&st, &handle, &text).await;
        });
        return Ok(get_message(&state.db, row.id).unwrap_or(row));
    }

    let privacy = state.is_privacy_mode();
    match ensure_session(state, peer.clone()).await {
        Ok(session) => {
            let payload = ChatPayload {
                chat_id: peer_id.to_string(),
                chat_type: "direct".into(),
                content_type: content_type.to_string(),
                content: content.to_string(),
                file_name: None,
                file_size: None,
                thumbnail: None,
                sender_peer_id: state.peer_id_str.clone(),
                sender_username: own_username,
                timestamp,
                msg_id,
                mentions,
                via: if via.is_empty() { None } else { Some(via.to_string()) },
                reply_to: reply_to.clone(),
            };
            if privacy {
                // Privacy mode forbids the N0 relay fallback, so a send that
                // cannot reach the peer right now must fail instead of
                // silently queueing.
                if let Err(e) = deliver_encrypted_strict(state, peer, session, payload).await {
                    warn!(id = row.id, error = %e, "Direct message failed in privacy mode");
                    mark_message_failed(state, app, row.id);
                    return Err(e);
                }
            } else {
                deliver_encrypted(state, app, peer, session, payload, row.id).await;
            }
        }
        Err(e) => {
            if privacy {
                warn!(id = row.id, error = %e, "Peer unreachable in privacy mode; message marked failed");
                mark_message_failed(state, app, row.id);
                return Err(PEER_UNREACHABLE.to_string());
            }
            warn!(error = %e, "Message queued, peer offline");
        }
    }
    let out = get_messages(&state.db, peer_id, 1, 0)
        .into_iter()
        .next()
        .unwrap_or(row);
    Ok(MessageRow {
        queued: Some(!peer_online),
        ..out
    })
}

/// Sentinel returned to the UI when a direct message cannot be delivered in
/// privacy mode. The frontend maps it to a localized "unreachable" toast.
pub const PEER_UNREACHABLE: &str = "peer_unreachable";

fn encrypt_chat(session: &E2eSession, payload: ChatPayload) -> Result<WireRequest, String> {
    let plain = serde_json::to_vec(&InnerRequest::Chat { msg: payload })
        .map_err(|_| "encode failed".to_string())?;
    let ct = session
        .encrypt(&plain)
        .map_err(|_| "encrypt failed".to_string())?;
    Ok(WireRequest::Encrypted {
        ciphertext: B64.encode(ct),
    })
}

async fn deliver_encrypted<R: Runtime>(
    state: &Arc<AppState>,
    _app: &tauri::AppHandle<R>,
    peer: String,
    session: Arc<E2eSession>,
    payload: ChatPayload,
    _msg_id: i64,
) {
    // Hyper-Extension seam (bomb 1): the fully assembled plaintext payload
    // passes through the outbound pipeline right before encryption. The
    // pipeline ships with a single passthrough stage, so the bytes reaching
    // encrypt_chat are identical to the pre-pipeline code. Every direct
    // send path funnels through here (initial send, resend, offline-queue
    // flush, recall) — one seam covers them all.
    let payload = match state.outbound_pipeline.run(payload).await {
        PipelineOutcome::Delivered(p) => p,
        // TODO(Hyper-Extension, v1.0): decide the visible outcome of a
        // dropped send (row stays local-pending vs. marked failed).
        // Unreachable today: nothing can register a stage.
        PipelineOutcome::Dropped => return,
    };
    // Telemetry keys captured before the payload is moved into the request.
    let (tel_msg_id, tel_sender, tel_receiver) =
        (payload.msg_id.clone(), payload.sender_peer_id.clone(), payload.chat_id.clone());
    let Ok(req) = encrypt_chat(&session, payload) else {
        return;
    };
    let wire_bytes = match &req {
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
        size_bytes: wire_bytes,
        latency_ms: None,
        encryption: "AES-256-GCM / Verified".into(),
        timestamp: chrono::Utc::now().to_rfc3339(),
    });
    // Fire-and-forget: the network layer queues and redials when the peer is
    // offline, and emits `message-status` once the queued request is flushed.
    let _ = state.net_tx.send(NetCommand::SendRequest {
        peer,
        req,
        reply: None,
    });
}

/// Strict delivery for privacy mode: wait for the peer's acknowledgement and
/// surface an unreachable failure instead of queueing. The network layer marks
/// the row sent when the request is handed to the transport, so a failure here
/// (connect error, write error, or missing response) flips it back to failed.
async fn deliver_encrypted_strict(
    state: &Arc<AppState>,
    peer: String,
    session: Arc<E2eSession>,
    payload: ChatPayload,
) -> Result<(), String> {
    // Hyper-Extension seam (bomb 1): same outbound walk as
    // `deliver_encrypted`, on the privacy-mode strict path. Unreachable
    // Drop today; see the TODO above for the v1.0 semantics.
    let payload = match state.outbound_pipeline.run(payload).await {
        PipelineOutcome::Delivered(p) => p,
        PipelineOutcome::Dropped => return Ok(()),
    };
    let req = encrypt_chat(&session, payload)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    state
        .net_tx
        .send(NetCommand::SendRequest {
            peer,
            req,
            reply: Some(tx),
        })
        .map_err(|_| PEER_UNREACHABLE.to_string())?;
    match rx.await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => {
            let reason = e.to_string();
            debug!(error = %e, "Strict direct delivery failed");
            if reason == network::PRIVACY_REJECTED {
                Err(network::PRIVACY_REJECTED.to_string())
            } else {
                Err(PEER_UNREACHABLE.to_string())
            }
        }
        Err(_) => Err(PEER_UNREACHABLE.to_string()),
    }
}

/// Re-send a failed outgoing direct text message in place. In privacy mode the
/// strict delivery path is used and an unreachable peer marks the row failed
/// again; normal mode falls back to the reconnect queue.
pub async fn resend_direct_message<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    id: i64,
) -> Result<(), String> {
    let row = get_message(&state.db, id).ok_or_else(|| "message not found".to_string())?;
    if row.chat_type != "direct" || row.sender_peer_id != state.peer_id_str {
        return Err("not an outgoing direct message".into());
    }
    if row.content_type != "text" {
        return Err("only text messages support retry".into());
    }
    let peer = network::canonical_hex(&row.chat_id).ok_or_else(|| "invalid peer id".to_string())?;
    if !friends::is_friend(&state.db, &peer) {
        return Err("not_friend".to_string());
    }

    // Show the retry as pending before attempting delivery.
    set_message_delivery(&state.db, id, "pending");
    emit_message_status(app, id, false, "pending");

    let privacy = state.is_privacy_mode();
    let session = match ensure_session(state, peer.clone()).await {
        Ok(session) => session,
        Err(e) => {
            if privacy {
                warn!(id, error = %e, "Direct retry failed in privacy mode");
                mark_message_failed(state, app, id);
                return Err(PEER_UNREACHABLE.into());
            }
            return Ok(());
        }
    };
    let payload = ChatPayload {
        chat_id: row.chat_id.clone(),
        chat_type: "direct".into(),
        content_type: "text".into(),
        content: row.content.clone(),
        file_name: None,
        file_size: None,
        thumbnail: None,
        sender_peer_id: state.peer_id_str.clone(),
        sender_username: row.sender_username.clone(),
        timestamp: row.timestamp.clone(),
        msg_id: row.msg_id.clone(),
        mentions: row.mentions.clone(),
        via: None,
        reply_to: None,
    };
    if privacy {
        if let Err(e) = deliver_encrypted_strict(state, peer, session, payload).await {
            warn!(id, error = %e, "Direct retry failed in privacy mode");
            mark_message_failed(state, app, id);
            return Err(e);
        }
    } else {
        deliver_encrypted(state, app, peer, session, payload, id).await;
    }
    Ok(())
}

/// Retry unsent messages for a friend that just connected.
pub fn flush_queue<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer_id: String,
) {
    let pending = state
        .db
        .query_all(
            "SELECT id, content, timestamp, msg_id, mentions FROM messages
             WHERE chat_id = ?1 AND chat_type = 'direct' AND is_sent = 0
             ORDER BY id ASC",
            &[&peer_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    parse_mentions(r.get(4)?),
                ))
            },
        )
        .unwrap_or_default();
    if pending.is_empty() {
        return;
    }
    debug!(count = pending.len(), "Flushing offline message queue");
    let state = state.clone();
    let app = app.clone();
    tokio::spawn(async move {
        let Some(peer) = network::canonical_hex(&peer_id) else { return };
        let Ok(session) = ensure_session(&state, peer.clone()).await else { return };
        let own_username = state
            .username
            .lock()
            .expect("username mutex")
            .clone()
            .unwrap_or_default();
        for (msg_id, content, timestamp, payload_msg_id, mentions) in pending {
            let payload = ChatPayload {
                chat_id: peer_id.clone(),
                chat_type: "direct".into(),
                content_type: "text".into(),
                content,
                file_name: None,
                file_size: None,
                thumbnail: None,
                sender_peer_id: state.peer_id_str.clone(),
                sender_username: own_username.clone(),
                timestamp,
                msg_id: payload_msg_id,
                mentions,
                via: None,
                reply_to: None,
            };
            deliver_encrypted(&state, &app, peer.clone(), session.clone(), payload, msg_id).await;
        }
    });
}

// ---------------------------------------------------------------------------
// Group messages
// ---------------------------------------------------------------------------

/// Convenience text-only wrapper (live_tests). The command layer goes
/// through [`send_group_typed`] so it can carry `metadata.mentions`.
#[allow(dead_code)]
pub async fn send_group<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    topic: &str,
    content: &str,
) -> Result<MessageRow, String> {
    send_group_typed(state, app, topic, "text", content, Vec::new()).await
}

/// Typed send path shared by the `text` route (commands::send_message) and
/// plugin-attributed messages.
/// `mentions` rides the signed, encrypted group payload (`metadata.mentions`).
pub async fn send_group_typed<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    topic: &str,
    content_type: &str,
    content: &str,
    mentions: Vec<String>,
) -> Result<MessageRow, String> {
    send_group_typed_via(state, app, topic, content_type, content, mentions, "").await
}

/// 群消息的 `via` 版本：其余都一样，只多一个"谁起草的"。
///
/// 群消息的 `via` 只在本地落库，不进 `GroupPayload`——那是一个被签名的结构，
/// 加字段会让旧客户端验签失败。收端看到的是"你发的"，只有本机能看出是助手
/// 起草的；这符合代发的定位（它就是替你发的）。
pub async fn send_group_typed_via<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    topic: &str,
    content_type: &str,
    content: &str,
    mentions: Vec<String>,
    via: &str,
) -> Result<MessageRow, String> {
    send_group_typed_full(state, app, topic, content_type, content, mentions, via, None).await
}

/// Full group-send variant that also carries a quoted reply snapshot.
pub async fn send_group_typed_full<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    topic: &str,
    content_type: &str,
    content: &str,
    mentions: Vec<String>,
    via: &str,
    reply_to: Option<ReplyRef>,
) -> Result<MessageRow, String> {
    let group_id = groups::group_id_by_topic(&state.db, topic).ok_or("group not found")?;
    let group = groups::get_group(&state.db, group_id).ok_or("group not found")?;
    if group.disbanded {
        return Err("group is disbanded".into());
    }
    let secret = groups::group_secret(&state.db, group_id).ok_or("missing group secret")?;
    if secret.len() != 32 {
        return Err("invalid group secret".into());
    }
    let mut s = [0u8; 32];
    s.copy_from_slice(&secret);
    let (msg_key, _) = groups::derive_keys(&s);

    let (avatar_type, avatar_data) = state.avatar.lock().expect("avatar mutex").clone();
    let own_username = state
        .username
        .lock()
        .expect("username mutex")
        .clone()
        .unwrap_or_default();
    let timestamp = chrono::Utc::now().to_rfc3339();
    let msg_id = uuid::Uuid::new_v4().to_string();

    let mut row = insert_message_with_mentions_reply(
        &state.db,
        topic,
        "group",
        &state.peer_id_str,
        &own_username,
        content_type,
        content,
        &timestamp,
        false,
        &msg_id,
        &mentions,
        reply_to.as_ref(),
    );
    if !via.is_empty() {
        set_message_via(&state.db, row.id, via);
        row.via = via.to_string();
    }
    events::emit_event(app, events::NEW_MESSAGE, &row);

    let mut payload = network::GroupPayload {
        group_name: group.name.clone(),
        content_type: content_type.to_string(),
        content: content.to_string(),
        sender_peer_id: state.peer_id_str.clone(),
        sender_username: own_username,
        avatar_type,
        avatar_data,
        timestamp,
        msg_id,
        roster_version: group.roster_version,
        reply_to: reply_to.clone(),
        signature: String::new(),
        mentions,
    };
    network::sign_group_payload(&state.identity, &mut payload);

    // 助手在群里：它没有对端进程，gossip 上的消息永远到不了它，所以在宿主内
    // 直接分叉。这一步跟网络状态无关——离线时助手照样该回。
    if crate::assistant::in_group(&state.db, group_id).is_some() {
        // 同样不阻塞发送：群消息先出网，助手的回复晚一点落库也没关系。
        let st = state.clone();
        let handle = app.clone();
        let topic = topic.to_string();
        let text = content.to_string();
        spawn_local_work(move || async move {
            crate::assistant::on_group_message(&st, &handle, &topic, &text).await;
        });
    }

    // A group consisting only of us is trivially delivered; otherwise wait for
    // a receipt from at least one member. The local assistant is a roster
    // member but not a remote peer: counting it would publish to nobody, wait
    // out the receipt timeout and end up marked failed.
    let remote_members = groups::get_members(&state.db, group_id)
        .into_iter()
        .filter(|m| m.peer_id != state.peer_id_str)
        .filter(|m| !crate::assistant::is_local(&state.db, &m.peer_id))
        .count();
    if remote_members == 0 {
        mark_message_sent(state, app, row.id);
        return Ok(get_message(&state.db, row.id).unwrap_or(row));
    }

    // Offline: leave the row pending. The network loop re-publishes pending
    // group messages when connectivity returns.
    if !state.is_network_online() {
        debug!(topic, id = row.id, "Group message queued while offline");
        return Ok(get_message(&state.db, row.id).unwrap_or(row));
    }

    if let Err(e) = publish_group_envelope_ack(state, topic, &msg_key, &payload).await {
        warn!(topic, id = row.id, error = %e, "Group message publish failed");
        mark_message_failed(state, app, row.id);
    }
    Ok(get_message(&state.db, row.id).unwrap_or(row))
}

/// Emit the authoritative delivery state to the UI.
pub fn emit_message_status<R: Runtime>(app: &tauri::AppHandle<R>, id: i64, is_sent: bool, state: &str) {
    events::emit_event(
        app,
        events::MESSAGE_STATUS,
        &events::MessageStatus {
            id,
            is_sent,
            delivery_state: Some(state.to_string()),
        },
    );
}

pub fn mark_message_sent<R: Runtime>(state: &Arc<AppState>, app: &tauri::AppHandle<R>, id: i64) {
    set_message_delivery(&state.db, id, "sent");
    emit_message_status(app, id, true, "sent");
}

pub fn mark_message_failed<R: Runtime>(state: &Arc<AppState>, app: &tauri::AppHandle<R>, id: i64) {
    set_message_delivery(&state.db, id, "failed");
    emit_message_status(app, id, false, "failed");
}

/// Rebuild a pending group message from the database and publish it again.
/// Used by automatic reconnect flushing and the manual retry command. File
/// offers are re-published as-is (same transfer/message id), so receivers that
/// already saw them keep deduplicating by `msg_id`.
pub async fn resend_group_message<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    id: i64,
) -> Result<(), String> {
    let row = get_message(&state.db, id).ok_or_else(|| "message not found".to_string())?;
    if row.chat_type != "group" || row.sender_peer_id != state.peer_id_str {
        return Err("not an outgoing group message".into());
    }
    if !matches!(row.content_type.as_str(), "text" | "file" | "image") {
        return Err("unsupported message type".into());
    }
    let group_id = groups::group_id_by_topic(&state.db, &row.chat_id).ok_or("group not found")?;
    let group = groups::get_group(&state.db, group_id).ok_or("group not found")?;
    if group.disbanded {
        return Err("group is disbanded".into());
    }
    let secret = groups::group_secret(&state.db, group_id).ok_or("missing group secret")?;
    if secret.len() != 32 {
        return Err("invalid group secret".into());
    }
    let mut s = [0u8; 32];
    s.copy_from_slice(&secret);
    let (msg_key, _) = groups::derive_keys(&s);

    let (avatar_type, avatar_data) = state.avatar.lock().expect("avatar mutex").clone();
    let mut payload = network::GroupPayload {
        group_name: group.name.clone(),
        content_type: row.content_type.clone(),
        content: row.content.clone(),
        sender_peer_id: state.peer_id_str.clone(),
        sender_username: row.sender_username.clone(),
        avatar_type,
        avatar_data,
        timestamp: row.timestamp.clone(),
        msg_id: row.msg_id.clone(),
        roster_version: group.roster_version,
        reply_to: None,
        signature: String::new(),
        mentions: row.mentions.clone(),
    };
    network::sign_group_payload(&state.identity, &mut payload);

    // Show the retry as pending again before publishing.
    set_message_delivery(&state.db, id, "pending");
    emit_message_status(app, id, false, "pending");

    if !state.is_network_online() {
        return Ok(());
    }
    match publish_group_envelope_ack(state, &row.chat_id, &msg_key, &payload).await {
        Ok(()) => Ok(()),
        Err(e) => {
            warn!(id, error = %e, "Group message retry failed");
            mark_message_failed(state, app, id);
            Err(e)
        }
    }
}

/// Re-publish all pending group messages. Called on reconnect and periodically
/// as a safety net (receipts deduplicate repeated publishes at the receiver).
pub fn flush_group_queue<R: Runtime>(state: &Arc<AppState>, app: &tauri::AppHandle<R>) {
    // Nothing can be delivered while the transport is down. Reconnect fires
    // this function again as soon as the state flips to online.
    if !state.is_network_online() {
        return;
    }
    let ids: Vec<i64> = state
        .db
        .query_all(
            "SELECT id FROM messages
             WHERE chat_type = 'group' AND sender_peer_id = ?1
               AND is_sent = 0 AND delivery_state = 'pending'
             ORDER BY id ASC",
            &[&state.peer_id_str],
            |r| r.get(0),
        )
        .unwrap_or_default();
    if ids.is_empty() {
        return;
    }
    debug!(count = ids.len(), "Flushing pending group message queue");
    let state = state.clone();
    let app = app.clone();
    tokio::spawn(async move {
        for id in ids {
            if let Err(e) = resend_group_message(&state, &app, id).await {
                debug!(id, error = %e, "Queued group message not sent yet");
            }
        }
    });
}

/// Publish a group envelope and wait until the network layer confirms the
/// gossip broadcast was handed to the topic (bounded timeout).
pub async fn publish_group_envelope_ack(
    state: &Arc<AppState>,
    topic: &str,
    msg_key: &[u8; 32],
    payload: &network::GroupPayload,
) -> Result<(), String> {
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
    });
    let envelope = network::GroupEnvelope { k: 0, ct: B64.encode(ct) };
    let data = serde_json::to_vec(&envelope).map_err(|e| e.to_string())?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    state
        .net_tx
        .send(NetCommand::Publish {
            topic: topic.to_string(),
            data,
            reply: Some(tx),
        })
        .map_err(|_| "network unavailable".to_string())?;
    match tokio::time::timeout(std::time::Duration::from_secs(10), rx).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err("network loop stopped".into()),
        Err(_) => Err("publish timed out".into()),
    }
}

/// Send a plugin-attributed message (content_type already carries the
/// `plugin:<id>/<type>` prefix and the content is a directive JSON string).
/// Rides the exact same storage, E2E encryption and sync pipeline as normal
/// messages — the plugin never touches any of that itself. Called only from
/// `plugins::AccountCore` on the plugin's dispatcher thread.
///
/// Reserved, not dead: the v2 extension platform (card 4) re-wires this seam.
#[allow(dead_code)]
pub async fn send_plugin_message<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    chat_id: &str,
    chat_type: &str,
    content_type: &str,
    content: &str,
) -> Result<MessageRow, String> {
    if !content_type.starts_with("plugin:") {
        // Defense in depth: only plugin-prefixed types may enter here.
        return Err("send_failed: not a plugin content type".into());
    }
    if content.is_empty() {
        return Err("send_failed: empty content".into());
    }
    if chat_type == "group" {
        send_group_typed(state, app, chat_id, content_type, content, Vec::new()).await
    } else {
        send_direct_typed(state, app, chat_id, content_type, content, Vec::new()).await
    }
}

/// Send a plugin-attributed EPHEMERAL frame — the realtime band behind the
/// takeover UI bridge. `content_type` must carry the `plugin:<id>/<type>`
/// prefix of a manifest-declared `ephemeral` message type (the bridge checks
/// the declaration; this function only asserts the prefix shape).
///
/// Same friend gate, same E2E session, same outbound pipeline (bomb 1 seam)
/// and same iroh transport as a persisted message — but intentionally:
///
///   * stores NO row and emits NO UI event (frames never become bubbles);
///   * never queues for offline redelivery (a `reply` channel means an
///     unreachable peer fails fast — stale 15Hz state frames are garbage,
///     and queueing them would balloon the redial backlog);
///   * records no per-frame telemetry (a match is thousands of frames; the
///     chat-level telemetry of persisted messages is unaffected).
///
/// Fire-and-forget from the caller's perspective: `Err` just means "this
/// frame did not go out" — the bridge turns consecutive failures into a
/// peer-down event for the extension UI.
///
/// Reserved, not dead: the realtime band the v2 view bridge (card 5) rides.
#[allow(dead_code)]
pub async fn send_plugin_frame(
    state: &Arc<AppState>,
    peer_id: &str,
    content_type: &str,
    content: &str,
) -> Result<(), String> {
    if !content_type.starts_with("plugin:") {
        return Err("send_failed: not a plugin content type".into());
    }
    if content.is_empty() {
        return Err("send_failed: empty content".into());
    }
    let peer = network::canonical_hex(peer_id).ok_or_else(|| "invalid peer id".to_string())?;
    // Direct messages may only go to accepted friends — frames too.
    if !friends::is_friend(&state.db, &peer) {
        return Err("not_friend".to_string());
    }
    let own_username = state
        .username
        .lock()
        .expect("username mutex")
        .clone()
        .unwrap_or_default();
    let timestamp = chrono::Utc::now().to_rfc3339();
    let msg_id = uuid::Uuid::new_v4().to_string();
    let payload = ChatPayload {
        chat_id: peer_id.to_string(),
        chat_type: "direct".into(),
        content_type: content_type.to_string(),
        content: content.to_string(),
        file_name: None,
        file_size: None,
        thumbnail: None,
        sender_peer_id: state.peer_id_str.clone(),
        sender_username: own_username,
        timestamp,
        msg_id,
        mentions: Vec::new(),
        via: None,
        reply_to: None,
    };
    let session = ensure_session(state, peer.clone()).await?;
    // Outbound pipeline seam — identical walk to every other direct send.
    let payload = match state.outbound_pipeline.run(payload).await {
        PipelineOutcome::Delivered(p) => p,
        PipelineOutcome::Dropped => return Err("send_failed: dropped by pipeline".into()),
    };
    let req = encrypt_chat(&session, payload)?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    state
        .net_tx
        .send(NetCommand::SendRequest {
            peer,
            req,
            reply: Some(tx),
        })
        .map_err(|_| "network unavailable".to_string())?;
    match tokio::time::timeout(std::time::Duration::from_secs(4), rx).await {
        Ok(Ok(_)) => Ok(()),
        Ok(Err(e)) => {
            let reason = e.to_string();
            if reason == network::PRIVACY_REJECTED {
                Err(network::PRIVACY_REJECTED.to_string())
            } else {
                Err(PEER_UNREACHABLE.to_string())
            }
        }
        Err(_) => Err("send_timeout".to_string()),
    }
}


// TODO(Hyper-Extension): group traffic walks a different wire unit (signed
// `GroupPayload` envelopes over the group key), so it does NOT cross the
// direct-message pipeline yet. v1.0 must either give groups their own
// pipeline stage trait or wrap both payload kinds in one outbound envelope
// enum before Hyper interceptors can claim coverage.
/// Encrypt a payload with the message key, wrap in a k=0 envelope, publish.
pub fn publish_group_envelope(
    state: &Arc<AppState>,
    topic: &str,
    msg_key: &[u8; 32],
    payload: &network::GroupPayload,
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
    let envelope = network::GroupEnvelope { k: 0, ct: B64.encode(ct) };
    let Ok(data) = serde_json::to_vec(&envelope) else { return };
    let _ = state.net_tx.send(NetCommand::Publish {
        topic: topic.to_string(),
        data,
        reply: None,
    });
}

/// Encrypt a signed RosterOp with the op key, wrap in a k=1 envelope, publish.
pub fn publish_group_op(
    state: &Arc<AppState>,
    topic: &str,
    op_key: &[u8; 32],
    op: &groups::RosterOp,
) {
    let Ok(plain) = serde_json::to_vec(op) else { return };
    let Ok(ct) = e2e::encrypt_with_key(op_key, &plain) else { return };
    let envelope = network::GroupEnvelope { k: 1, ct: B64.encode(ct) };
    let Ok(data) = serde_json::to_vec(&envelope) else { return };
    let _ = state.net_tx.send(NetCommand::Publish {
        topic: topic.to_string(),
        data,
        reply: None,
    });
}

/// Anti-entropy: re-broadcast previously applied roster ops straight from the
/// stored serialized bytes (no re-serialization, so the payload is byte-for-byte
/// identical to what was applied), each wrapped in a k=1 envelope. Recipients
/// deduplicate via `apply_op`'s op_id check, so re-sending the whole log is
/// safe and lets members that missed any op converge.
pub fn publish_group_ops_json(state: &Arc<AppState>, topic: &str, op_key: &[u8; 32], ops: &[String]) {
    for json in ops {
        let Ok(ct) = e2e::encrypt_with_key(op_key, json.as_bytes()) else { continue };
        let envelope = network::GroupEnvelope { k: 1, ct: B64.encode(ct) };
        let Ok(data) = serde_json::to_vec(&envelope) else { continue };
        let _ = state.net_tx.send(NetCommand::Publish {
            topic: topic.to_string(),
            data,
            reply: None,
        });
    }
}

/// Helper for command layer: resolve keys of a group for broadcasting ops.
pub fn group_op_key(state: &Arc<AppState>, group_id: i64) -> Option<[u8; 32]> {
    let secret = groups::group_secret(&state.db, group_id)?;
    if secret.len() != 32 {
        return None;
    }
    let mut s = [0u8; 32];
    s.copy_from_slice(&secret);
    Some(groups::derive_keys(&s).1)
}

// ---------------------------------------------------------------------------
// Message recall
// ---------------------------------------------------------------------------

/// Recall window: a message may only be recalled this many seconds after it
/// was sent. The frontend hides the menu entry outside the window as a
/// convenience; this backend re-validates it on every call (never trust the
/// UI — it can be tampered with).
pub const RECALL_WINDOW_SECS: i64 = 120;

/// Wire payload of a `recall` control message (`content_type = "recall"`).
/// Rides the normal E2E-encrypted direct channel or the signed group
/// broadcast, but is never rendered or stored as a chat message by receivers.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RecallPayload {
    /// Stable `msg_id` of the message being recalled.
    #[serde(default)]
    pub target_msg_id: String,
    /// Send-time timestamp of the original message — fallback locator for
    /// legacy direct messages sent before msg_ids existed.
    #[serde(default)]
    pub timestamp: String,
}

/// True when `sent_at` (RFC3339) is within the recall window of `now`.
/// Unparseable timestamps fail closed (not recallable); small negative ages
/// (sender clock slightly ahead) are tolerated.
pub fn within_recall_window(sent_at: &str, now: chrono::DateTime<chrono::Utc>) -> bool {
    match chrono::DateTime::parse_from_rfc3339(sent_at) {
        Ok(ts) => now.signed_duration_since(ts).num_seconds() <= RECALL_WINDOW_SECS,
        Err(_) => false,
    }
}

/// Recall one of OUR OWN messages (Tauri command body). Full server-side
/// re-validation — the frontend's 2-minute menu gating is convenience only:
///
///   1. load the row; the author must be us and the row not yet recalled;
///   2. the send time must be inside the recall window;
///   3. direct messages still sitting in the delivery queue are PHYSICALLY
///      pulled from it (the peer never receives them — no Recall is sent);
///   4. the local row is flagged recalled and its content cleared;
///   5. otherwise the peer(s) are notified: E2E Recall for direct chats, a
///      signed broadcast for groups.
pub async fn recall_message<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    message_id: i64,
) -> Result<(), String> {
    // Server-side truth: everything is re-read from the database, never from
    // frontend-provided fields.
    let row: Option<(String, String, String, String, String, i64, i64)> = state
        .db
        .query_row(
            "SELECT chat_id, chat_type, sender_peer_id, msg_id, timestamp, is_sent, is_recalled
             FROM messages WHERE id = ?1",
            &[&message_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .ok();
    let Some((chat_id, chat_type, sender_peer_id, msg_id, timestamp, is_sent, is_recalled)) = row
    else {
        return Err("recall_not_found".into());
    };
    // Only the author may recall. This also covers groups: admins/owners
    // cannot recall someone else's message because their peer id differs.
    if sender_peer_id != state.peer_id_str {
        return Err("recall_forbidden".into());
    }
    // Idempotent: recalling an already-recalled row is a no-op.
    if is_recalled != 0 {
        return Ok(());
    }
    if !within_recall_window(&timestamp, chrono::Utc::now()) {
        return Err("recall_expired".into());
    }

    // The peer has NOT received the message yet (still queued): pull it from
    // the delivery pipeline instead of sending a pointless Recall.
    let mut intercepted = false;
    if chat_type == "direct" && is_sent == 0 {
        intercepted = cancel_pending_delivery(state, &chat_id, message_id).await;
    }

    // Local mark: flag + clear the body (the row itself is never deleted).
    mark_recalled(&state.db, message_id);
    events::emit_event(
        app,
        events::MESSAGE_RECALLED,
        &events::MessageRecalledEvent {
            chat_id: chat_id.clone(),
            message_id,
            msg_id: msg_id.clone(),
        },
    );

    if intercepted {
        debug!(message_id, "Recall intercepted the queued delivery — nothing sent");
        return Ok(());
    }

    // Notify the peer(s) over the normal encrypted/signed channels.
    let target = RecallPayload { target_msg_id: msg_id.clone(), timestamp: timestamp.clone() };
    let Ok(content) = serde_json::to_string(&target) else {
        return Err("recall_failed".into());
    };
    if chat_type == "group" {
        send_group_recall_payload(state, &chat_id, &content)
    } else {
        send_direct_recall_payload(state, app, &chat_id, &content).await
    }
}

/// Pull a still-queued direct message from the delivery pipeline: the
/// persisted `pending_deliveries` row plus the live in-memory deliver-on-
/// connect queue. Returns true when an actual queued delivery was removed
/// (the peer never sees the message).
async fn cancel_pending_delivery(state: &Arc<AppState>, peer_id: &str, message_row_id: i64) -> bool {
    // Persisted queue first (also covers entries restored on the next boot).
    let _ = state.db.execute(
        "DELETE FROM pending_deliveries WHERE msg_id = ?1",
        &[&message_row_id],
    );
    // Live in-memory queue, owned by the network loop.
    let (tx, rx) = tokio::sync::oneshot::channel();
    let _ = state.net_tx.send(NetCommand::CancelQueuedChat {
        peer: peer_id.to_string(),
        msg_row_id: message_row_id,
        reply: tx,
    });
    // If the network loop is not running (or busy), fall back to sending a
    // Recall: a dead loop implies a dead in-memory queue, and the persisted
    // row above is already gone.
    match tokio::time::timeout(std::time::Duration::from_secs(2), rx).await {
        Ok(Ok(removed)) => removed,
        _ => false,
    }
}

/// Flag a row recalled and clear its body. Returns the recorded RFC3339
/// stamp. Idempotent: an already-recalled row is left untouched.
fn mark_recalled(db: &Database, message_id: i64) -> String {
    let now = chrono::Utc::now().to_rfc3339();
    let _ = db.execute(
        "UPDATE messages SET is_recalled = 1, content = '', thumbnail = NULL, recalled_at = ?2
         WHERE id = ?1 AND is_recalled = 0",
        &[&message_id, &now],
    );
    now
}

/// Receiver side: apply an incoming Recall to the local database (pure — the
/// network layer emits the UI event). Locates the target row, verifies the
/// sender matches the stored author (only the author may recall), flips the
/// row and returns its local id. If the target is unknown (out-of-order
/// delivery: the Recall raced ahead of the original), the Recall is cached
/// so the late original lands already-recalled.
pub fn apply_recall_to_db(
    db: &Database,
    chat_type: &str,
    chat_id: &str,
    sender_peer_id: &str,
    target: &RecallPayload,
) -> Option<i64> {
    // Locate the target row. `chat_id` scopes direct chats to the sender's
    // conversation and group chats to their topic; the sender must match the
    // stored author so a peer can never recall someone else's message.
    let target_row: Option<i64> = if !target.target_msg_id.is_empty() {
        db.query_row(
            "SELECT id FROM messages
             WHERE msg_id = ?1 AND chat_type = ?2 AND chat_id = ?3 AND sender_peer_id = ?4
               AND is_recalled = 0",
            &[&target.target_msg_id, &chat_type, &chat_id, &sender_peer_id],
            |r| r.get(0),
        )
        .ok()
    } else if !target.timestamp.is_empty() {
        // Legacy fallback for direct messages sent before msg_ids existed:
        // identify the row by its exact send-time timestamp.
        db.query_row(
            "SELECT id FROM messages
             WHERE chat_type = ?1 AND chat_id = ?2 AND sender_peer_id = ?3 AND timestamp = ?4
               AND is_recalled = 0",
            &[&chat_type, &chat_id, &sender_peer_id, &target.timestamp],
            |r| r.get(0),
        )
        .ok()
    } else {
        None
    };

    match target_row {
        Some(message_id) => {
            mark_recalled(db, message_id);
            debug!(message_id, chat = %chat_id, "Recall applied to message");
            Some(message_id)
        }
        None => {
            // Target not (yet) present — probably out-of-order delivery.
            // Cache it keyed by msg_id; the original is flipped the moment
            // it lands (reconcile_pending_recall). Legacy timestamp-only
            // recalls have no stable cache key and are dropped silently.
            if !target.target_msg_id.is_empty() {
                let _ = db.execute(
                    "INSERT OR IGNORE INTO message_recalls
                         (target_msg_id, chat_id, chat_type, sender_peer_id)
                     VALUES (?1, ?2, ?3, ?4)",
                    &[&target.target_msg_id, &chat_id, &chat_type, &sender_peer_id],
                );
                debug!(target = %target.target_msg_id, "Recall cached (original not seen yet)");
            }
            None
        }
    }
}

/// Late-arriving original: if a Recall for this msg_id was cached earlier
/// (out-of-order delivery), the fresh row is flipped to recalled right away
/// so its content never flashes in the UI. Returns the possibly-updated row.
pub fn reconcile_pending_recall(db: &Database, row: &MessageRow) -> MessageRow {
    if row.msg_id.is_empty() || row.is_recalled {
        return row.clone();
    }
    let cached: Option<String> = db
        .query_row(
            "SELECT sender_peer_id FROM message_recalls WHERE target_msg_id = ?1",
            &[&row.msg_id],
            |r| r.get(0),
        )
        .ok();
    let Some(sender) = cached else { return row.clone() };
    if sender != row.sender_peer_id {
        return row.clone(); // cached recall claims a different author — ignore
    }
    let _ = db.execute(
        "DELETE FROM message_recalls WHERE target_msg_id = ?1",
        &[&row.msg_id],
    );
    let now = mark_recalled(db, row.id);
    let mut updated = row.clone();
    updated.is_recalled = true;
    updated.content = String::new();
    updated.thumbnail = None;
    updated.recalled_at = Some(now);
    updated
}

/// Send a Recall to a direct peer over the existing E2E session (queueing
/// and redial handled by the network layer, exactly like a normal message).
async fn send_direct_recall_payload<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer_id: &str,
    content: &str,
) -> Result<(), String> {
    let peer = network::canonical_hex(peer_id).ok_or_else(|| "invalid peer id".to_string())?;
    let own_username = state
        .username
        .lock()
        .expect("username mutex")
        .clone()
        .unwrap_or_default();
    let session = ensure_session(state, peer.clone())
        .await
        .map_err(|e| format!("recall_failed: {e}"))?;
    let payload = ChatPayload {
        chat_id: peer_id.to_string(),
        chat_type: "direct".into(),
        content_type: "recall".into(),
        content: content.to_string(),
        file_name: None,
        file_size: None,
        thumbnail: None,
        sender_peer_id: state.peer_id_str.clone(),
        sender_username: own_username,
        timestamp: chrono::Utc::now().to_rfc3339(),
        // The recall's own fresh id (anti-replay); the target rides in the
        // JSON body. Never stored as a message, so it can never collide.
        msg_id: uuid::Uuid::new_v4().to_string(),
        mentions: Vec::new(),
        via: None,
        reply_to: None,
    };
    deliver_encrypted(state, app, peer, session, payload, 0).await;
    Ok(())
}

/// Broadcast a Recall on a group's gossip topic: signed with our identity
/// key and encrypted with the group message key, like every group message.
fn send_group_recall_payload(
    state: &Arc<AppState>,
    topic: &str,
    content: &str,
) -> Result<(), String> {
    let group_id = groups::group_id_by_topic(&state.db, topic).ok_or("group not found")?;
    let group = groups::get_group(&state.db, group_id).ok_or("group not found")?;
    if group.disbanded {
        return Err("group is disbanded".into());
    }
    let secret = groups::group_secret(&state.db, group_id).ok_or("missing group secret")?;
    if secret.len() != 32 {
        return Err("invalid group secret".into());
    }
    let mut s = [0u8; 32];
    s.copy_from_slice(&secret);
    let (msg_key, _) = groups::derive_keys(&s);

    let own_username = state
        .username
        .lock()
        .expect("username mutex")
        .clone()
        .unwrap_or_default();
    let mut payload = network::GroupPayload {
        group_name: group.name.clone(),
        content_type: "recall".into(),
        content: content.to_string(),
        sender_peer_id: state.peer_id_str.clone(),
        sender_username: own_username,
        // Control message: no avatar needed, never rendered.
        avatar_type: String::new(),
        avatar_data: String::new(),
        timestamp: chrono::Utc::now().to_rfc3339(),
        msg_id: uuid::Uuid::new_v4().to_string(),
        roster_version: group.roster_version,
        reply_to: None,
        signature: String::new(),
        mentions: Vec::new(),
    };
    network::sign_group_payload(&state.identity, &mut payload);
    publish_group_envelope(state, topic, &msg_key, &payload);
    Ok(())
}

// ---------------------------------------------------------------------------
// Editing (in-place update + control message to peers)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct EditPayload {
    pub target_msg_id: String,
    pub content: String,
}

/// Longest edited body accepted (matches the composer's practical limit).
pub const EDIT_MAX_CHARS: usize = 8000;

/// Apply a remote edit to the matching row. Only the original author (as
/// authenticated by the transport / group signature) may edit a live text
/// message. Returns the updated row so callers can emit `message-updated`.
pub fn apply_message_edit(
    db: &Database,
    chat_type: &str,
    chat_id: &str,
    sender_peer_id: &str,
    target_msg_id: &str,
    new_content: &str,
) -> Option<MessageRow> {
    let target_msg_id = target_msg_id.trim();
    if target_msg_id.is_empty() || new_content.trim().is_empty() {
        return None;
    }
    let id: i64 = db
        .query_row(
            "SELECT id FROM messages
             WHERE msg_id = ?1 AND sender_peer_id = ?2 AND chat_id = ?3 AND chat_type = ?4
               AND content_type = 'text' AND is_recalled = 0",
            &[&target_msg_id, &sender_peer_id, &chat_id, &chat_type],
            |r| r.get(0),
        )
        .ok()?;
    let now = chrono::Utc::now().to_rfc3339();
    db.execute(
        "UPDATE messages SET content = ?1, is_edited = 1, edited_at = ?2 WHERE id = ?3",
        &[&new_content, &now, &id],
    )
    .ok()?;
    get_message(db, id)
}

/// Edit one of OUR OWN text messages and notify the peer(s).
pub async fn edit_message<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    message_id: i64,
    new_content: &str,
) -> Result<MessageRow, String> {
    let new_content = new_content.trim();
    if new_content.is_empty() {
        return Err("message is empty".into());
    }
    if new_content.chars().count() > EDIT_MAX_CHARS {
        return Err("message is too long".into());
    }
    let row = get_message(&state.db, message_id).ok_or("message_not_found")?;
    if row.sender_peer_id != state.peer_id_str {
        return Err("edit_forbidden".into());
    }
    if row.is_recalled {
        return Err("edit_recalled".into());
    }
    if row.content_type != "text" {
        return Err("edit_text_only".into());
    }
    let now = chrono::Utc::now().to_rfc3339();
    state
        .db
        .execute(
            "UPDATE messages SET content = ?1, is_edited = 1, edited_at = ?2 WHERE id = ?3",
            &[&new_content, &now, &message_id],
        )
        .map_err(|e| e.to_string())?;
    let updated = get_message(&state.db, message_id).ok_or("message_not_found")?;
    events::emit_event(app, events::MESSAGE_UPDATED, &updated);

    // If the original is still queued (never delivered), the pending
    // redelivery reads the row's new content — no control message needed.
    if updated.delivery_state == "pending" {
        return Ok(updated);
    }
    let target_id = if updated.msg_id.is_empty() {
        format!("#{}", updated.id)
    } else {
        updated.msg_id.clone()
    };
    let body = serde_json::to_string(&EditPayload {
        target_msg_id: target_id,
        content: new_content.to_string(),
    })
    .map_err(|_| "edit_failed".to_string())?;
    if updated.chat_type == "group" {
        send_group_control(state, &updated.chat_id, "edit", &body)?;
    } else {
        send_direct_control(state, app, &updated.chat_id, "edit", &body).await?;
    }
    Ok(updated)
}

/// Send a control payload (recall/edit/...) to a direct peer over the E2E
/// session. Never stored as a message.
async fn send_direct_control<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer_id: &str,
    content_type: &str,
    content: &str,
) -> Result<(), String> {
    let peer = network::canonical_hex(peer_id).ok_or_else(|| "invalid peer id".to_string())?;
    let own_username = state
        .username
        .lock()
        .expect("username mutex")
        .clone()
        .unwrap_or_default();
    let session = ensure_session(state, peer.clone())
        .await
        .map_err(|e| format!("{content_type}_failed: {e}"))?;
    let payload = ChatPayload {
        chat_id: peer_id.to_string(),
        chat_type: "direct".into(),
        content_type: content_type.to_string(),
        content: content.to_string(),
        file_name: None,
        file_size: None,
        thumbnail: None,
        sender_peer_id: state.peer_id_str.clone(),
        sender_username: own_username,
        timestamp: chrono::Utc::now().to_rfc3339(),
        msg_id: uuid::Uuid::new_v4().to_string(),
        mentions: Vec::new(),
        via: None,
        reply_to: None,
    };
    deliver_encrypted(state, app, peer, session, payload, 0).await;
    Ok(())
}

/// Broadcast a control payload (edit/...) on a group topic, signed and
/// encrypted like every other group message.
fn send_group_control(
    state: &Arc<AppState>,
    topic: &str,
    content_type: &str,
    content: &str,
) -> Result<(), String> {
    let group_id = groups::group_id_by_topic(&state.db, topic).ok_or("group not found")?;
    let group = groups::get_group(&state.db, group_id).ok_or("group not found")?;
    if group.disbanded {
        return Err("group is disbanded".into());
    }
    let secret = groups::group_secret(&state.db, group_id).ok_or("missing group secret")?;
    if secret.len() != 32 {
        return Err("invalid group secret".into());
    }
    let mut s = [0u8; 32];
    s.copy_from_slice(&secret);
    let (msg_key, _) = groups::derive_keys(&s);
    let own_username = state
        .username
        .lock()
        .expect("username mutex")
        .clone()
        .unwrap_or_default();
    let mut payload = network::GroupPayload {
        group_name: group.name.clone(),
        content_type: content_type.to_string(),
        content: content.to_string(),
        sender_peer_id: state.peer_id_str.clone(),
        sender_username: own_username,
        avatar_type: String::new(),
        avatar_data: String::new(),
        timestamp: chrono::Utc::now().to_rfc3339(),
        msg_id: uuid::Uuid::new_v4().to_string(),
        roster_version: group.roster_version,
        reply_to: None,
        signature: String::new(),
        mentions: Vec::new(),
    };
    network::sign_group_payload(&state.identity, &mut payload);
    publish_group_envelope(state, topic, &msg_key, &payload);
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests (API-level verification, no UI involved)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::{ChatPayload, GroupPayload};

    fn temp_db(tag: &str) -> Database {
        let dir = std::env::temp_dir().join(format!("cchat-api-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Database::new(&dir.join("test.db")).expect("open test db")
    }

    #[test]
    fn incoming_direct_message_queryable_under_sender_conversation_key() {
        let db = temp_db("direct");
        // Alice sends to Bob: on the wire, chat_id is Bob's own peer id.
        let payload = ChatPayload {
            chat_id: "BOB_PEER_ID".into(),
            chat_type: "direct".into(),
            content_type: "text".into(),
            content: "hello bob".into(),
            file_name: None,
            file_size: None,
            thumbnail: None,
            sender_peer_id: "ALICE_PEER_ID".into(),
            sender_username: "alice".into(),
            timestamp: "2026-08-29T00:00:00Z".into(),
            msg_id: String::new(),
            mentions: Vec::new(),
            via: None,
            reply_to: None,
        };
        let row = store_incoming_direct(&db, &payload);
        // Bob's UI opens the conversation keyed by Alice's peer id.
        assert_eq!(row.chat_id, "ALICE_PEER_ID");
        let msgs = get_messages(&db, "ALICE_PEER_ID", 10, 0);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].content, "hello bob");
        // Nothing may leak into a conversation keyed by Bob's own id.
        assert!(get_messages(&db, "BOB_PEER_ID", 10, 0).is_empty());
    }

    #[test]
    fn incoming_group_message_learns_name_and_is_keyed_by_topic() {
        let db = temp_db("group");
        let secret = [7u8; 32];
        let topic = crate::groups::topic_from_secret(&secret);
        db.execute(
            "INSERT INTO groups (name, secret, topic, my_role) VALUES (?1, ?2, ?3, 'member')",
            &[&"old-name", &secret.as_slice(), &topic],
        )
        .expect("insert group");
        // Sender must already be a roster member for the member row to update.
        let gid = crate::groups::group_id_by_topic(&db, &topic).unwrap();
        db.execute(
            "INSERT INTO group_members (group_id, peer_id, username, role) VALUES (?1, ?2, 'alice', 'member')",
            &[&gid, &"ALICE_PEER_ID"],
        )
        .expect("insert member");
        let payload = GroupPayload {
            group_name: "testgroup".into(),
            content_type: "text".into(),
            content: "group message".into(),
            sender_peer_id: "ALICE_PEER_ID".into(),
            sender_username: "alice".into(),
            avatar_type: "pixel".into(),
            avatar_data: String::new(),
            timestamp: "2026-08-29T00:00:00Z".into(),
            msg_id: "uuid-1".into(),
            roster_version: 0,
            reply_to: None,
            signature: String::new(),
            mentions: Vec::new(),
        };
        crate::groups::store_incoming_group_message(&db, &topic, &payload);
        let groups = crate::groups::get_groups(&db);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].name, "testgroup"); // learned the real name
        let members = crate::groups::get_members(&db, groups[0].id);
        assert!(members.iter().any(|m| m.peer_id == "ALICE_PEER_ID"));
        let msgs = get_messages(&db, &topic, 10, 0);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].msg_id, "uuid-1");
    }

    #[test]
    fn queued_group_message_persists_pending_delivery_state() {
        let db = temp_db("delivery-state");
        let row = insert_message(
            &db,
            "topic-1",
            "group",
            "ALICE",
            "alice",
            "text",
            "queued while offline",
            None,
            None,
            None,
            "2026-08-29T00:00:00Z",
            false,
            "msg-1",
        );
        assert_eq!(row.delivery_state, "pending");
        // The reconnect flush selects by this column, so it must survive the
        // round-trip through SQLite (not just the in-memory return value).
        let stored = get_message(&db, row.id).expect("stored message");
        assert_eq!(stored.delivery_state, "pending");
        assert!(!stored.is_sent);
        let queued: Vec<i64> = db
            .query_all(
                "SELECT id FROM messages
                 WHERE chat_type = 'group' AND sender_peer_id = ?1
                   AND is_sent = 0 AND delivery_state = 'pending'",
                &[&"ALICE"],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(queued, vec![row.id]);

        // A receipt flips it exactly once; the second receipt is a no-op.
        assert_eq!(mark_delivered_by_msg_id(&db, "msg-1", "ALICE"), Some(row.id));
        assert_eq!(mark_delivered_by_msg_id(&db, "msg-1", "ALICE"), None);
        let sent = get_message(&db, row.id).expect("stored message");
        assert!(sent.is_sent);
        assert_eq!(sent.delivery_state, "sent");
    }

    #[test]
    fn sanitize_thumbnail_rejects_oversized_or_empty_payloads() {
        // Exactly at the 64 KiB base64 limit is accepted (≈48 KiB decoded).
        let max = "a".repeat(MAX_THUMBNAIL_B64_LEN);
        assert_eq!(sanitize_thumbnail(Some(&max)), Some(max.as_str()));
        // One byte over the limit is dropped (no crash, message still stores).
        let too_big = "a".repeat(MAX_THUMBNAIL_B64_LEN + 1);
        assert_eq!(sanitize_thumbnail(Some(&too_big)), None);
        // Empty string and None are both rejected.
        assert_eq!(sanitize_thumbnail(Some("")), None);
        assert_eq!(sanitize_thumbnail(None), None);
    }

    #[test]
    fn transfer_chat_type_resolves_from_the_linked_message() {
        let db = temp_db("xfer");
        insert_message_with_transfer(
            &db, "topic-1", "group", "ALICE", "alice", "file", "",
            Some("a.bin"), Some(3), None, "2026-08-29T00:00:00Z", true, "m-1", "xfer-1",
        );
        insert_message_with_transfer(
            &db, "ALICE", "direct", "ALICE", "alice", "file", "",
            Some("b.bin"), Some(3), None, "2026-08-29T00:00:01Z", true, "", "xfer-2",
        );
        assert_eq!(transfer_chat_type(&db, "xfer-1").as_deref(), Some("group"));
        assert_eq!(transfer_chat_type(&db, "xfer-2").as_deref(), Some("direct"));
        assert_eq!(transfer_chat_type(&db, "missing"), None);
    }

    #[test]
    fn fold_flag_persists_and_never_removes_rows() {
        let db = temp_db("fold");
        for i in 0..4 {
            insert_message(
                &db, "PEER", "direct", "PEER", "alice", "text", &format!("m{i}"),
                None, None, None, &format!("2026-08-29T00:0{i}:00Z"), true, "",
            );
        }
        let all = get_messages(&db, "PEER", 100, 0);
        assert_eq!(all.len(), 4);
        assert!(all.iter().all(|m| !m.is_folded), "fresh rows default unfolded");

        // Fold the middle two rows only.
        let ids: Vec<i64> = get_messages(&db, "PEER", 100, 0)
            .into_iter()
            .rev()
            .map(|m| m.id)
            .collect();
        assert_eq!(toggle_fold_messages(&db, &ids[1..3], true), 2);

        let rows = get_messages(&db, "PEER", 100, 0);
        // History still returns ALL rows (folding only hides in the UI) and
        // reflects the flag chronologically: [false, true, true, false].
        assert_eq!(rows.len(), 4);
        let flags: Vec<bool> = rows.iter().rev().map(|m| m.is_folded).collect();
        assert_eq!(flags, vec![false, true, true, false]);

        // Empty id list is a no-op; unfolding clears the flag again.
        assert_eq!(toggle_fold_messages(&db, &[], true), 0);
        assert_eq!(toggle_fold_messages(&db, &ids[1..3], false), 2);
        assert!(get_messages(&db, "PEER", 100, 0).iter().all(|m| !m.is_folded));
    }

    // --- Recall --------------------------------------------------------------

    #[test]
    fn recall_window_enforced_server_side() {
        let now = chrono::Utc::now();
        // Fresh message: recallable.
        assert!(within_recall_window(&now.to_rfc3339(), now));
        // Exactly at the window edge: still recallable (boundary inclusive).
        let edge = now - chrono::Duration::seconds(RECALL_WINDOW_SECS);
        assert!(within_recall_window(&edge.to_rfc3339(), now));
        // One second past the window: rejected.
        let stale = now - chrono::Duration::seconds(RECALL_WINDOW_SECS + 1);
        assert!(!within_recall_window(&stale.to_rfc3339(), now));
        // Garbage timestamp: fail closed.
        assert!(!within_recall_window("not-a-date", now));
        // Sender clock slightly ahead of ours (negative age): tolerated.
        let ahead = now + chrono::Duration::seconds(30);
        assert!(within_recall_window(&ahead.to_rfc3339(), now));
    }

    #[test]
    fn apply_recall_flips_target_and_clears_content() {
        let db = temp_db("recall-apply");
        let row = insert_message(
            &db, "ALICE", "direct", "ALICE", "alice", "text", "top secret",
            None, None, None, "2026-08-29T00:00:00Z", true, "uuid-target",
        );
        // Author's own recall: applied, content cleared, flag visible.
        assert_eq!(
            apply_recall_to_db(
                &db, "direct", "ALICE", "ALICE",
                &RecallPayload { target_msg_id: "uuid-target".into(), timestamp: String::new() },
            ),
            Some(row.id)
        );
        let after = get_messages(&db, "ALICE", 10, 0);
        assert_eq!(after.len(), 1);
        assert!(after[0].is_recalled);
        assert_eq!(after[0].content, "");
        assert!(after[0].recalled_at.is_some());
        // Recalling again finds no live target (idempotent no-op).
        assert_eq!(
            apply_recall_to_db(
                &db, "direct", "ALICE", "ALICE",
                &RecallPayload { target_msg_id: "uuid-target".into(), timestamp: String::new() },
            ),
            None
        );
    }

    #[test]
    fn apply_recall_rejects_non_author_sender() {
        let db = temp_db("recall-foreign");
        insert_message(
            &db, "ALICE", "direct", "ALICE", "alice", "text", "hello",
            None, None, None, "2026-08-29T00:00:00Z", true, "uuid-a",
        );
        // A different peer (even the conversation owner) may not recall it —
        // and nothing gets cached either (only the author's recall is).
        assert_eq!(
            apply_recall_to_db(
                &db, "direct", "ALICE", "MALLORY",
                &RecallPayload { target_msg_id: "uuid-a".into(), timestamp: String::new() },
            ),
            None
        );
        let rows = get_messages(&db, "ALICE", 10, 0);
        assert_eq!(rows[0].content, "hello");
        assert!(!rows[0].is_recalled);
    }

    #[test]
    fn out_of_order_recall_is_cached_and_applied_on_late_arrival() {
        let db = temp_db("recall-ooo");
        // Recall arrives FIRST (original still in flight): cached, no error.
        assert_eq!(
            apply_recall_to_db(
                &db, "direct", "ALICE", "ALICE",
                &RecallPayload { target_msg_id: "uuid-late".into(), timestamp: String::new() },
            ),
            None
        );
        // The original lands afterwards: reconciled to recalled immediately,
        // before any UI ever saw its content.
        let payload = ChatPayload {
            chat_id: "BOB".into(),
            chat_type: "direct".into(),
            content_type: "text".into(),
            content: "spoiler".into(),
            file_name: None,
            file_size: None,
            thumbnail: None,
            sender_peer_id: "ALICE".into(),
            sender_username: "alice".into(),
            timestamp: "2026-08-29T00:00:00Z".into(),
            msg_id: "uuid-late".into(),
            mentions: Vec::new(),
            via: None,
            reply_to: None,
        };
        let row = store_incoming_direct(&db, &payload);
        let row = reconcile_pending_recall(&db, &row);
        assert!(row.is_recalled);
        assert_eq!(row.content, "");
        // The cache row is consumed; a re-delivery of the same original is
        // deduped by msg_id before it ever reaches the store.
        let cached: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM message_recalls WHERE target_msg_id = 'uuid-late'",
                &[],
                |r| r.get(0),
            )
            .unwrap_or(0);
        assert_eq!(cached, 0);
        // And the DB copy is flagged too (not just the returned struct).
        let stored = get_messages(&db, "ALICE", 10, 0);
        assert!(stored[0].is_recalled);
        assert_eq!(stored[0].content, "");
    }

    #[test]
    fn legacy_recall_matches_by_timestamp_fallback() {
        let db = temp_db("recall-legacy");
        insert_message(
            &db, "ALICE", "direct", "ALICE", "alice", "text", "old message",
            None, None, None, "2026-08-29T12:00:00Z", true, "",
        );
        // No msg_id (pre-recall client): the exact timestamp locates the row.
        assert_eq!(
            apply_recall_to_db(
                &db, "direct", "ALICE", "ALICE",
                &RecallPayload { target_msg_id: String::new(), timestamp: "2026-08-29T12:00:00Z".into() },
            ),
            Some(1)
        );
        let rows = get_messages(&db, "ALICE", 10, 0);
        assert!(rows[0].is_recalled);
        assert_eq!(rows[0].content, "");
    }

    #[test]
    fn forward_card_is_a_parseable_card_with_author_and_clipped_text() {
        let long = "x".repeat(FORWARD_MAX_CHARS + 50);
        let raw = forward_card("  alice  ", &long);
        let v: serde_json::Value = serde_json::from_str(&raw).expect("forward card is valid JSON");
        assert_eq!(v["card"]["style"], "forward");
        // Whitespace around the author name is dropped; the body is clipped to
        // the excerpt ceiling rather than sent at full length.
        assert_eq!(v["card"]["title"], "alice");
        assert_eq!(v["card"]["rows"][0]["type"], "text");
        assert_eq!(
            v["card"]["rows"][0]["text"].as_str().unwrap().chars().count(),
            FORWARD_MAX_CHARS
        );
    }
}
