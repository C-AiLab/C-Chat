// Tauri command handlers — the IPC bridge between frontend and Rust core.
// All commands return Result<T, String>; the frontend shows toasts on errors.

use std::path::Path;
use std::sync::Arc;

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde::Serialize;
use tauri::State;

use crate::account::AccountManager;
use crate::network::{self, NetCommand, WireRequest};
use crate::user::ProfileInfo;
use crate::{events, files, friends, groups, messaging, user, AppState};

pub mod ext;
pub mod launch;
pub mod slash;

// ---------------------------------------------------------------------------
// Bootstrap / auth
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct BootstrapInfo {
    pub compliance_accepted: bool,
    pub user_exists: bool,
    pub peer_id: String,
    /// One-shot flag: a staged backup restore was applied on this launch.
    pub data_restored: bool,
}

#[tauri::command]
pub fn get_bootstrap(mgr: State<'_, Arc<AccountManager>>) -> BootstrapInfo {
    let state = mgr.current();
    BootstrapInfo {
        compliance_accepted: user::is_compliance_accepted(&state.db),
        user_exists: user::has_user(&state.db),
        peer_id: state.peer_id_str.clone(),
        data_restored: crate::backup::consume_restored_ok_marker(),
    }
}

#[tauri::command]
pub fn accept_compliance(mgr: State<'_, Arc<AccountManager>>) -> Result<(), String> {
    let state = mgr.current();
    user::accept_compliance(&state.db);
    Ok(())
}

#[tauri::command]
pub fn setup_user(
    mgr: State<'_, Arc<AccountManager>>,
    username: String,
    password: String,
    avatar_type: String,
    avatar_data: String,
) -> Result<ProfileInfo, String> {
    let state = mgr.current();
    let profile = user::setup_user(&state, &username, &password, &avatar_type, &avatar_data)?;
    announce_after_login(&state);
    Ok(profile)
}

#[tauri::command]
pub fn login(mgr: State<'_, Arc<AccountManager>>, password: String) -> Result<ProfileInfo, String> {
    let state = mgr.current();
    let profile = user::login(&state, &password)?;
    announce_after_login(&state);
    Ok(profile)
}

/// After login: subscribe group topics (and active invite-code rendezvous
/// topics so we can answer join handshakes), then introduce ourselves.
/// Also called by `account::switch_account` after a hot switch.
pub(crate) fn announce_after_login(state: &Arc<AppState>) {
    let now = chrono::Utc::now().to_rfc3339();
    for group in groups::get_groups(&state.db) {
        if group.disbanded {
            continue;
        }
        let _ = state.net_tx.send(NetCommand::Subscribe {
            topic: group.topic.clone(),
        });
        for code in groups::list_codes(&state.db, group.id, &now) {
            if code.active {
                let _ = state.net_tx.send(NetCommand::Subscribe {
                    topic: groups::join_topic(&code.code),
                });
            }
        }
    }
    let _ = state.net_tx.send(NetCommand::BroadcastHello);
}

/// Encrypt + publish a locally applied op on the group topic.
fn broadcast_op(state: &Arc<AppState>, group_id: i64, topic: &str, op: &groups::RosterOp) {
    if let Some(op_key) = messaging::group_op_key(state, group_id) {
        messaging::publish_group_op(state, topic, &op_key, op);
    }
}

/// Re-announce a group's full signed op-log on its topic (the same
/// anti-entropy unit the network loop runs periodically). Used right after
/// joining so existing members learn the new roster without waiting for the
/// periodic tick; receivers dedupe by op id, so repeats are harmless.
fn announce_group_op_log(state: &Arc<AppState>, group_id: i64, topic: &str) {
    let Some(secret) = groups::group_secret(&state.db, group_id) else { return };
    if secret.len() != 32 {
        return;
    }
    let mut s = [0u8; 32];
    s.copy_from_slice(&secret);
    let (_, op_key) = groups::derive_keys(&s);
    let ops = groups::all_ops(&state.db, group_id);
    if ops.is_empty() {
        return;
    }
    messaging::publish_group_ops_json(state, topic, &op_key, &ops);
}

#[tauri::command]
pub fn get_profile(mgr: State<'_, Arc<AccountManager>>) -> Result<ProfileInfo, String> {
    let state = mgr.current();
    user::get_profile(&state)
}

#[tauri::command]
pub fn update_avatar(
    mgr: State<'_, Arc<AccountManager>>,
    avatar_type: String,
    avatar_data: String,
) -> Result<ProfileInfo, String> {
    let state = mgr.current();
    let profile = user::update_avatar(&state, &avatar_type, &avatar_data)?;
    let _ = state.net_tx.send(NetCommand::BroadcastHello);
    Ok(profile)
}

#[tauri::command]
pub fn get_my_peer_id(mgr: State<'_, Arc<AccountManager>>) -> String {
    let state = mgr.current();
    state.peer_id_str.clone()
}

// ---------------------------------------------------------------------------
// Friends
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn add_friend(mgr: State<'_, Arc<AccountManager>>, peer_id: String) -> Result<(), String> {
    let state = mgr.current();
    let peer = network::canonical_hex(peer_id.trim()).ok_or_else(|| "invalid peer id".to_string())?;
    if peer == state.peer_id_str {
        return Err("you cannot add yourself".into());
    }
    let profile = state.own_profile().ok_or("not logged in")?;
    friends::add_outgoing_request(&state.db, peer.clone());
    let _ = state.net_tx.send(NetCommand::DeliverOnConnect {
        peer,
        req: WireRequest::FriendRequest(profile),
    });
    Ok(())
}

#[tauri::command]
pub async fn respond_friend(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    peer_id: String,
    accept: bool,
) -> Result<(), String> {
    let state = mgr.current();
    let peer = network::canonical_hex(&peer_id).ok_or_else(|| "invalid peer id".to_string())?;
    if accept {
        let row = friends::accept_incoming(&state.db, peer.clone())
            .ok_or("request not found")?;
        let profile = state.own_profile().ok_or("not logged in")?;
        let _ = state.net_tx.send(NetCommand::DeliverOnConnect {
            peer: peer.clone(),
            req: WireRequest::FriendAccept(profile),
        });
        // Show our side of the safety code
        show_safety_code(&state, &app, &row.peer_id, &row.username);
    } else {
        friends::remove_friend(&state.db, peer.clone());
        let _ = state.net_tx.send(NetCommand::DeliverOnConnect {
            peer,
            req: WireRequest::FriendReject,
        });
    }
    Ok(())
}

fn show_safety_code(state: &Arc<AppState>, app: &tauri::AppHandle, peer_id: &str, username: &str) {
    let flag_key = format!("safety_shown_{peer_id}");
    if user::get_setting(&state.db, &flag_key).is_some() {
        return;
    }
    let their_key: Vec<u8> = state
        .db
        .query_row(
            "SELECT public_key FROM friends WHERE peer_id = ?1",
            &[&peer_id],
            |r| r.get(0),
        )
        .unwrap_or_default();
    if their_key.len() != 32 {
        return;
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&their_key);
    let code = crate::crypto::Identity::derive_safety_code(&state.identity.public_key_bytes(), &key);
    user::set_setting(&state.db, &flag_key, "1");
    events::emit_event(app, events::SAFETY_CODE, &events::SafetyCodeInfo {
        peer_id: peer_id.to_string(),
        username: username.to_string(),
        code,
    });
}

#[tauri::command]
pub fn get_friends(mgr: State<'_, Arc<AccountManager>>) -> Vec<friends::FriendRow> {
    let state = mgr.current();
    let mut list = friends::get_friends(&state.db);
    let online = state.online.lock().expect("online mutex");
    for f in list.iter_mut() {
        // 本地助手没有对端连接，但永远可用：别让它在好友栏里显示成灰的离线条目。
        if crate::assistant::is_local(&state.db, &f.peer_id) {
            f.online = true;
            f.link = "direct".to_string();
            continue;
        }
        f.online = online.contains(&f.peer_id);
        let kind = state.link_of(&f.peer_id);
        f.link = match (f.online, kind) {
            (true, Some(k)) => k.as_str().to_string(),
            // Connected but no verdict recorded yet: a fresh connection is
            // relayed until a direct path shows up.
            (true, None) => "relay".to_string(),
            (false, Some(crate::network::LinkKind::Failed)) => "failed".to_string(),
            _ => "offline".to_string(),
        };
    }
    list
}

/// Global sidebar search: friends, groups and chat history in one shot
/// (see `search` module).
#[tauri::command]
pub fn global_search(
    mgr: State<'_, Arc<AccountManager>>,
    query: String,
) -> crate::search::GlobalSearchResults {
    let state = mgr.current();
    let online = state.online.lock().expect("online mutex").clone();
    crate::search::global_search(&state.db, &online, &query)
}

#[tauri::command]
pub fn remove_friend(mgr: State<'_, Arc<AccountManager>>, peer_id: String) -> Result<(), String> {
    let state = mgr.current();
    let peer = network::canonical_hex(peer_id.trim()).unwrap_or_else(|| peer_id.clone());
    friends::remove_friend(&state.db, peer.clone());
    // Tell the other side, persisting the notice if they are offline so it is
    // delivered when they reconnect (reuses the pending_deliveries queue).
    let _ = state.net_tx.send(NetCommand::DeliverOnConnect {
        peer,
        req: WireRequest::FriendRemove,
    });
    Ok(())
}

#[tauri::command]
pub fn get_discovered_peers(mgr: State<'_, Arc<AccountManager>>) -> Vec<events::DiscoveredPeer> {
    let state = mgr.current();
    let discovered = state.discovered.lock().expect("discovered mutex").clone();
    discovered
        .into_values()
        .filter(|p| {
            p.peer_id != state.peer_id_str
                && !state.db.exists(
                    "SELECT COUNT(*) FROM friends WHERE peer_id = ?1",
                    &[&p.peer_id],
                ).unwrap_or(false)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Groups v2 (role-based, signed roster ops)
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn create_group(mgr: State<'_, Arc<AccountManager>>, name: String) -> Result<groups::GroupRow, String> {
    let state = mgr.current();
    let own = user::get_profile(&state)?;
    let (info, genesis_ops) = groups::create_group(&state.db, &state.identity, &own.peer_id, &own.username, &name)?;
    let _ = state.net_tx.send(NetCommand::Subscribe { topic: info.row.topic.clone() });
    for op in &genesis_ops {
        broadcast_op(&state, info.row.id, &info.row.topic, op);
    }
    Ok(info.row)
}

#[tauri::command]
pub fn issue_invite_code(
    mgr: State<'_, Arc<AccountManager>>,
    group_id: i64,
    ttl_hours: i64,
    max_uses: i64,
) -> Result<groups::InviteCodeRow, String> {
    let state = mgr.current();
    let own = user::get_profile(&state)?;
    let (code, op) = groups::issue_invite_code(&state.db, &state.identity, &own.peer_id, group_id, ttl_hours, max_uses)?;
    let topic = groups::get_group(&state.db, group_id).map(|g| g.topic).ok_or("group not found")?;
    broadcast_op(&state, group_id, &topic, &op);
    // Listen for join handshakes on this code's rendezvous topic
    let _ = state.net_tx.send(NetCommand::Subscribe { topic: groups::join_topic(&code.code) });
    Ok(code)
}

#[tauri::command]
pub fn revoke_invite_code(mgr: State<'_, Arc<AccountManager>>, group_id: i64, code: String) -> Result<(), String> {
    let state = mgr.current();
    let own = user::get_profile(&state)?;
    let op = groups::revoke_invite_code(&state.db, &state.identity, &own.peer_id, group_id, &code)?;
    let topic = groups::get_group(&state.db, group_id).map(|g| g.topic).ok_or("group not found")?;
    broadcast_op(&state, group_id, &topic, &op);
    let _ = state.net_tx.send(NetCommand::Unsubscribe { topic: groups::join_topic(&code.trim().to_uppercase()) });
    Ok(())
}

#[tauri::command]
pub fn list_invite_codes(mgr: State<'_, Arc<AccountManager>>, group_id: i64) -> Vec<groups::InviteCodeRow> {
    let state = mgr.current();
    let now = chrono::Utc::now().to_rfc3339();
    groups::list_codes(&state.db, group_id, &now)
}

/// Subscribe to an invite code's rendezvous topic and keep re-announcing our
/// hello until an online member answers with an offer. Shared by the Tauri
/// command and the live E2E test so both exercise the same handshake timing.
pub(crate) async fn request_join_offer(
    state: &Arc<AppState>,
    code: &str,
    own_peer_id: &str,
    username: &str,
) -> Result<network::JoinOfferData, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    state.pending_joins.lock().expect("pending joins").insert(code.to_string(), tx);
    let hello = network::JoinHello { peer_id: own_peer_id.to_string(), username: username.to_string() };
    let data = serde_json::to_vec(&hello).map_err(|_| "serialize failed".to_string())?;
    let jtopic = groups::join_topic(code);
    let _ = state.net_tx.send(NetCommand::Subscribe { topic: jtopic.clone() });

    // A gossip topic's mesh is formed asynchronously: a hello published once
    // right after subscribing is routinely dropped before any neighbour exists,
    // and the answering member may also need a few seconds to dial us back
    // before it can unicast the offer. Keep re-publishing the hello until the
    // offer arrives (or the deadline passes) so the join is not a coin flip.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(40);
    let mut rx = rx;
    let offer = loop {
        let _ = state.net_tx.send(NetCommand::Publish { topic: jtopic.clone(), data: data.clone(), reply: None });
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break None;
        }
        let wait = remaining.min(std::time::Duration::from_secs(3));
        match tokio::time::timeout(wait, &mut rx).await {
            Ok(Ok(o)) => break Some(o),
            Ok(Err(_)) => break None,
            Err(_) => continue,
        }
    };
    let offer = match offer {
        Some(o) => o,
        None => {
            state.pending_joins.lock().expect("pending joins").remove(code);
            let _ = state.net_tx.send(NetCommand::Unsubscribe { topic: jtopic });
            return Err("no online member answered this invite code".into());
        }
    };
    let _ = state.net_tx.send(NetCommand::Unsubscribe { topic: jtopic });
    Ok(offer)
}

/// Direct variant of the join handshake for invite links that embed the
/// issuing member's peer id. The hello is unicast straight to that member, so
/// no gossip rendezvous topic is needed.
pub(crate) async fn request_join_offer_direct(
    state: &Arc<AppState>,
    code: &str,
    target_peer_id: &str,
) -> Result<network::JoinOfferData, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    state.pending_joins.lock().expect("pending joins").insert(code.to_string(), tx);
    let _ = state.net_tx.send(NetCommand::SendRequest {
        peer: target_peer_id.to_string(),
        req: WireRequest::GroupJoinHello { code: code.to_string() },
        reply: None,
    });
    match tokio::time::timeout(std::time::Duration::from_secs(20), rx).await {
        Ok(Ok(offer)) => Ok(offer),
        Ok(Err(_)) => {
            state.pending_joins.lock().expect("pending joins").remove(code);
            Err("invite link peer did not answer".into())
        }
        Err(_) => {
            state.pending_joins.lock().expect("pending joins").remove(code);
            Err("invite link peer is unreachable".into())
        }
    }
}

#[tauri::command]
pub async fn join_group_by_code(
    mgr: State<'_, Arc<AccountManager>>,
    invite_code: String,
    target_peer_id: Option<String>,
) -> Result<groups::GroupRow, String> {
    let state = mgr.current();
    use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
    let own = user::get_profile(&state)?;
    let code = invite_code.trim().to_uppercase();
    if code.len() != 6 {
        return Err("invite code must be 6 characters".into());
    }
    let target = target_peer_id
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty() && *p != own.peer_id.as_str());
    let offer = match target {
        Some(peer) => request_join_offer_direct(&state, &code, peer).await?,
        None => request_join_offer(&state, &code, &own.peer_id, &own.username).await?,
    };

    let secret = B64.decode(offer.secret_b64.as_bytes()).map_err(|_| "invalid group secret".to_string())?;
    let row = groups::complete_join(&state.db, &own.peer_id, &secret, &offer.ops)?;

    // Import history blocks (each a message-key-encrypted signed payload).
    if secret.len() == 32 && !offer.history.is_empty() {
        let mut s = [0u8; 32];
        s.copy_from_slice(&secret);
        let (msg_key, _) = groups::derive_keys(&s);
        for block in &offer.history {
            let Ok(ct) = B64.decode(block.as_bytes()) else { continue };
            let Ok(plain) = crate::crypto::e2e::decrypt_with_key(&msg_key, &ct) else { continue };
            let Ok(payload) = serde_json::from_slice::<network::GroupPayload>(&plain) else { continue };
            if payload.sender_peer_id == own.peer_id { continue; }
            if !network::verify_group_payload_signature(&payload, &payload.sender_peer_id) { continue; }
            if !payload.msg_id.is_empty()
                && state.db.exists("SELECT COUNT(*) FROM messages WHERE msg_id = ?1", &[&payload.msg_id]).unwrap_or(false)
            {
                continue;
            }
            groups::store_incoming_group_message(&state.db, &row.topic, &payload);
            if let Some(meta) = groups::group_file_meta(&payload) {
                files::register_group_offer(&state.db, &payload.sender_peer_id, &meta);
            }
        }
    }

    let _ = state.net_tx.send(NetCommand::Subscribe { topic: row.topic.clone() });
    // Announce our membership with a self-signed Join op.
    let version = (row.roster_version + 1) as u64;
    let op = groups::sign_op(&state.identity, &own.peer_id, &row.topic, version, groups::OpKind::Join {
        username: own.username.clone(),
        founder: false,
    });
    let _ = groups::apply_op(&state.db, &op, &own.peer_id);
    broadcast_op(&state, row.id, &row.topic, &op);
    // A lone publish right after subscribing often races with gossip mesh
    // formation, so online members miss the Join op until the periodic
    // anti-entropy tick (60s) or a message-triggered roster pull. Re-announce
    // the full op-log a couple of times so they converge within seconds.
    {
        let st = state.clone();
        let gid = row.id;
        let topic = row.topic.clone();
        tokio::spawn(async move {
            for delay_ms in [1200u64, 3000] {
                tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                announce_group_op_log(&st, gid, &topic);
            }
        });
    }
    groups::get_group(&state.db, row.id).ok_or("join failed".into())
}

#[tauri::command]
pub fn get_groups(mgr: State<'_, Arc<AccountManager>>) -> Vec<groups::GroupRow> {
    let state = mgr.current();
    groups::get_groups(&state.db)
}

#[tauri::command]
pub fn get_group_members(mgr: State<'_, Arc<AccountManager>>, group_id: i64) -> Vec<groups::MemberRow> {
    let state = mgr.current();
    groups::get_members(&state.db, group_id)
}

#[tauri::command]
pub fn set_member_role(
    mgr: State<'_, Arc<AccountManager>>,
    group_id: i64,
    peer_id: String,
    role: String,
) -> Result<(), String> {
    let state = mgr.current();
    let own = user::get_profile(&state)?;
    let role = match role.as_str() {
        "admin" => groups::Role::Admin,
        "member" => groups::Role::Member,
        _ => return Err("role must be admin or member".into()),
    };
    let op = groups::set_member_role(&state.db, &state.identity, &own.peer_id, group_id, &peer_id, role)?;
    let topic = groups::get_group(&state.db, group_id).map(|g| g.topic).ok_or("group not found")?;
    broadcast_op(&state, group_id, &topic, &op);
    Ok(())
}

#[tauri::command]
pub fn transfer_ownership(mgr: State<'_, Arc<AccountManager>>, group_id: i64, peer_id: String) -> Result<(), String> {
    let state = mgr.current();
    let own = user::get_profile(&state)?;
    let op = groups::transfer_ownership(&state.db, &state.identity, &own.peer_id, group_id, &peer_id)?;
    let topic = groups::get_group(&state.db, group_id).map(|g| g.topic).ok_or("group not found")?;
    broadcast_op(&state, group_id, &topic, &op);
    Ok(())
}

#[tauri::command]
pub fn update_group_meta(
    mgr: State<'_, Arc<AccountManager>>,
    group_id: i64,
    name: Option<String>,
    announcement: Option<String>,
) -> Result<(), String> {
    let state = mgr.current();
    let own = user::get_profile(&state)?;
    let op = groups::update_meta(&state.db, &state.identity, &own.peer_id, group_id, name, announcement)?;
    let topic = groups::get_group(&state.db, group_id).map(|g| g.topic).ok_or("group not found")?;
    broadcast_op(&state, group_id, &topic, &op);
    Ok(())
}

#[tauri::command]
pub fn remove_member(mgr: State<'_, Arc<AccountManager>>, group_id: i64, peer_id: String) -> Result<(), String> {
    let state = mgr.current();
    let own = user::get_profile(&state)?;
    let op = groups::remove_member(&state.db, &state.identity, &own.peer_id, group_id, &peer_id)?;
    let topic = groups::get_group(&state.db, group_id).map(|g| g.topic).ok_or("group not found")?;
    broadcast_op(&state, group_id, &topic, &op);
    Ok(())
}

#[tauri::command]
pub fn set_history_policy(
    mgr: State<'_, Arc<AccountManager>>,
    group_id: i64,
    enabled: bool,
    limit: i64,
) -> Result<(), String> {
    let state = mgr.current();
    let own = user::get_profile(&state)?;
    let op = groups::set_history_policy(&state.db, &state.identity, &own.peer_id, group_id, enabled, limit)?;
    let topic = groups::get_group(&state.db, group_id).map(|g| g.topic).ok_or("group not found")?;
    broadcast_op(&state, group_id, &topic, &op);
    Ok(())
}

#[tauri::command]
pub fn disband_group(mgr: State<'_, Arc<AccountManager>>, group_id: i64) -> Result<(), String> {
    let state = mgr.current();
    let own = user::get_profile(&state)?;
    let topic = groups::get_group(&state.db, group_id).map(|g| g.topic).ok_or("group not found")?;
    let op = groups::disband_group(&state.db, &state.identity, &own.peer_id, group_id)?;
    broadcast_op(&state, group_id, &topic, &op);
    let _ = state.net_tx.send(NetCommand::Unsubscribe { topic });
    Ok(())
}

#[tauri::command]
pub fn leave_group(mgr: State<'_, Arc<AccountManager>>, group_id: i64) -> Result<(), String> {
    let state = mgr.current();
    let own = user::get_profile(&state)?;
    let (op, topic) = groups::leave_group(&state.db, &state.identity, &own.peer_id, group_id)?;
    if let Some(op) = op {
        broadcast_op(&state, group_id, &topic, &op);
    }
    let _ = state.net_tx.send(NetCommand::Unsubscribe { topic });
    Ok(())
}

#[tauri::command]
pub fn get_receipt_counts(mgr: State<'_, Arc<AccountManager>>, chat_id: String) -> Vec<(String, i64)> {
    let state = mgr.current();
    groups::receipt_counts(&state.db, &chat_id)
}

// ---------------------------------------------------------------------------
// Messaging
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn send_message(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    chat_id: String,
    chat_type: String,
    content: String,
    // `metadata.mentions`: @-mentioned Peer IDs and/or the "all" sentinel,
    // extracted by the UI from the composer. Optional for older callers.
    mentions: Option<Vec<String>>,
    // Local row id of the message being quoted (None = normal message).
    reply_to: Option<i64>,
) -> Result<messaging::MessageRow, String> {
    let state = mgr.current();
    let content = content.trim();
    if content.is_empty() {
        return Err("message is empty".into());
    }
    let mentions = mentions.unwrap_or_default();
    let reply = reply_to.and_then(|id| {
        messaging::get_message(&state.db, id).map(|m| messaging::make_reply_ref(&m))
    });
    if chat_type == "group" {
        // chat_id is the group's gossipsub topic (stable identifier)
        messaging::send_group_typed_full(&state, &app, &chat_id, "text", content, mentions, "", reply)
            .await
    } else {
        messaging::send_direct_typed_full(&state, &app, &chat_id, "text", content, mentions, "", reply)
            .await
    }
}

/// Edit one of our own text messages in place. Updates the local row, emits
/// `message-updated`, and sends a signed/encrypted edit control to the peer(s).
#[tauri::command]
pub async fn edit_message(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    message_id: i64,
    content: String,
) -> Result<messaging::MessageRow, String> {
    let state = mgr.current();
    messaging::edit_message(&state, &app, message_id, &content).await
}

/// Export one conversation's full text history into a zip (chat.txt + messages.json).
/// Pure local file writing — no network, no process launch.
#[tauri::command]
pub fn export_chat_zip(
    mgr: State<'_, Arc<AccountManager>>,
    chat_id: String,
    chat_name: String,
    dest_path: String,
) -> Result<String, String> {
    use std::io::Write;
    let state = mgr.current();
    let mut rows = messaging::get_messages(&state.db, &chat_id, 200_000, 0);
    rows.reverse();
    let mut txt = String::new();
    txt.push_str(&format!("# {}\n\n", chat_name.trim()));
    for m in &rows {
        let who = if m.sender_username.is_empty() {
            m.sender_peer_id.chars().take(8).collect::<String>()
        } else {
            m.sender_username.clone()
        };
        if m.is_recalled {
            txt.push_str(&format!("[{}] {} · {}\n\n", m.timestamp, who, "消息已撤回"));
            continue;
        }
        if let Some(r) = &m.reply_to {
            txt.push_str(&format!("  > 回复 {}：{}\n", r.sender, r.content.replace('\n', " ")));
        }
        let body = match m.content_type.as_str() {
            "text" => m.content.clone(),
            "image" => format!("[图片] {}", m.file_name.clone().unwrap_or_default()),
            "file" => format!("[文件] {}", m.file_name.clone().unwrap_or_default()),
            "card" => {
                let card = serde_json::from_str::<serde_json::Value>(&m.content).ok();
                card.and_then(|v| {
                    v.pointer("/card/rows")
                        .and_then(|r| r.as_array())
                        .and_then(|rows| rows.iter().find_map(|r| r.get("text").and_then(|t| t.as_str()).map(|s| s.to_string())))
                        .or_else(|| v.pointer("/card/title").and_then(|t| t.as_str()).map(|s| s.to_string()))
                })
                .unwrap_or_else(|| m.content.clone())
            }
            other if other.starts_with("plugin:") => m.content.clone(),
            _ => m.content.clone(),
        };
        txt.push_str(&format!(
            "[{}] {}：{}{}\n\n",
            m.timestamp,
            who,
            body,
            if m.is_edited { "（已编辑）" } else { "" }
        ));
    }
    let json = serde_json::to_string_pretty(&rows).map_err(|e| e.to_string())?;
    let dest = if dest_path.to_ascii_lowercase().ends_with(".zip") {
        std::path::PathBuf::from(dest_path)
    } else {
        std::path::PathBuf::from(format!("{dest_path}.zip"))
    };
    let file = std::fs::File::create(&dest).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("chat.txt", opts).map_err(|e| e.to_string())?;
    zip.write_all(txt.as_bytes()).map_err(|e| e.to_string())?;
    zip.start_file("messages.json", opts).map_err(|e| e.to_string())?;
    zip.write_all(json.as_bytes()).map_err(|e| e.to_string())?;
    zip.finish().map_err(|e| e.to_string())?;
    Ok(dest.display().to_string())
}

/// Send an image pasted from the clipboard: decode base64 → temp file → file
/// transfer (so it still bubbles/previews like a normal image message).
#[tauri::command]
pub async fn send_pasted_image(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    chat_id: String,
    chat_type: String,
    data_base64: String,
    ext: String,
) -> Result<files::TransferInfo, String> {
    let state = mgr.current();
    let ext = ext.to_ascii_lowercase();
    if !matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
        return Err("unsupported_image_type".into());
    }
    let cleaned = data_base64
        .rsplit_once(',')
        .map(|(_, b)| b)
        .unwrap_or(&data_base64);
    let bytes = B64.decode(cleaned.trim()).map_err(|_| "invalid_image".to_string())?;
    if bytes.is_empty() || bytes.len() > 25 * 1024 * 1024 {
        return Err("image_too_large".into());
    }
    let dir = state.data_dir.join("pasted");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("pasted-{}.{}", &uuid::Uuid::new_v4().to_string()[..8], ext));
    std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
    let path_str = path.display().to_string();
    if chat_type == "group" {
        files::send_group_file(&state, &app, &chat_id, &path_str).await
    } else {
        files::send_file(&state, &app, &chat_id, &path_str).await
    }
}

/// Forward one message into another conversation.
///
/// The copy is sent as a native card, so it renders as a small titled block on
/// every client — including builds that predate forwarding. Only plain text can
/// be forwarded: an image or file row points at a transfer that belongs to the
/// original conversation, and re-pointing it would hand the recipient a dead
/// handle. Recalled messages are refused for the obvious reason.
#[tauri::command]
pub async fn forward_message(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    message_id: i64,
    chat_id: String,
    chat_type: String,
) -> Result<messaging::MessageRow, String> {
    let state = mgr.current();
    let src = messaging::get_message(&state.db, message_id).ok_or("message_not_found")?;
    if src.is_recalled {
        return Err("forward_recalled".into());
    }
    if src.content_type != "text" {
        return Err("forward_text_only".into());
    }
    let card = messaging::forward_card(&src.sender_username, &src.content);
    if chat_type == "group" {
        messaging::send_group_typed(&state, &app, &chat_id, "card", &card, Vec::new()).await
    } else {
        messaging::send_direct_typed(&state, &app, &chat_id, "card", &card, Vec::new()).await
    }
}

#[tauri::command]
pub fn get_messages(
    mgr: State<'_, Arc<AccountManager>>,
    chat_id: String,
    limit: i64,
    offset: i64,
) -> Vec<messaging::MessageRow> {
    let state = mgr.current();
    messaging::get_messages(&state.db, &chat_id, limit.clamp(1, 200), offset.max(0))
}

/// Retry an outgoing message that is still pending/failed. Direct text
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

/// Batch-fold/unfold messages. Pure UI-hiding bookkeeping: rows are never
/// deleted, history still returns them (with `is_folded`) so the frontend can
/// collapse consecutive runs behind a placeholder bar.
#[tauri::command]
pub fn toggle_fold_messages(
    mgr: State<'_, Arc<AccountManager>>,
    message_ids: Vec<i64>,
    is_folded: bool,
) -> Result<usize, String> {
    let state = mgr.current();
    Ok(messaging::toggle_fold_messages(&state.db, &message_ids, is_folded))
}

/// Recall one of our own messages (within the 2-minute window). The backend
/// re-validates author and send time from the database — the frontend's menu
/// gating is convenience only. Direct messages still queued for delivery are
/// pulled from the queue instead of sending a Recall.
#[tauri::command]
pub async fn recall_message(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    message_id: i64,
) -> Result<(), String> {
    let state = mgr.current();
    messaging::recall_message(&state, &app, message_id).await
}

/// Fullscreen image preview: read the local file behind an image message and
/// return it as a `data:` URL (the backend does the read — the webview's file
/// scope is never widened). Only `image` messages with a local file qualify;
/// the caller falls back to the bubble thumbnail on any error.
#[tauri::command]
pub fn read_image_data(
    mgr: State<'_, Arc<AccountManager>>,
    message_id: i64,
) -> Result<String, String> {
    let state = mgr.current();
    messaging::read_image_data(&state.db, message_id)
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn send_file(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    peer_id: String,
    file_path: String,
) -> Result<files::TransferInfo, String> {
    let state = mgr.current();
    files::send_file(&state, &app, &peer_id, &file_path).await
}

/// Send a file/image into a group chat (chat_id is the group's topic).
#[tauri::command]
pub async fn send_group_file(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    chat_id: String,
    file_path: String,
) -> Result<files::TransferInfo, String> {
    let state = mgr.current();
    files::send_group_file(&state, &app, &chat_id, &file_path).await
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
    files::abort_file_transfer(&state, &app, &transfer_id)
}

/// Accept a pending incoming file offer and begin downloading it to the
/// user-chosen destination path. Notifies the sender so it starts sending.
#[tauri::command]
pub async fn accept_file_transfer(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    transfer_id: String,
    dest_path: String,
) -> Result<(), String> {
    let state = mgr.current();
    let pending = files::pending_transfer(&state.db, &transfer_id)
        .ok_or_else(|| "transfer not found".to_string())?;
    if pending.status != "pending" {
        return Err(format!("transfer is no longer pending ({})", pending.status));
    }
    let peer_id = pending.peer_id.clone();

    let dest = Path::new(&dest_path);
    if !files::begin_receive_to(&state, &app, peer_id.clone(), transfer_id.clone(), dest) {
        return Err("failed to prepare destination file".to_string());
    }

    // Mark local (incoming) as accepted.
    files::update_transfer_status(&state.db, &transfer_id, "accepted");
    events::emit_event(&app, events::FILE_STATUS, &events::FileStatusEvent {
        message_id: 0,
        transfer_id: transfer_id.clone(),
        status: "accepted".into(),
        path: Some(dest_path),
        label: None,
    });

    // Tell the sender to proceed.
    files::send_decision(&state, &peer_id, &transfer_id, true).await?;
    Ok(())
}

/// Decline a pending incoming file offer; the sender aborts the transfer.
#[tauri::command]
pub async fn decline_file_transfer(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    transfer_id: String,
) -> Result<(), String> {
    let state = mgr.current();
    let pending = files::pending_transfer(&state.db, &transfer_id)
        .ok_or_else(|| "transfer not found".to_string())?;
    if pending.status != "pending" {
        return Err(format!("transfer is no longer pending ({})", pending.status));
    }
    let peer_id = pending.peer_id.clone();

    files::update_transfer_status(&state.db, &transfer_id, "declined");
    events::emit_event(&app, events::FILE_STATUS, &events::FileStatusEvent {
        message_id: 0,
        transfer_id: transfer_id.clone(),
        status: "declined".into(),
        path: None,
        label: None,
    });

    files::send_decision(&state, &peer_id, &transfer_id, false).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Safety code & settings
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn get_safety_code(mgr: State<'_, Arc<AccountManager>>, peer_id: String) -> Result<String, String> {
    let state = mgr.current();
    let their_key: Vec<u8> = state
        .db
        .query_row(
            "SELECT public_key FROM friends WHERE peer_id = ?1",
            &[&peer_id],
            |r| r.get(0),
        )
        .map_err(|_| "friend not found".to_string())?;
    if their_key.len() != 32 {
        return Err("no key on record".into());
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&their_key);
    Ok(crate::crypto::Identity::derive_safety_code(
        &state.identity.public_key_bytes(),
        &key,
    ))
}

#[tauri::command]
pub fn get_setting_cmd(mgr: State<'_, Arc<AccountManager>>, key: String) -> Option<String> {
    let state = mgr.current();
    user::get_setting(&state.db, &key)
}

/// Developer mode: per-account, per-machine only. Stored in the active
/// profile's settings table — never synced, never part of an export package.
/// It is a debuggable stance, not a key: the worst it can do is turn the
/// `ask` state of doors in `permissions::DEV_EDITABLE` into a local allow.
#[tauri::command]
pub fn get_dev_mode(mgr: State<'_, Arc<AccountManager>>) -> bool {
    let state = mgr.current();
    user::is_dev_mode(&state.db)
}

#[tauri::command]
pub fn set_dev_mode(mgr: State<'_, Arc<AccountManager>>, on: bool) -> Result<bool, String> {
    let state = mgr.current();
    user::set_dev_mode(&state.db, on);
    // Services a package sees are computed from grants; rebuild the list so
    // the override (or its removal) takes effect without a restart.
    crate::ext::runtime::refresh(&state.db, &crate::ext::extensions_root());
    Ok(user::is_dev_mode(&state.db))
}

/// Dev-mode telemetry for one message: transport, size, latency and
/// encryption recorded while the message flowed through the wire pipeline.
/// In-memory cache only (FIFO, 1000 entries) — nothing older than the
/// current app run, and nothing persisted.
#[tauri::command]
pub fn get_message_telemetry(
    mgr: State<'_, Arc<AccountManager>>,
    msg_id: String,
) -> Option<crate::telemetry::MessageTelemetry> {
    let state = mgr.current();
    state.telemetry.get(&msg_id)
}

/// Returns and clears the one-shot relay fallback notice (if any) so the GUI
/// shows it exactly once per run.
#[tauri::command]
pub fn get_relay_fallback_notice(
    mgr: State<'_, Arc<AccountManager>>,
) -> Option<crate::network::RelayFallbackNotice> {
    let state = mgr.current();
    state
        .relay_fallback_notice
        .lock()
        .ok()
        .and_then(|mut slot| slot.take())
}

/// Current real network status (P2-2): "connecting" | "online" | "offline".
/// The network loop's watcher keeps this fresh and also pushes the same
/// value as the `net-status` event — this command is the startup catch-up
/// for events that fired before the frontend registered its listener.
#[tauri::command]
pub fn get_net_status(mgr: State<'_, Arc<AccountManager>>) -> String {
    let state = mgr.current();
    state
        .net_status
        .lock()
        .map(|s| s.clone())
        .unwrap_or_else(|_| "connecting".to_string())
}

#[tauri::command]
pub fn set_setting_cmd(
    mgr: State<'_, Arc<AccountManager>>,
    key: String,
    value: String,
) -> Result<(), String> {
    let state = mgr.current();
    user::set_setting(&state.db, &key, &value);
    Ok(())
}

// ---------------------------------------------------------------------------
// Backup & restore
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct RestoreOutcome {
    /// "confirm" -> the target already has data and overwrite was false;
    /// "ready"  -> a staggered swap is armed and a restart will finish it.
    pub status: String,
}

#[tauri::command]
pub fn export_backup(
    mgr: State<'_, Arc<AccountManager>>,
    dest_path: String,
    password: String,
    include_env: Option<bool>,
    ui_prefs_json: Option<String>,
) -> Result<(), String> {
    let state = mgr.current();
    // The backup is encrypted with the account password; verify the caller
    // actually knows it before writing anything.
    if !user::password_matches(&state, &password) {
        return Err("wrong password".into());
    }
    let dest = crate::backup::ensure_extension(&dest_path);
    // Card 1: an optional `.ccconfig` member rides inside the container. It is
    // built in memory from the same DB snapshot the zip is taken from, and
    // carries the frontend's ui_prefs (an absent object is a valid package).
    let env_package = if include_env.unwrap_or(false) {
        let prefs = ui_prefs_json.as_deref().unwrap_or("{}");
        Some(crate::config_portability::build_env_package(&state.db, prefs)?)
    } else {
        None
    };
    let payload = crate::backup::create_backup_with_env(&state.data_dir, env_package.as_deref())?;
    let account_id = state.account_id.clone();
    let blob = crate::backup::encrypt_payload(&password, &payload, &account_id)?;
    std::fs::write(&dest, blob).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn pending_restore_env() -> Option<String> {
    crate::backup::pending_restore_env().map(|p| p.display().to_string())
}

#[tauri::command]
pub fn restore_backup(
    path: String,
    password: String,
    overwrite: bool,
) -> Result<RestoreOutcome, String> {
    let status = crate::backup::restore_backup(Path::new(&path), &password, overwrite)?;
    Ok(RestoreOutcome { status })
}

#[tauri::command]
pub fn cancel_restore() {
    crate::backup::cancel_restore();
}

#[tauri::command]
pub fn finish_restore(app: tauri::AppHandle) {
    // The staged swap is applied on the next startup (before the database is
    // reopened), so restart the application to complete the restore.
    app.restart();
}

// ---------------------------------------------------------------------------
// Local automatic snapshots (unencrypted, this machine only)
// ---------------------------------------------------------------------------

/// Where automatic local snapshots live: <data-root>/auto-backups/<account>/.
fn local_backup_dir(state: &AppState) -> std::path::PathBuf {
    crate::data_dir_root().join("auto-backups").join(&state.account_id)
}

fn prune_local_backups(dir: &Path, keep: usize) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<std::path::PathBuf> = read
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("snapshot-") && n.ends_with(".zip"))
                .unwrap_or(false)
        })
        .collect();
    files.sort();
    while files.len() > keep {
        let old = files.remove(0);
        let _ = std::fs::remove_file(old);
    }
}

#[tauri::command]
pub fn backup_local_now(mgr: State<'_, Arc<AccountManager>>) -> Result<String, String> {
    let state = mgr.current();
    let dir = local_backup_dir(&state);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let bytes = crate::backup::create_backup_bytes(&state.data_dir)?;
    let name = format!("snapshot-{}.zip", chrono::Utc::now().format("%Y%m%d-%H%M%S"));
    let dest = dir.join(name);
    std::fs::write(&dest, bytes).map_err(|e| e.to_string())?;
    prune_local_backups(&dir, 5);
    Ok(dest.display().to_string())
}

/// Called after login: if the user enabled local auto-backup and the newest
/// snapshot is older than 24 h (or none exists), take one. Returns Some(path)
/// when a snapshot was written.
#[tauri::command]
pub fn auto_backup_if_due(mgr: State<'_, Arc<AccountManager>>) -> Result<Option<String>, String> {
    let state = mgr.current();
    if crate::user::get_setting(&state.db, "auto_backup_local").as_deref() != Some("1") {
        return Ok(None);
    }
    let dir = local_backup_dir(&state);
    let fresh = std::fs::read_dir(&dir)
        .ok()
        .and_then(|rd| {
            rd.flatten()
                .filter_map(|e| e.metadata().ok().and_then(|m| m.modified().ok()))
                .max()
        })
        .map(|t| t.elapsed().map(|d| d.as_secs() < 24 * 3600).unwrap_or(false))
        .unwrap_or(false);
    if fresh {
        return Ok(None);
    }
    backup_local_now(mgr).map(Some)
}

// ---------------------------------------------------------------------------
// Update check (Gitee releases)
// ---------------------------------------------------------------------------

#[derive(Serialize)]
pub struct UpdateInfo {
    pub current: String,
    pub latest: String,
    pub url: String,
    pub notes: String,
    pub has_update: bool,
}

fn strip_v(s: &str) -> &str {
    s.trim().trim_start_matches(['v', 'V'])
}

#[tauri::command]
pub async fn check_update() -> Result<UpdateInfo, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let current = env!("CARGO_PKG_VERSION").to_string();
        let client = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(8))
            .user_agent("C-Chat-Updater")
            .build()
            .map_err(|e| e.to_string())?;
        let resp = client
            .get("https://gitee.com/api/v5/repos/C-Space-AI-Project-Lab/c-chat/releases/latest")
            .send()
            .map_err(|e| format!("network: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("http {}", resp.status().as_u16()));
        }
        let body = resp.text().map_err(|e| e.to_string())?;
        let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        let tag = v
            .get("tag_name")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        if tag.is_empty() {
            return Err("no_release".into());
        }
        let latest = strip_v(&tag).to_string();
        let has_update = match (
            semver::Version::parse(strip_v(&current)),
            semver::Version::parse(strip_v(&latest)),
        ) {
            (Ok(c), Ok(l)) => l > c,
            _ => false,
        };
        Ok(UpdateInfo {
            current,
            latest,
            url: v
                .get("html_url")
                .and_then(|x| x.as_str())
                .unwrap_or("https://gitee.com/C-Space-AI-Project-Lab/c-chat/releases")
                .to_string(),
            notes: v
                .get("body")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            has_update,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Mirror the total unread count into the tray tooltip (desktop only; mobile
/// tray is a no-op).
#[tauri::command]
pub fn set_tray_unread(app: tauri::AppHandle, count: u32) {
    crate::tray::set_unread(&app, count);
}

// ---------------------------------------------------------------------------
// Local assistant (卡 A / 卡 B)
// ---------------------------------------------------------------------------

/// 把助手拉进群。名字里的 assistant 是主语：这条 Join op 用助手自己的密钥签，
/// 不是用户代签——名单校验签名的 issuer，代签就是伪造。
#[tauri::command]
pub fn assistant_join_group(
    mgr: State<'_, Arc<AccountManager>>,
    group_id: i64,
) -> Result<(), String> {
    let state = mgr.current();
    crate::assistant::join_group(&state, group_id)
}

/// 代发白名单：现在允许助手替用户发消息给谁。
///
/// 空数组是正常状态（谁都不许），不是"还没加载"——前端不要把它当成 falsy
/// 就渲染成"全部"。
#[tauri::command]
pub fn get_assistant_recipients(mgr: State<'_, Arc<AccountManager>>) -> Vec<String> {
    let state = mgr.current();
    crate::assistant::recipients(&state.db)
}

/// 整表替换白名单。返回值是清洗后的结果（去重、去掉助手自己），
/// 前端应当用它覆盖本地状态，而不是假设自己提交的就原样存下了。
#[tauri::command]
pub fn set_assistant_recipients(
    mgr: State<'_, Arc<AccountManager>>,
    peers: Vec<String>,
) -> Result<Vec<String>, String> {
    let state = mgr.current();
    crate::assistant::set_recipients(&state.db, &peers)?;
    Ok(crate::assistant::recipients(&state.db))
}

/// 卡 J：助手会话右侧面板的「工具」表。
///
/// 每一条都带 `blocked` + `reason`：前端不推断为什么不可用，只照着说。列表里
/// 出现不等于模型看得见——只有 `checked` 且 `blocked` 为空的那几条才会进请求。
#[tauri::command]
pub fn get_agent_tools(
    mgr: State<'_, Arc<AccountManager>>,
) -> Vec<crate::assistant::tools::AgentToolInfo> {
    let state = mgr.current();
    crate::assistant::tools::inventory(&state.db)
}

/// 整表替换勾选。返回清洗后的结果：不存在的、不可用的、重复的 id 都被丢掉，
/// 前端应当用它覆盖本地状态，而不是假设自己提交的就原样存下了。
#[tauri::command]
pub fn set_agent_tools(
    mgr: State<'_, Arc<AccountManager>>,
    ids: Vec<String>,
) -> Vec<crate::assistant::tools::AgentToolInfo> {
    let state = mgr.current();
    crate::assistant::tools::select(&state.db, &ids)
}

/// 最近的代发审计行，新的在前。给设置页的"最近代发"用，也是出问题时的唯一
/// 事实来源——聊天里的 `via` 只说明"是谁起草的"，这里才有"什么时候、给谁"。
#[tauri::command]
pub fn get_assistant_actions(
    mgr: State<'_, Arc<AccountManager>>,
    limit: Option<i64>,
) -> Vec<crate::assistant::ActionRow> {
    let state = mgr.current();
    crate::assistant::recent_actions(&state.db, limit.unwrap_or(20).clamp(1, 100))
}

/// 全部定时任务（含「待处理」的），前端据此决定要不要弹窗。
#[tauri::command]
pub fn get_assistant_tasks(mgr: State<'_, Arc<AccountManager>>) -> Vec<crate::assistant::tasks::Task> {
    let state = mgr.current();
    crate::assistant::tasks::list(&state.db)
}

#[tauri::command]
pub fn create_assistant_task(
    mgr: State<'_, Arc<AccountManager>>,
    title: String,
    chat_id: String,
    chat_type: String,
    prompt: String,
    schedule: String,
) -> Result<crate::assistant::tasks::Task, String> {
    let state = mgr.current();
    crate::assistant::tasks::create(
        &state.db,
        &title,
        &chat_id,
        &chat_type,
        &prompt,
        &schedule,
        chrono::Local::now(),
    )
}

/// 用户对待处理任务的动作：run / skip / pause / resume / delete。
#[tauri::command]
pub fn assistant_task_action(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
    task_id: String,
    action: String,
) -> Result<(), String> {
    let act = crate::assistant::tasks::Action::parse(&action)?;
    let state = mgr.current();
    tauri::async_runtime::spawn(async move {
        if let Err(e) = crate::assistant::tasks::act(&state, &app, &task_id, act).await {
            tracing::warn!(task = %task_id, error = %e, "assistant task action failed");
        }
    });
    Ok(())
}

/// 「全部跳过」——弹窗上必须有这一个，否则欠三个任务就要点三次。
#[tauri::command]
pub fn assistant_skip_all_tasks(
    mgr: State<'_, Arc<AccountManager>>,
    app: tauri::AppHandle,
) -> Result<(), String> {
    let state = mgr.current();
    tauri::async_runtime::spawn(async move {
        crate::assistant::tasks::skip_all_pending(&state, &app).await;
    });
    Ok(())
}

/// 助手模型配置的"可公开部分"：地址、模型名、有没有 key。key 本身永不回传。
#[tauri::command]
pub fn get_assistant_config(
    mgr: State<'_, Arc<AccountManager>>,
) -> crate::assistant::llm::Config {
    let state = mgr.current();
    crate::assistant::llm::config(&state.db, &state.data_dir)
}

/// 保存配置。`api_key` 传 None = 只改地址/模型，保留已有 key；传空串 = 清掉。
#[tauri::command]
pub fn set_assistant_config(
    mgr: State<'_, Arc<AccountManager>>,
    base_url: String,
    model: String,
    api_key: Option<String>,
) -> Result<(), String> {
    let state = mgr.current();
    crate::assistant::llm::set_config(
        &state.db,
        &state.data_dir,
        &state.identity,
        &base_url,
        &model,
        api_key.as_deref(),
    )
}

/// 设置页按钮：真的发一次请求。阻塞调用挪到后台线程，UI 靠 await 等结果。
#[tauri::command]
pub async fn test_assistant_connection(
    mgr: State<'_, Arc<AccountManager>>,
) -> Result<String, String> {
    let state = mgr.current();
    tauri::async_runtime::spawn_blocking(move || crate::assistant::ping(&state))
        .await
        .map_err(|e| format!("测试请求被打断：{e}"))?
}

#[tauri::command]
pub fn clear_assistant_key(mgr: State<'_, Arc<AccountManager>>) {
    let state = mgr.current();
    crate::assistant::llm::clear_key(&state.data_dir);
}

/// 卡 F：关窗后是否驻留托盘。写库 + 把托盘菜单的勾同步过来 —— 设置页和
/// 菜单是两个入口，改的必须是同一件事，看到的也必须是同一个答案。
#[tauri::command]
pub fn set_close_to_tray(
    app: tauri::AppHandle,
    mgr: State<'_, Arc<AccountManager>>,
    on: bool,
) {
    let state = mgr.current();
    crate::tray::set_enabled(&state.db, on);
    crate::tray::sync_menu(&app, on);
}

/// 宿主自己的"复制"：设置页的 peer id、群里的邀请码、消息正文。
///
/// 和插件那条 clipboard:write 不是一回事——没有包、没有权限门、没有 60 秒
/// 收回。存在的理由只有一个：WebView 的 `navigator.clipboard` 会静默失败，
/// 静默失败的复制等于没复制，用户下一步就会粘出上一次的内容。
#[tauri::command]
pub fn copy_text(text: String) -> Result<usize, String> {
    let mut board = crate::ext::clipboard::System;
    crate::ext::clipboard::write_host(&mut board, &text)
}

/// 宿主自己界面上的"粘贴"：把用户按 Ctrl+V 时剪贴板里**此刻**的文字交回来。
///
/// WebView 的粘贴有时会交出一份旧快照（我们复现不了，但用户能看见），所以
/// 设置页那几个输入框改成自己读。这是用户按下粘贴键的当场授权，不需要票据。
#[tauri::command]
pub fn read_clipboard() -> Result<String, String> {
    let mut board = crate::ext::clipboard::System;
    crate::ext::clipboard::read_host(&mut board)
}
