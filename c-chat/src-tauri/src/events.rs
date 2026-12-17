// Event definitions and emission helpers (Rust -> Frontend)

use serde::{Deserialize, Serialize};
use tauri::{Emitter, Runtime};
use tracing::warn;

pub const NEW_MESSAGE: &str = "new-message";
pub const MESSAGE_STATUS: &str = "message-status";
pub const FRIEND_REQUEST: &str = "friend-request";
pub const FRIEND_ACCEPTED: &str = "friend-accepted";
pub const FRIEND_REJECTED: &str = "friend-rejected";
/// The peer removed us as a friend (we drop them locally + show a quiet note).
pub const FRIEND_REMOVED: &str = "friend-removed";
pub const PEER_ONLINE: &str = "peer-online";
pub const PEER_OFFLINE: &str = "peer-offline";
/// How the peer is reachable right now (direct / relay / failed) — see
/// `network::LinkKind`. Payload is the peer id; the list re-reads the field.
pub const PEER_LINK: &str = "peer-link";
pub const PEER_DISCOVERED: &str = "peer-discovered";
pub const CONNECT_FAILED: &str = "connect-failed";
/// A peer refused our connection because its privacy mode forbids relayed
/// traffic. The payload is the peer id (string).
pub const PRIVACY_REJECTED: &str = "privacy-rejected";
pub const FILE_PROGRESS: &str = "file-progress";
pub const TRANSFER_START: &str = "transfer-start";
pub const TRANSFER_COMPLETE: &str = "transfer-complete";
pub const TRANSFER_FAILED: &str = "transfer-failed";
/// A peer offered us a file; we record it as pending and wait for the user to
/// download or decline it. Carries the offer metadata (in `pending-offer`).
pub const FILE_OFFER: &str = "file-offer";
/// A pending incoming file decision changed (accepted/declined) so the
/// frontend can refresh the message status badge.
pub const FILE_STATUS: &str = "file-status";
pub const SAFETY_CODE: &str = "safety-code";
pub const GROUP_ROSTER_UPDATED: &str = "group-roster-updated";
pub const GROUP_META_UPDATED: &str = "group-meta-updated";
pub const GROUP_CODES_UPDATED: &str = "group-codes-updated";
pub const GROUP_DISBANDED: &str = "group-disbanded";
pub const GROUP_REMOVED: &str = "group-removed";
pub const GROUP_RECEIPT: &str = "group-receipt";
/// A message was recalled (by us or by the peer). The frontend flips the
/// bubble into the compact "recalled" notice; the row itself is never
/// deleted, only flagged and cleared.
pub const MESSAGE_RECALLED: &str = "message-recalled";
/// A message row changed in place: edited text or an attached reply snapshot.
/// Payload is the full updated `MessageRow`; the frontend replaces the row.
pub const MESSAGE_UPDATED: &str = "message-updated";
/// Multi-account: lifecycle of a hot account switch. Phases: "preparing",
/// "teardown", "done" (new account active), "failed" (aborted, previous
/// state intact).
pub const ACCOUNT_SWITCHED: &str = "account-switched";
/// Multi-account: one account was permanently deleted. `active_after` is the
/// account the app now runs as, when the deleted one was the active one.
pub const ACCOUNT_DELETED: &str = "account-deleted";
/// mDNS saw a new C-Chat node on the LAN (profile data follows via
/// `peer-discovered` once the Hello handshake completes).
pub const LAN_PEER_FOUND: &str = "lan-peer-found";
/// A previously mDNS-discovered node left the LAN.
pub const LAN_PEER_LOST: &str = "lan-peer-lost";
/// Real network status of the iroh endpoint (P2-2). Payload is the plain
/// string "connecting" | "online" | "offline"; the frontend mirrors it
/// into the sidebar lamp. Emitted only on state CHANGES (plus once at
/// startup), so the event stream stays tiny.
pub const NET_STATUS: &str = "net-status";

#[derive(Serialize, Deserialize, Clone)]
pub struct DiscoveredPeer {
    pub peer_id: String,
    pub username: String,
    pub avatar_type: String,
    pub avatar_data: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct FileProgress {
    pub transfer_id: String,
    pub transferred: u64,
    pub total: u64,
    pub direction: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct TransferDone {
    pub transfer_id: String,
    pub path: String,
    pub direction: String,
}

/// A file offer that arrived (receiver side): the message id (to badge the
/// bubble), the transfer id, sender, name and size.
#[derive(Serialize, Deserialize, Clone)]
pub struct PendingOffer {
    pub transfer_id: String,
    pub peer_id: String,
    pub file_name: String,
    pub file_size: u64,
    pub message_id: i64,
}

/// Frontend badge refresh for a file message: media type and transfer status.
#[derive(Serialize, Deserialize, Clone)]
pub struct FileStatusEvent {
    pub message_id: i64,
    pub transfer_id: String,
    pub status: String, // "pending" | "accepted" | "declined" | "completed" | "failed"
    pub path: Option<String>,
    /// Optional user-facing label (e.g. "对方网络不可达 (Peer unreachable)").
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct SafetyCodeInfo {
    pub peer_id: String,
    pub username: String,
    pub code: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct MessageStatus {
    pub id: i64,
    pub is_sent: bool,
    /// "pending" | "sent" | "failed" (omitted by older emitters).
    #[serde(default)]
    pub delivery_state: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct GroupIdEvent {
    pub group_id: i64,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct GroupRemovedEvent {
    pub group_id: i64,
    pub topic: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct GroupReceiptEvent {
    pub chat_id: String,
    pub msg_id: String,
    pub peer_id: String,
}

/// Payload of the `message-recalled` event: which local row was flipped to
/// recalled. `message_id` is scoped to the local account database (the sender
/// and each receiver each reference their own copy of the row).
#[derive(Serialize, Deserialize, Clone)]
pub struct MessageRecalledEvent {
    /// Conversation the recalled message lives in (peer id or group topic).
    pub chat_id: String,
    /// Local row id of the recalled message.
    pub message_id: i64,
    /// Stable UUID of the recalled message (empty for legacy rows matched by
    /// the timestamp fallback).
    #[serde(default)]
    pub msg_id: String,
}

/// Phase payload of the `account-switched` event.
#[derive(Serialize, Deserialize, Clone)]
pub struct AccountSwitchPhase {
    /// "preparing" | "teardown" | "done" | "failed"
    pub phase: String,
    pub account_id: String,
    /// Set on "done": the new account's profile when it was auto-logged-in.
    #[serde(default)]
    pub profile: Option<crate::user::ProfileInfo>,
    /// Set on "failed".
    #[serde(default)]
    pub error: Option<String>,
}

/// Payload of the `account-deleted` event.
///
/// The frontend needs this because deletion is not a switch: the account list
/// shrank, and a deleted active account leaves the app running as someone else.
#[derive(Serialize, Deserialize, Clone)]
pub struct AccountDeleted {
    pub account_id: String,
    #[serde(default)]
    pub active_after: Option<String>,
}

/// Payload of the `lan-peer-found` / `lan-peer-lost` events.
#[derive(Serialize, Deserialize, Clone)]
pub struct LanPeerEvent {
    pub peer_id: String,
}

/// Emit a UI event to the frontend. Generic over the Tauri runtime so tests
/// can drive the same code paths with the mock runtime.
pub fn emit_event<R: Runtime, T: Serialize + Clone>(app: &tauri::AppHandle<R>, event: &str, payload: &T) {
    if let Err(e) = app.emit(event, payload) {
        warn!(event, error = %e, "Failed to emit event to frontend");
    }
    // Card 4: one choke point for extension events. `hook` returns immediately
    // when no extension subscribes, which is the case for every ordinary user
    // who never installed one.
    crate::ext::runtime::hook(app, event, payload);
}
