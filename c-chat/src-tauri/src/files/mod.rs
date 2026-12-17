// File transfer module
//
// Chunked E2E-encrypted file transfer over the request-response protocol.
// - Sender: offer -> (accept) -> sequential 256 KiB chunks with progress
// - Receiver: auto-accept, write to .cchat-data/received/, thumbnail images

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde::{Deserialize, Serialize};
use tauri::Runtime;
use tracing::{info, warn};

use crate::crypto::e2e::E2eSession;
use crate::network::{GroupFileMeta, InnerRequest, InnerResponse, NetCommand, WireRequest, WireResponse};
use crate::{events, groups, messaging, AppState};

pub const CHUNK_SIZE: usize = 256 * 1024;

/// User-facing reason shown when a file transfer cannot be routed at all
/// (peer unreachable and no relay / signaling fallback exists for files).
pub const PEER_UNREACHABLE_LABEL: &str = "对方网络不可达 (Peer unreachable)";

/// Maximum incoming file size accepted (2 GiB).  Offers exceeding this limit
/// are rejected to prevent a malicious peer from filling the disk.
pub const MAX_INCOMING_FILE_SIZE: u64 = 2 * 1024 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone)]
pub struct TransferInfo {
    pub id: String,
    pub peer_id: String,
    pub file_name: String,
    pub file_size: u64,
    pub transferred: u64,
    pub direction: String, // "outgoing" | "incoming"
    pub status: String,    // "active" | "completed" | "failed"
}

struct ActiveReceive {
    file: std::fs::File,
    path: PathBuf,
    peer_id: String,
    name: String,
    size: u64,
    transferred: u64,
    /// Conversation the file belongs to ("direct" | "group"), so the completion
    /// path can update the right chat without inserting a stray bubble.
    chat_type: String,
}

pub struct TransferRegistry {
    receives: Mutex<HashMap<String, ActiveReceive>>,
    /// In-flight outgoing serves keyed by "transfer_id:peer", so a group file
    /// is streamed at most once per requesting member at a time.
    serves: Mutex<HashSet<String>>,
    /// Transfers the user aborted. Send loops poll this and stop at the next
    /// chunk boundary (or while waiting for the recipient to accept).
    aborts: Mutex<HashSet<String>>,
}

impl TransferRegistry {
    pub fn new() -> Self {
        Self {
            receives: Mutex::new(HashMap::new()),
            serves: Mutex::new(HashSet::new()),
            aborts: Mutex::new(HashSet::new()),
        }
    }

    pub fn request_abort(&self, transfer_id: &str) {
        self.aborts
            .lock()
            .expect("aborts mutex")
            .insert(transfer_id.to_string());
    }

    pub fn is_aborted(&self, transfer_id: &str) -> bool {
        self.aborts
            .lock()
            .expect("aborts mutex")
            .contains(transfer_id)
    }

    pub fn clear_abort(&self, transfer_id: &str) {
        self.aborts
            .lock()
            .expect("aborts mutex")
            .remove(transfer_id);
    }
}

fn sanitize_file_name(name: &str) -> String {
    let name = Path::new(name)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || ".-_ ".contains(c) { c } else { '_' })
        .collect();
    if cleaned.is_empty() { "file".into() } else { cleaned }
}

pub(crate) fn is_image_name(name: &str) -> bool {
    matches!(
        Path::new(name).extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()).as_deref(),
        Some("png") | Some("jpg") | Some("jpeg") | Some("webp") | Some("gif") | Some("bmp")
    )
}

/// Generate a base64 PNG thumbnail data URL for an image file.
pub fn make_thumbnail(path: &Path) -> Option<String> {
    let img = image::open(path).ok()?;
    let thumb = img.thumbnail(320, 320);
    let mut buf: Vec<u8> = Vec::new();
    thumb
        .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
        .ok()?;
    Some(format!("data:image/png;base64,{}", B64.encode(&buf)))
}

fn record_transfer(
    state: &AppState,
    id: &str,
    peer_id: &str,
    name: &str,
    path: Option<&str>,
    size: u64,
    transferred: u64,
    direction: &str,
    status: &str,
) {
    let _ = state.db.execute(
        "INSERT INTO file_transfers (id, peer_id, file_name, file_path, file_size, transferred, direction, status)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(id) DO UPDATE SET
             transferred = excluded.transferred,
             status = excluded.status,
             file_path = COALESCE(excluded.file_path, file_path)",
        &[
            &id,
            &peer_id,
            &name,
            &path,
            &(size as i64),
            &(transferred as i64),
            &direction,
            &status,
        ],
    );
}

/// History listing of the file_transfers table. No Tauri command exposes
/// this anymore (P2-4 removed the unused `get_transfers` IPC); live tests
/// exercise the DB bookkeeping through it, hence the test gate.
#[cfg(test)]
pub fn get_transfers(state: &AppState) -> Vec<TransferInfo> {
    state
        .db
        .query_all(
            "SELECT id, peer_id, file_name, file_size, transferred, direction, status
             FROM file_transfers ORDER BY created_at DESC LIMIT 50",
            &[],
            |r| Ok(TransferInfo {
                id: r.get(0)?,
                peer_id: r.get(1)?,
                file_name: r.get(2)?,
                file_size: r.get::<_, i64>(3)? as u64,
                transferred: r.get::<_, i64>(4)? as u64,
                direction: r.get(5)?,
                status: r.get(6)?,
            }),
        )
        .unwrap_or_default()
}

/// Receiver side: an incoming file offer arrived. Record it as a pending
/// (not yet accepted) transfer, surface it as a file/image message so the user
/// can right-click to download or decline, and notify the frontend.
pub fn record_pending_offer<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer_id: String,
    transfer_id: &str,
    name: &str,
    size: u64,
    thumbnail: Option<String>,
) {
    // Reject oversized files before recording anything
    if size > MAX_INCOMING_FILE_SIZE {
        warn!(
            peer = %crate::logging::redact_peer_id(&peer_id),
            name, size, "Rejecting file offer: exceeds maximum size"
        );
        return;
    }

    let _ = state.db.execute(
        "INSERT INTO file_transfers (id, peer_id, file_name, file_path, file_size, transferred, direction, status)
         VALUES (?1, ?2, ?3, NULL, ?4, 0, 'incoming', 'pending')
         ON CONFLICT(id) DO UPDATE SET
             file_name = excluded.file_name,
             file_size = excluded.file_size,
             status = 'pending'",
        &[&transfer_id, &peer_id, &name, &(size as i64)],
    );

    let thumbnail = messaging::sanitize_thumbnail(thumbnail.as_deref()).map(|s| s.to_string());
    let timestamp = chrono::Utc::now().to_rfc3339();

    // A retried direct transfer reuses the same transfer id. Keep the original
    // incoming bubble and just refresh its status instead of adding a duplicate.
    if let Some(message_id) = messaging::file_message_id(&state.db, transfer_id) {
        events::emit_event(app, events::FILE_STATUS, &events::FileStatusEvent {
            message_id,
            transfer_id: transfer_id.to_string(),
            status: "pending".into(),
            path: None,
            label: None,
        });
        events::emit_event(app, events::FILE_OFFER, &events::PendingOffer {
            transfer_id: transfer_id.to_string(),
            peer_id: peer_id.clone(),
            file_name: name.to_string(),
            file_size: size,
            message_id,
        });
        return;
    }

    let mut row = messaging::insert_message_with_transfer(
        &state.db,
        &peer_id,
        "direct",
        &peer_id,
        "",
        if is_image_name(name) { "image" } else { "file" },
        "",
        Some(name),
        Some(size as i64),
        thumbnail.as_deref(),
        &timestamp,
        true,
        "",
        transfer_id,
    );
    // The immediate event row must carry the pending status too; otherwise the
    // bubble claims the file is already saved until the chat is re-fetched.
    row.file_status = Some("pending".into());
    events::emit_event(app, events::NEW_MESSAGE, &row);
    events::emit_event(app, events::FILE_OFFER, &events::PendingOffer {
        transfer_id: transfer_id.to_string(),
        peer_id: peer_id.clone(),
        file_name: name.to_string(),
        file_size: size,
        message_id: row.id,
    });
}

/// Record whether a pending transfer was downloaded (accepted) or declined.
/// The polling sender reads this status to decide whether to start sending.
pub fn record_decision(db: &crate::db::Database, transfer_id: &str, accept: bool) {
    let status = if accept { "accepted" } else { "declined" };
    let _ = db.execute("UPDATE file_transfers SET status = ?1 WHERE id = ?2", &[&status, &transfer_id]);
}

/// Look up a pending incoming transfer by id (for the accept/decline command).
pub struct PendingTransferRow {
    pub peer_id: String,
    pub file_size: u64,
    pub status: String,
}

pub fn pending_transfer(db: &crate::db::Database, id: &str) -> Option<PendingTransferRow> {
    db.query_row(
        "SELECT peer_id, file_size, status FROM file_transfers WHERE id = ?1",
        &[&id],
        |r| Ok(PendingTransferRow {
            peer_id: r.get(0)?,
            file_size: r.get::<_, i64>(1)? as u64,
            status: r.get(2)?,
        }),
    )
    .ok()
}

// ---------------------------------------------------------------------------
// Sending
// ---------------------------------------------------------------------------

async fn send_encrypted(
    state: &Arc<AppState>,
    peer: String,
    session: &Arc<E2eSession>,
    inner: InnerRequest,
) -> Result<InnerResponse, String> {
    let plain = serde_json::to_vec(&inner).map_err(|e| e.to_string())?;
    let ct = session.encrypt(&plain).map_err(|e| e.to_string())?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let _ = state.net_tx.send(NetCommand::SendRequest {
        peer,
        req: WireRequest::Encrypted { ciphertext: B64.encode(ct) },
        reply: Some(tx),
    });
    let resp = rx
        .await
        .map_err(|_| "transfer interrupted".to_string())?
        .map_err(|e| format!("transfer failed: {e}"))?;
    match resp {
        WireResponse::Encrypted { ciphertext } => {
            let bytes = B64.decode(ciphertext.as_bytes()).map_err(|e| e.to_string())?;
            let plain = session.decrypt(&bytes).map_err(|e| e.to_string())?;
            serde_json::from_slice(&plain).map_err(|e| e.to_string())
        }
        _ => Err("unexpected response".into()),
    }
}

/// Fire-and-forget encrypted request (no reply awaited). Used for the file
/// offer, whose acceptance is delivered asynchronously via FileDecision.
fn send_encrypted_forget(
    state: &Arc<AppState>,
    peer: String,
    session: &Arc<E2eSession>,
    inner: InnerRequest,
) {
    if let Ok(plain) = serde_json::to_vec(&inner) {
        if let Ok(ct) = session.encrypt(&plain) {
            let _ = state.net_tx.send(NetCommand::SendRequest {
                peer,
                req: WireRequest::Encrypted { ciphertext: B64.encode(ct) },
                reply: None,
            });
        }
    }
}

/// Notify the sender whether we downloaded (accept) or declined their file.
pub async fn send_decision(
    state: &Arc<AppState>,
    peer_id: &str,
    transfer_id: &str,
    accept: bool,
) -> Result<(), String> {
    let peer = crate::network::canonical_hex(peer_id).ok_or_else(|| "invalid peer id".to_string())?;
    let session = messaging::ensure_session(state, peer.clone()).await?;
    send_encrypted_forget(state, peer, &session, InnerRequest::FileDecision {
        transfer_id: transfer_id.to_string(),
        accept,
    });
    Ok(())
}

/// How long the sender waits for the recipient to accept or decline an offer
/// before the transfer is aborted.
pub const OFFER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Read the current status of a file transfer from the local DB.
fn transfer_status(state: &Arc<AppState>, id: &str) -> Option<String> {
    state
        .db
        .query_row("SELECT status FROM file_transfers WHERE id = ?1", &[&id], |r| r.get(0))
        .ok()
}

/// Update a transfer's status.
pub fn update_transfer_status(db: &crate::db::Database, id: &str, status: &str) {
    let _ = db.execute("UPDATE file_transfers SET status = ?1 WHERE id = ?2", &[&status, &id]);
}

/// Emit a badge refresh for the message linked to `transfer_id`.
fn emit_transfer_status<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    transfer_id: &str,
    status: &str,
    path: Option<&str>,
    label: Option<String>,
) {
    let Some(message_id) = messaging::file_message_id(&state.db, transfer_id) else {
        return;
    };
    events::emit_event(
        app,
        events::FILE_STATUS,
        &events::FileStatusEvent {
            message_id,
            transfer_id: transfer_id.to_string(),
            status: status.to_string(),
            path: path.map(|p| p.to_string()),
            label,
        },
    );
}

/// Fail an outgoing transfer and update its bubble. Used for aborts, chunk
/// errors and unreachable peers so it never stays stuck on "sending…".
#[allow(clippy::too_many_arguments)]
fn fail_outgoing<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer_id: &str,
    transfer_id: &str,
    name: &str,
    path: &str,
    size: u64,
    transferred: u64,
    status: &str,
    label: Option<String>,
) {
    record_transfer(
        state,
        transfer_id,
        peer_id,
        name,
        Some(path),
        size,
        transferred,
        "outgoing",
        status,
    );
    events::emit_event(app, events::TRANSFER_FAILED, &transfer_id.to_string());
    emit_transfer_status(state, app, transfer_id, status, None, label);
}

/// Send a file to a friend: offer, then sequential encrypted chunks.
pub async fn send_file<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer_id: &str,
    file_path: &str,
) -> Result<TransferInfo, String> {
    let peer = crate::network::canonical_hex(peer_id).ok_or_else(|| "invalid peer id".to_string())?;
    let src = PathBuf::from(file_path);
    if !src.is_file() {
        return Err("file not found".into());
    }
    let meta = std::fs::metadata(&src).map_err(|e| e.to_string())?;
    let name = sanitize_file_name(&src.file_name().unwrap_or_default().to_string_lossy());
    let transfer_id = uuid::Uuid::new_v4().to_string();

    // "waiting" until the recipient explicitly accepts the offer, so the
    // sender's bubble communicates that we are waiting for the other side.
    record_transfer(state, &transfer_id, peer_id, &name, Some(file_path), meta.len(), 0, "outgoing", "waiting");

    // Insert the outgoing file bubble immediately so the sender sees it in chat
    // right away (with an image thumbnail preview). Later TRANSFER_COMPLETE /
    // FILE_STATUS events flip its badge to saved / failed.
    let thumbnail = if is_image_name(&name) { make_thumbnail(&src) } else { None };
    let own_username = state.username.lock().expect("username mutex").clone().unwrap_or_default();
    let timestamp = chrono::Utc::now().to_rfc3339();
    let mut row = messaging::insert_message_with_transfer(
        &state.db,
        peer_id,
        "direct",
        &state.peer_id_str,
        &own_username,
        if is_image_name(&name) { "image" } else { "file" },
        file_path,
        Some(&name),
        Some(meta.len() as i64),
        thumbnail.as_deref(),
        &timestamp,
        true,
        "",
        &transfer_id,
    );
    row.file_status = Some("waiting".into());
    row.transfer_path = Some(file_path.to_string());
    events::emit_event(app, events::NEW_MESSAGE, &row);
    emit_transfer_status(state, app, &transfer_id, "waiting", Some(file_path), None);

    run_outgoing_transfer(
        state,
        app,
        peer.clone(),
        &transfer_id,
        &src,
        &name,
        meta.len(),
        thumbnail,
    )
    .await
}

/// Retry a failed/cancelled direct file transfer, reusing the original
/// transfer id and chat bubble instead of inserting a duplicate message.
pub async fn retry_direct_transfer<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    transfer_id: &str,
) -> Result<TransferInfo, String> {
    let (peer_id, name, file_path, direction, status): (String, String, String, String, String) =
        state
            .db
            .query_row(
                "SELECT peer_id, file_name, COALESCE(file_path, ''), direction, status
                 FROM file_transfers WHERE id = ?1",
                &[&transfer_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .map_err(|_| "transfer not found".to_string())?;
    if direction != "outgoing" {
        return Err("only outgoing transfers can be retried".into());
    }
    if status == "completed" {
        return Err("transfer already completed".into());
    }
    if messaging::transfer_chat_type(&state.db, transfer_id).as_deref() == Some("group") {
        return Err("group files are re-sent as a new message".into());
    }
    let src = PathBuf::from(&file_path);
    if !src.is_file() {
        return Err("source file is gone".into());
    }
    let meta = std::fs::metadata(&src).map_err(|e| e.to_string())?;
    let thumbnail = if is_image_name(&name) { make_thumbnail(&src) } else { None };

    state.transfers.clear_abort(transfer_id);
    record_transfer(state, transfer_id, &peer_id, &name, Some(&file_path), meta.len(), 0, "outgoing", "waiting");
    emit_transfer_status(state, app, transfer_id, "waiting", Some(&file_path), None);

    let peer = crate::network::canonical_hex(&peer_id)
        .ok_or_else(|| "invalid peer id".to_string())?;
    run_outgoing_transfer(state, app, peer, transfer_id, &src, &name, meta.len(), thumbnail).await
}

/// Abort an outgoing transfer. The send loop notices the flag, stops at the
/// next chunk boundary and marks the bubble as cancelled.
pub fn abort_file_transfer<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    transfer_id: &str,
) -> Result<(), String> {
    let (peer_id, name, file_path, size, transferred, direction, status): (
        String,
        String,
        String,
        u64,
        u64,
        String,
        String,
    ) = state
        .db
        .query_row(
            "SELECT peer_id, file_name, COALESCE(file_path, ''), file_size, transferred, direction, status
             FROM file_transfers WHERE id = ?1",
            &[&transfer_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get::<_, i64>(3)? as u64,
                    r.get::<_, i64>(4)? as u64,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .map_err(|_| "transfer not found".to_string())?;
    if direction != "outgoing" {
        return Err("only outgoing transfers can be aborted".into());
    }
    if matches!(status.as_str(), "completed" | "failed" | "cancelled" | "declined" | "timeout") {
        return Ok(());
    }
    state.transfers.request_abort(transfer_id);
    fail_outgoing(
        state,
        app,
        &peer_id,
        transfer_id,
        &name,
        &file_path,
        size,
        transferred,
        "cancelled",
        None,
    );
    Ok(())
}

/// Shared outgoing path used by both first attempts and retries.
#[allow(clippy::too_many_arguments)]
async fn run_outgoing_transfer<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer: String,
    transfer_id: &str,
    src: &Path,
    name: &str,
    size: u64,
    thumbnail: Option<String>,
) -> Result<TransferInfo, String> {
    let session = match messaging::ensure_session(state, peer.clone()).await {
        Ok(s) => s,
        Err(e) => {
            // Messages are queued offline and delivered on reconnect; files
            // have no such queued route. Fail the bubble with an explicit
            // "peer unreachable" label instead of leaving it stuck in limbo.
            let label = if !state.is_online(&peer) && !state.relay_active() {
                Some(PEER_UNREACHABLE_LABEL.to_string())
            } else {
                None
            };
            fail_outgoing(
                state,
                app,
                &peer,
                transfer_id,
                name,
                &src.to_string_lossy(),
                size,
                0,
                "failed",
                label,
            );
            return Err(e);
        }
    };

    // 1. Offer (fire-and-forget). The recipient is NOT auto-accepted; it does
    //    not begin receiving until the user explicitly chooses to download.
    //    The acceptance/decline arrives later as an InnerRequest::FileDecision,
    //    which flips this local transfer's status, so we poll for it.
    send_encrypted_forget(state, peer.clone(), &session, InnerRequest::FileOffer {
        transfer_id: transfer_id.to_string(),
        name: name.to_string(),
        size,
        thumbnail,
    });

    // 1b. Wait (with timeout) for the recipient's decision, polling the abort
    //     flag so cancelling a pending offer is immediate.
    let decided = {
        let mut accepted: Option<bool> = None;
        let deadline = std::time::Instant::now() + OFFER_TIMEOUT;
        while std::time::Instant::now() < deadline {
            if state.transfers.is_aborted(transfer_id) {
                accepted = Some(false);
                break;
            }
            match transfer_status(state, transfer_id).as_deref() {
                Some("accepted") => { accepted = Some(true); break; }
                Some("declined") => { accepted = Some(false); break; }
                Some("cancelled") => { accepted = Some(false); break; }
                Some("failed") | Some("timeout") => { accepted = Some(false); break; }
                _ => {}
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        accepted
    };

    match decided {
        Some(true) => {}
        Some(false) => {
            let aborted = state.transfers.is_aborted(transfer_id);
            let status = if aborted { "cancelled" } else { "declined" };
            fail_outgoing(state, app, &peer, transfer_id, name, &src.to_string_lossy(), size, 0, status, None);
            return Err(if aborted {
                "transfer cancelled".into()
            } else {
                "receiver declined the file".into()
            });
        }
        None => {
            fail_outgoing(state, app, &peer, transfer_id, name, &src.to_string_lossy(), size, 0, "timeout", None);
            return Err("timed out waiting for the recipient to accept the file".into());
        }
    }

    record_transfer(state, transfer_id, &peer, name, Some(&src.to_string_lossy()), size, 0, "outgoing", "active");
    emit_transfer_status(state, app, transfer_id, "active", Some(&src.to_string_lossy()), None);

    // 2. Chunked transfer with progress events
    use std::io::Read;
    let mut file = std::fs::File::open(src).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut transferred: u64 = 0;
    let mut seq: u32 = 0;
    loop {
        if state.transfers.is_aborted(transfer_id) {
            fail_outgoing(state, app, &peer, transfer_id, name, &src.to_string_lossy(), size, transferred, "cancelled", None);
            return Err("transfer cancelled".into());
        }
        let n = match file.read(&mut buf) {
            Ok(n) => n,
            Err(e) => {
                fail_outgoing(state, app, &peer, transfer_id, name, &src.to_string_lossy(), size, transferred, "failed", None);
                return Err(e.to_string());
            }
        };
        let last = (transferred + n as u64) >= size;
        let chunk = B64.encode(&buf[..n]);
        let resp = send_encrypted(
            state,
            peer.clone(),
            &session,
            InnerRequest::FileChunk { transfer_id: transfer_id.to_string(), seq, data: chunk, last },
        )
        .await;
        if resp.is_err() {
            fail_outgoing(state, app, &peer, transfer_id, name, &src.to_string_lossy(), size, transferred, "failed", None);
            return Err("transfer interrupted".into());
        }
        transferred += n as u64;
        seq += 1;
        events::emit_event(app, events::FILE_PROGRESS, &events::FileProgress {
            transfer_id: transfer_id.to_string(),
            transferred,
            total: size,
            direction: "outgoing".into(),
        });
        if last || n == 0 {
            break;
        }
    }
    state.transfers.clear_abort(transfer_id);

    record_transfer(state, transfer_id, &peer, name, Some(&src.to_string_lossy()), size, transferred, "outgoing", "completed");
    events::emit_event(app, events::TRANSFER_COMPLETE, &events::TransferDone {
        transfer_id: transfer_id.to_string(),
        path: src.to_string_lossy().to_string(),
        direction: "outgoing".into(),
    });

    // The outgoing bubble was already inserted up-front (right after the offer)
    // so the sender can see it immediately; TRANSFER_COMPLETE flips its status.
    info!(size, "File sent");
    Ok(TransferInfo {
        id: transfer_id.to_string(),
        peer_id: peer,
        file_name: name.to_string(),
        file_size: size,
        transferred,
        direction: "outgoing".into(),
        status: "completed".into(),
    })
}

// ---------------------------------------------------------------------------
// Group files (broadcast offer + on-demand unicast pull)
// ---------------------------------------------------------------------------

/// Broadcast a file/image into a group. Only the metadata is published on the
/// gossip topic; members pull the bytes directly from us when they choose to
/// download, so the file is streamed once per requester and never fanned out
/// to the whole group.
pub async fn send_group_file<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    topic: &str,
    file_path: &str,
) -> Result<TransferInfo, String> {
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

    let src = PathBuf::from(file_path);
    if !src.is_file() {
        return Err("file not found".into());
    }
    let meta = std::fs::metadata(&src).map_err(|e| e.to_string())?;
    if meta.len() > MAX_INCOMING_FILE_SIZE {
        return Err("file is too large to send".into());
    }
    let name = sanitize_file_name(&src.file_name().unwrap_or_default().to_string_lossy());
    let transfer_id = uuid::Uuid::new_v4().to_string();
    let content_type = if is_image_name(&name) { "image" } else { "file" };
    let thumbnail = if is_image_name(&name) { make_thumbnail(&src) } else { None };

    record_transfer(state, &transfer_id, &state.peer_id_str, &name, Some(file_path), meta.len(), 0, "outgoing", "waiting");

    let (avatar_type, avatar_data) = state.avatar.lock().expect("avatar mutex").clone();
    let own_username = state.username.lock().expect("username mutex").clone().unwrap_or_default();
    let timestamp = chrono::Utc::now().to_rfc3339();
    let msg_id = uuid::Uuid::new_v4().to_string();
    let meta_json = serde_json::to_string(&GroupFileMeta {
        transfer_id: transfer_id.clone(),
        name: name.clone(),
        size: meta.len(),
        thumbnail: thumbnail.clone(),
    })
    .map_err(|e| e.to_string())?;

    let mut row = messaging::insert_message_with_transfer(
        &state.db,
        topic,
        "group",
        &state.peer_id_str,
        &own_username,
        content_type,
        &meta_json,
        Some(&name),
        Some(meta.len() as i64),
        thumbnail.as_deref(),
        &timestamp,
        false,
        &msg_id,
        &transfer_id,
    );
    row.file_status = Some("waiting".into());
    row.transfer_path = Some(file_path.to_string());
    events::emit_event(app, events::NEW_MESSAGE, &row);

    let mut payload = crate::network::GroupPayload {
        group_name: group.name.clone(),
        content_type: content_type.into(),
        content: meta_json,
        sender_peer_id: state.peer_id_str.clone(),
        sender_username: own_username,
        avatar_type,
        avatar_data,
        timestamp,
        msg_id,
        roster_version: group.roster_version,
        reply_to: None,
        signature: String::new(),
        mentions: Vec::new(),
    };
    crate::network::sign_group_payload(&state.identity, &mut payload);

    // No recipients: the offer is trivially delivered. Otherwise the message
    // stays pending until a member's receipt confirms the broadcast.
    let member_count = groups::get_members(&state.db, group_id).len();
    if member_count <= 1 {
        messaging::mark_message_sent(state, app, row.id);
        return Ok(TransferInfo {
            id: transfer_id,
            peer_id: state.peer_id_str.clone(),
            file_name: name,
            file_size: meta.len(),
            transferred: 0,
            direction: "outgoing".into(),
            status: "waiting".into(),
        });
    }

    if !state.is_network_online() {
        messaging::mark_message_failed(state, app, row.id);
        fail_outgoing(
            state,
            app,
            &state.peer_id_str,
            &transfer_id,
            &name,
            file_path,
            meta.len(),
            0,
            "failed",
            Some(crate::files::PEER_UNREACHABLE_LABEL.to_string()),
        );
        return Err("network offline; file message queued as failed".into());
    }

    match messaging::publish_group_envelope_ack(state, topic, &msg_key, &payload).await {
        Ok(()) => {}
        Err(e) => {
            warn!(topic, error = %e, "Group file offer publish failed");
            messaging::mark_message_failed(state, app, row.id);
            fail_outgoing(
                state,
                app,
                &state.peer_id_str,
                &transfer_id,
                &name,
                file_path,
                meta.len(),
                0,
                "failed",
                Some(e.clone()),
            );
            return Err(e);
        }
    }

    Ok(TransferInfo {
        id: transfer_id,
        peer_id: state.peer_id_str.clone(),
        file_name: name,
        file_size: meta.len(),
        transferred: 0,
        direction: "outgoing".into(),
        status: "waiting".into(),
    })
}

/// Receiver side of a group file offer: create the pending `file_transfers`
/// row (source = the sender's peer id) so the user can download it via the
/// regular accept flow. The chat bubble is inserted separately by
/// `groups::store_incoming_group_message`.
pub fn register_group_offer(db: &crate::db::Database, sender_peer_id: &str, meta: &GroupFileMeta) {
    if meta.size > MAX_INCOMING_FILE_SIZE {
        warn!(
            sender = %crate::logging::redact_peer_id(sender_peer_id),
            name = %meta.name, size = meta.size, "Rejecting group file offer: exceeds maximum size"
        );
        return;
    }
    let _ = db.execute(
        "INSERT INTO file_transfers (id, peer_id, file_name, file_path, file_size, transferred, direction, status)
         VALUES (?1, ?2, ?3, NULL, ?4, 0, 'incoming', 'pending')
         ON CONFLICT(id) DO UPDATE SET
             file_name = excluded.file_name,
             file_size = excluded.file_size,
             status = 'pending'",
        &[&meta.transfer_id, &sender_peer_id, &meta.name, &(meta.size as i64)],
    );
}

/// Sender side of an on-demand group file pull: stream an already-registered
/// outgoing file to one requesting member over an encrypted session.
pub async fn serve_file_to<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer: String,
    transfer_id: String,
) {
    let key = format!("{transfer_id}:{peer}");
    {
        let mut serving = state.transfers.serves.lock().expect("serves mutex");
        if !serving.insert(key.clone()) {
            return; // already streaming to this peer
        }
    }
    if let Err(e) = serve_file_inner(state, app, &peer, &transfer_id).await {
        warn!(error = %e, "Group file serve failed");
    }
    state.transfers.serves.lock().expect("serves mutex").remove(&key);
}

async fn serve_file_inner<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer: &str,
    transfer_id: &str,
) -> Result<(), String> {
    let (file_path, name, size): (String, String, u64) = state
        .db
        .query_row(
            "SELECT file_path, file_name, file_size FROM file_transfers
             WHERE id = ?1 AND direction = 'outgoing'",
            &[&transfer_id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)? as u64)),
        )
        .map_err(|_| "transfer not found".to_string())?;
    let src = PathBuf::from(&file_path);
    if !src.is_file() {
        return Err("source file is gone".into());
    }
    let session = messaging::ensure_session(state, peer.to_string()).await?;

    let mut file = std::fs::File::open(&src).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut transferred: u64 = 0;
    let mut seq: u32 = 0;
    loop {
        if state.transfers.is_aborted(transfer_id) {
            return Err("transfer cancelled".into());
        }
        let n = {
            use std::io::Read;
            file.read(&mut buf).map_err(|e| e.to_string())?
        };
        let last = (transferred + n as u64) >= size;
        let chunk = B64.encode(&buf[..n]);
        let resp = send_encrypted(
            state,
            peer.to_string(),
            &session,
            InnerRequest::FileChunk { transfer_id: transfer_id.to_string(), seq, data: chunk, last },
        )
        .await;
        if resp.is_err() {
            return Err("transfer interrupted".into());
        }
        transferred += n as u64;
        seq += 1;
        events::emit_event(app, events::FILE_PROGRESS, &events::FileProgress {
            transfer_id: transfer_id.to_string(),
            transferred,
            total: size,
            direction: "outgoing".into(),
        });
        if last || n == 0 {
            break;
        }
    }

    state.transfers.clear_abort(transfer_id);
    record_transfer(state, transfer_id, &state.peer_id_str, &name, Some(&file_path), size, transferred, "outgoing", "completed");
    events::emit_event(app, events::TRANSFER_COMPLETE, &events::TransferDone {
        transfer_id: transfer_id.to_string(),
        path: file_path,
        direction: "outgoing".into(),
    });
    info!(peer = %crate::logging::redact_peer_id(peer), size, "Group file served");
    Ok(())
}

// ---------------------------------------------------------------------------
// Receiving
// ---------------------------------------------------------------------------

/// Begin receiving a pending offer into a user-chosen destination path
/// (directory chosen via the save dialog). Creates the directory if needed and
/// ensures the final file does not overwrite an existing one.
pub fn begin_receive_to<R: Runtime>(
    state: &AppState,
    app: &tauri::AppHandle<R>,
    peer_id: String,
    transfer_id: String,
    dest_path: &Path,
) -> bool {
    let clean = sanitize_file_name(&dest_path.file_name().unwrap_or_default().to_string_lossy());
    let dir = dest_path.parent().unwrap_or_else(|| Path::new("."));
    if std::fs::create_dir_all(dir).is_err() {
        warn!("Failed to create destination directory");
        return false;
    }
    let mut path = dir.join(&clean);
    let mut counter = 1;
    while path.exists() {
        let stem = Path::new(&clean).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let ext = Path::new(&clean).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
        path = dir.join(format!("{stem}-{counter}{ext}"));
        counter += 1;
    }
    let size = pending_transfer(&state.db, &transfer_id)
        .map(|p| p.file_size)
        .unwrap_or(0);
    let chat_type = messaging::transfer_chat_type(&state.db, &transfer_id)
        .unwrap_or_else(|| "direct".into());
    let Ok(file) = std::fs::File::create(&path) else {
        warn!("Failed to create destination file");
        return false;
    };
    record_transfer(state, &transfer_id, &peer_id, &clean, Some(&path.to_string_lossy()), size, 0, "incoming", "active");
    state.transfers.receives.lock().expect("transfer mutex").insert(transfer_id.clone(), ActiveReceive {
        file,
        path: path.clone(),
        peer_id,
        name: clean,
        size,
        transferred: 0,
        chat_type,
    });
    events::emit_event(app, events::TRANSFER_START, &transfer_id);
    true
}

/// Write one received chunk; finalize the transfer on the last chunk.
pub fn receive_chunk<R: Runtime>(
    state: &AppState,
    app: &tauri::AppHandle<R>,
    transfer_id: &str,
    seq: u32,
    data_b64: &str,
    last: bool,
) {
    use std::io::Write;
    let Ok(bytes) = B64.decode(data_b64.as_bytes()) else {
        warn!(seq, "Invalid chunk encoding");
        return;
    };

    let mut registry = state.transfers.receives.lock().expect("transfer mutex");
    let Some(entry) = registry.get_mut(transfer_id) else {
        warn!("Chunk for unknown transfer");
        return;
    };
    // Reject chunks that would exceed the declared file size
    if entry.transferred + bytes.len() as u64 > entry.size {
        warn!(
            transferred = entry.transferred,
            chunk = bytes.len(),
            declared_size = entry.size,
            "Rejecting chunk: exceeds declared file size"
        );
        return;
    }
    if let Err(e) = entry.file.write_all(&bytes) {
        warn!(error = %e, "Failed to write chunk");
        return;
    }
    entry.transferred += bytes.len() as u64;

    let (transferred, size) = (entry.transferred, entry.size);
    events::emit_event(app, events::FILE_PROGRESS, &events::FileProgress {
        transfer_id: transfer_id.to_string(),
        transferred,
        total: size,
        direction: "incoming".into(),
    });

    if last {
        let entry = registry.remove(transfer_id).expect("present");
        drop(registry);
        let _ = entry.file.sync_all();

        record_transfer(state, transfer_id, &entry.peer_id, &entry.name, Some(&entry.path.to_string_lossy()), size, transferred, "incoming", "completed");
        events::emit_event(app, events::TRANSFER_COMPLETE, &events::TransferDone {
            transfer_id: transfer_id.to_string(),
            path: entry.path.to_string_lossy().to_string(),
            direction: "incoming".into(),
        });

        // Group files already have a bubble (inserted from the broadcast offer),
        // so the completion just flips its status via `file-transfers`; a new
        // message would duplicate it. Direct files keep the historical
        // "received file" bubble.
        if entry.chat_type != "group" {
            let thumbnail = if is_image_name(&entry.name) { make_thumbnail(&entry.path) } else { None };
            let friend = crate::friends::friend_row(&state.db, entry.peer_id.clone());
            let sender_name = friend.map(|f| f.username).unwrap_or_default();
            let timestamp = chrono::Utc::now().to_rfc3339();
            let row = messaging::insert_message(
                &state.db,
                &entry.peer_id,
                "direct",
                &entry.peer_id,
                &sender_name,
                if is_image_name(&entry.name) { "image" } else { "file" },
                &entry.path.to_string_lossy(),
                Some(&entry.name),
                Some(size as i64),
                thumbnail.as_deref(),
                &timestamp,
                true,
                "",
            );
            events::emit_event(app, events::NEW_MESSAGE, &row);
        }
        info!(size, "File received");
    }
}
