// Groups module v2 — role-based, cryptographically enforced permissions.
//
// Authority model:
// - The member roster is the single source of truth. Every role/metadata
//   change is a signed, immutable RosterOp flooded on the group topic.
// - Signatures are verified against the ed25519 key embedded in the
//   issuer's PeerId, so no key distribution is needed.
// - Each member applies ops locally with permission checks against its
//   current roster state; gossipsub flooding of the same op set guarantees
//   eventual consistency.
// - Invite codes are short-lived join vouchers; the group secret (and thus
//   the encryption keys) is handed to newcomers over a unicast handshake.

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tracing::{debug, info, warn};

use crate::crypto;
use crate::db::Database;
use crate::network::{GroupFileMeta, GroupPayload};

// ---------------------------------------------------------------------------
// Roles & rows
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Owner,
    Admin,
    Member,
}

impl Role {
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Admin => "admin",
            Role::Member => "member",
        }
    }

    pub fn parse(s: &str) -> Role {
        match s {
            "owner" => Role::Owner,
            "admin" => Role::Admin,
            _ => Role::Member,
        }
    }

    pub fn at_least_admin(&self) -> bool {
        matches!(self, Role::Owner | Role::Admin)
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct GroupRow {
    pub id: i64,
    pub name: String,
    pub announcement: String,
    pub topic: String,
    pub my_role: Role,
    pub member_count: i64,
    pub history_sync_enabled: bool,
    pub history_sync_limit: i64,
    pub disbanded: bool,
    pub roster_version: i64,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct MemberRow {
    pub peer_id: String,
    pub username: String,
    pub role: Role,
    pub joined_at: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct InviteCodeRow {
    pub code: String,
    pub created_by: String,
    pub issued_at: String,
    pub expires_at: String,
    pub max_uses: i64,
    pub used: i64,
    pub revoked: bool,
    pub active: bool,
}

const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

// ---------------------------------------------------------------------------
// Keys & topics
// ---------------------------------------------------------------------------

/// Derive the message key and the admin-op key from the group secret.
pub fn derive_keys(secret: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let mut h = Sha256::new();
    h.update(b"cchat-g2-msg-key-v1");
    h.update(secret);
    let msg_key = h.finalize().into();
    let mut h = Sha256::new();
    h.update(b"cchat-g2-op-key-v1");
    h.update(secret);
    let op_key = h.finalize().into();
    (msg_key, op_key)
}

pub fn topic_from_secret(secret: &[u8; 32]) -> String {
    let digest = Sha256::digest(secret);
    format!("cchat-g2-{}", hex::encode(&digest[..16]))
}

pub fn join_topic(code: &str) -> String {
    format!("cchat-g2-join-{code}")
}

fn random_secret() -> [u8; 32] {
    let mut s = [0u8; 32];
    rand::thread_rng().fill(&mut s);
    s
}

fn random_code(db: &Database) -> String {
    let mut rng = rand::thread_rng();
    loop {
        let code: String = (0..6)
            .map(|_| CODE_ALPHABET[rng.gen_range(0..CODE_ALPHABET.len())] as char)
            .collect();
        let taken = db
            .exists("SELECT COUNT(*) FROM invite_codes WHERE code = ?1", &[&code])
            .unwrap_or(true);
        if !taken {
            return code;
        }
    }
}

// ---------------------------------------------------------------------------
// Roster operations (signed, immutable, floodable)
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum OpKind {
    Join { username: String, founder: bool },
    SetRole { target: String, role: Role },
    RemoveMember { target: String },
    TransferOwner { target: String },
    UpdateMeta { name: Option<String>, announcement: Option<String> },
    IssueCode { code: String, expires_at: String, max_uses: i64 },
    RevokeCode { code: String },
    SetHistoryPolicy { enabled: bool, limit: i64 },
    Disband {},
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RosterOp {
    pub group_topic: String,
    /// Issuer-local sequence number (informational; authority comes from the
    /// signature + roster state at apply time).
    pub version: u64,
    pub kind: OpKind,
    pub issuer: String,
    pub signature: String,
}

const OP_DOMAIN: &[u8] = b"cchat-g2-op-v1\x00";

/// Canonical bytes covered by the signature. Field order is fixed by the
/// struct declaration, making serde_json output deterministic.
fn op_signing_bytes(group_topic: &str, version: u64, kind: &OpKind) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(OP_DOMAIN);
    v.extend_from_slice(group_topic.as_bytes());
    v.push(0);
    v.extend_from_slice(&version.to_be_bytes());
    v.push(0);
    if let Ok(json) = serde_json::to_vec(kind) {
        v.extend_from_slice(&json);
    }
    v
}

pub fn sign_op(
    identity: &crypto::Identity,
    issuer_peer_id: &str,
    group_topic: &str,
    version: u64,
    kind: OpKind,
) -> RosterOp {
    let msg = op_signing_bytes(group_topic, version, &kind);
    let signature = B64.encode(identity.sign(&msg));
    RosterOp {
        group_topic: group_topic.to_string(),
        version,
        kind,
        issuer: issuer_peer_id.to_string(),
        signature,
    }
}

pub fn op_id(op: &RosterOp) -> String {
    let sig = B64.decode(op.signature.as_bytes()).unwrap_or_default();
    hex::encode(Sha256::digest(&sig))
}

/// Verify the op signature. The public key is extracted from the issuer's
/// peer id (both Iroh hex node ids and legacy libp2p base58btc peer ids embed
/// the same ed25519 key), never from self-reported fields.
pub fn verify_op(op: &RosterOp) -> bool {
    let Some(pubkey) = crate::network::ed25519_pubkey_from_peer_str(&op.issuer) else {
        return false;
    };
    let sig = B64.decode(op.signature.as_bytes()).unwrap_or_default();
    let msg = op_signing_bytes(&op.group_topic, op.version, &op.kind);
    crypto::verify_signature(&pubkey, &msg, &sig)
}

// ---------------------------------------------------------------------------
// Local roster state helpers
// ---------------------------------------------------------------------------

pub fn group_id_by_topic(db: &Database, topic: &str) -> Option<i64> {
    db.query_row("SELECT id FROM groups WHERE topic = ?1", &[&topic], |r| r.get(0))
        .ok()
}

pub fn get_group(db: &Database, id: i64) -> Option<GroupRow> {
    get_groups(db).into_iter().find(|g| g.id == id)
}

pub fn group_secret(db: &Database, group_id: i64) -> Option<Vec<u8>> {
    db.query_row("SELECT secret FROM groups WHERE id = ?1", &[&group_id], |r| {
        r.get::<_, Vec<u8>>(0)
    })
    .ok()
}

pub fn role_of(db: &Database, group_id: i64, peer_id: &str) -> Option<Role> {
    db.query_row(
        "SELECT role FROM group_members WHERE group_id = ?1 AND peer_id = ?2",
        &[&group_id, &peer_id],
        |r| r.get::<_, String>(0),
    )
    .ok()
    .map(|s| Role::parse(&s))
}

fn roster_empty(db: &Database, group_id: i64) -> bool {
    !db.exists(
        "SELECT COUNT(*) FROM group_members WHERE group_id = ?1",
        &[&group_id],
    )
    .unwrap_or(true)
}

fn next_op_order(db: &Database, group_id: i64) -> i64 {
    db.query_row(
        "SELECT COALESCE(MAX(applied_order), 0) + 1 FROM group_ops WHERE group_id = ?1",
        &[&group_id],
        |r| r.get(0),
    )
    .unwrap_or(1)
}

fn record_op(db: &Database, group_id: i64, op: &RosterOp) {
    let payload = serde_json::to_string(op).unwrap_or_default();
    let _ = db.execute(
        "INSERT OR IGNORE INTO group_ops (op_id, group_id, applied_order, payload)
         VALUES (?1, ?2, ?3, ?4)",
        &[&op_id(op), &group_id, &next_op_order(db, group_id), &payload],
    );
    let _ = db.execute(
        "UPDATE groups SET roster_version = roster_version + 1 WHERE id = ?1",
        &[&group_id],
    );
}

fn update_member_role_row(db: &Database, group_id: i64, peer_id: &str, role: Role) {
    let _ = db.execute(
        "UPDATE group_members SET role = ?3 WHERE group_id = ?1 AND peer_id = ?2",
        &[&group_id, &peer_id, &role.as_str()],
    );
}

fn upsert_member(db: &Database, group_id: i64, peer_id: &str, username: &str, role: Role) {
    let _ = db.execute(
        "INSERT INTO group_members (group_id, peer_id, username, role) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(group_id, peer_id) DO UPDATE SET username = excluded.username",
        &[&group_id, &peer_id, &username, &role.as_str()],
    );
}

fn remove_member_row(db: &Database, group_id: i64, peer_id: &str) {
    let _ = db.execute(
        "DELETE FROM group_members WHERE group_id = ?1 AND peer_id = ?2",
        &[&group_id, &peer_id],
    );
}

// ---------------------------------------------------------------------------
// Op application engine (permission checks + state mutation)
// ---------------------------------------------------------------------------

/// What the UI should refresh after an op was applied.
#[derive(PartialEq, Clone, Copy, Debug)]
pub enum ApplyEffect {
    None,
    Roster,
    Meta,
    Codes,
    Disbanded,
    /// We were removed: the caller must tear the group down locally.
    RemovedSelf,
}

/// Validate and apply one signed op against the local roster state.
/// Returns the effect for event emission, or an error explaining rejection.
pub fn apply_op(db: &Database, op: &RosterOp, own_peer_id: &str) -> Result<ApplyEffect, String> {
    let Some(group_id) = group_id_by_topic(db, &op.group_topic) else {
        return Err("unknown group topic".into());
    };
    let id = op_id(op);
    if db
        .exists("SELECT COUNT(*) FROM group_ops WHERE op_id = ?1", &[&id])
        .unwrap_or(false)
    {
        return Ok(ApplyEffect::None); // replay: already applied
    }
    if !verify_op(op) {
        warn!(issuer = %op.issuer, "Rejected op with invalid signature");
        return Err("invalid signature".into());
    }
    let issuer_role = role_of(db, group_id, &op.issuer);

    let effect = match &op.kind {
        OpKind::Join { username, founder } => {
            if role_of(db, group_id, &op.issuer).is_some() {
                return Err("already a member".into());
            }
            let role = if *founder && roster_empty(db, group_id) {
                Role::Owner
            } else {
                Role::Member
            };
            upsert_member(db, group_id, &op.issuer, username, role);
            if role == Role::Owner {
                let _ = db.execute(
                    "UPDATE groups SET owner_peer_id = ?2 WHERE id = ?1",
                    &[&group_id, &op.issuer],
                );
            }
            ApplyEffect::Roster
        }
        OpKind::SetRole { target, role } => {
            check_admin(issuer_role)?;
            let target_role = role_of(db, group_id, target).ok_or("target not a member")?;
            if target_role == Role::Owner || *role == Role::Owner {
                return Err("owner role only changes via transfer".into());
            }
            update_member_role_row(db, group_id, target, *role);
            ApplyEffect::Roster
        }
        OpKind::RemoveMember { target } => {
            let target_role = role_of(db, group_id, target).ok_or("target not a member")?;
            if target_role == Role::Owner {
                return Err("cannot remove the owner".into());
            }
            match issuer_role {
                Some(Role::Owner) => {}
                Some(Role::Admin) if target_role == Role::Member => {}
                _ => return Err("no permission to remove this member".into()),
            }
            remove_member_row(db, group_id, target);
            if target == own_peer_id {
                ApplyEffect::RemovedSelf
            } else {
                ApplyEffect::Roster
            }
        }
        OpKind::TransferOwner { target } => {
            check_owner(issuer_role)?;
            if role_of(db, group_id, target).is_none() {
                return Err("target not a member".into());
            }
            update_member_role_row(db, group_id, &op.issuer, Role::Member);
            update_member_role_row(db, group_id, target, Role::Owner);
            let _ = db.execute(
                "UPDATE groups SET owner_peer_id = ?2 WHERE id = ?1",
                &[&group_id, &target],
            );
            ApplyEffect::Roster
        }
        OpKind::UpdateMeta { name, announcement } => {
            check_admin(issuer_role)?;
            if let Some(name) = name {
                let name = name.trim();
                if name.is_empty() || name.chars().count() > 40 {
                    return Err("invalid group name".into());
                }
                let _ = db.execute("UPDATE groups SET name = ?2 WHERE id = ?1", &[&group_id, &name]);
            }
            if let Some(a) = announcement {
                if a.chars().count() > 500 {
                    return Err("announcement too long".into());
                }
                let _ = db.execute(
                    "UPDATE groups SET announcement = ?2 WHERE id = ?1",
                    &[&group_id, &a],
                );
            }
            ApplyEffect::Meta
        }
        OpKind::IssueCode { code, expires_at, max_uses } => {
            check_admin(issuer_role)?;
            let _ = db.execute(
                "INSERT OR REPLACE INTO invite_codes
                    (group_id, code, created_by, expires_at, max_uses, used, revoked)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, 0)",
                &[&group_id, &code, &op.issuer, &expires_at, &max_uses],
            );
            ApplyEffect::Codes
        }
        OpKind::RevokeCode { code } => {
            check_admin(issuer_role)?;
            let _ = db.execute(
                "UPDATE invite_codes SET revoked = 1 WHERE group_id = ?1 AND code = ?2",
                &[&group_id, &code],
            );
            ApplyEffect::Codes
        }
        OpKind::SetHistoryPolicy { enabled, limit } => {
            check_admin(issuer_role)?;
            let limit = (*limit).clamp(0, 200);
            let _ = db.execute(
                "UPDATE groups SET history_sync_enabled = ?2, history_sync_limit = ?3 WHERE id = ?1",
                &[&group_id, &(*enabled as i64), &limit],
            );
            ApplyEffect::Meta
        }
        OpKind::Disband {} => {
            check_owner(issuer_role)?;
            let _ = db.execute("UPDATE groups SET disbanded = 1 WHERE id = ?1", &[&group_id]);
            ApplyEffect::Disbanded
        }
    };

    record_op(db, group_id, op);
    // Keep the cached my_role / owner rows consistent.
    if let Some(r) = role_of(db, group_id, own_peer_id) {
        let _ = db.execute("UPDATE groups SET my_role = ?2 WHERE id = ?1", &[&group_id, &r.as_str()]);
    }
    Ok(effect)
}

fn check_admin(role: Option<Role>) -> Result<(), String> {
    match role {
        Some(r) if r.at_least_admin() => Ok(()),
        _ => Err("requires admin or owner".into()),
    }
}

fn check_owner(role: Option<Role>) -> Result<(), String> {
    match role {
        Some(Role::Owner) => Ok(()),
        _ => Err("requires owner".into()),
    }
}

// ---------------------------------------------------------------------------
// Commands-facing operations (build op, apply locally, return op to broadcast)
// ---------------------------------------------------------------------------

pub struct GroupInfo {
    pub row: GroupRow,
}

/// Create a group; the creator becomes owner via signed genesis ops
/// (Join + UpdateMeta) that also serve as the replayable roster seed.
pub fn create_group(
    db: &Database,
    identity: &crypto::Identity,
    own_peer_id: &str,
    own_username: &str,
    name: &str,
) -> Result<(GroupInfo, Vec<RosterOp>), String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 {
        return Err("group name must be 1-40 characters".into());
    }
    let secret = random_secret();
    let topic = topic_from_secret(&secret);
    let id = db
        .insert(
            "INSERT INTO groups (name, secret, topic, owner_peer_id, my_role)
             VALUES (?1, ?2, ?3, ?4, 'owner')",
            &[&name, &secret.as_slice(), &topic, &own_peer_id],
        )
        .map_err(|e| e.to_string())?;

    let genesis = sign_op(identity, own_peer_id, &topic, 1, OpKind::Join {
        username: own_username.to_string(),
        founder: true,
    });
    apply_op(db, &genesis, own_peer_id).map_err(|e| format!("genesis op failed: {e}"))?;
    let meta = sign_op(identity, own_peer_id, &topic, 2, OpKind::UpdateMeta {
        name: Some(name.to_string()),
        announcement: None,
    });
    apply_op(db, &meta, own_peer_id).map_err(|e| format!("genesis meta op failed: {e}"))?;
    info!(group = %name, "Group v2 created");
    let row = get_group(db, id).ok_or("group row missing")?;
    Ok((GroupInfo { row }, vec![genesis, meta]))
}

/// Build + apply an admin op locally; the returned op must be broadcast.
fn build_and_apply(
    db: &Database,
    identity: &crypto::Identity,
    own_peer_id: &str,
    group_id: i64,
    kind: OpKind,
) -> Result<RosterOp, String> {
    let group = get_group(db, group_id).ok_or("group not found")?;
    if group.disbanded {
        return Err("group is disbanded".into());
    }
    let version = (group.roster_version + 1) as u64;
    let op = sign_op(identity, own_peer_id, &group.topic, version, kind);
    apply_op(db, &op, own_peer_id)?;
    Ok(op)
}

pub fn set_member_role(
    db: &Database,
    identity: &crypto::Identity,
    own_peer_id: &str,
    group_id: i64,
    target: &str,
    role: Role,
) -> Result<RosterOp, String> {
    build_and_apply(db, identity, own_peer_id, group_id, OpKind::SetRole {
        target: target.to_string(),
        role,
    })
}

pub fn transfer_ownership(
    db: &Database,
    identity: &crypto::Identity,
    own_peer_id: &str,
    group_id: i64,
    target: &str,
) -> Result<RosterOp, String> {
    build_and_apply(db, identity, own_peer_id, group_id, OpKind::TransferOwner {
        target: target.to_string(),
    })
}

pub fn update_meta(
    db: &Database,
    identity: &crypto::Identity,
    own_peer_id: &str,
    group_id: i64,
    name: Option<String>,
    announcement: Option<String>,
) -> Result<RosterOp, String> {
    build_and_apply(db, identity, own_peer_id, group_id, OpKind::UpdateMeta { name, announcement })
}

pub fn remove_member(
    db: &Database,
    identity: &crypto::Identity,
    own_peer_id: &str,
    group_id: i64,
    target: &str,
) -> Result<RosterOp, String> {
    build_and_apply(db, identity, own_peer_id, group_id, OpKind::RemoveMember {
        target: target.to_string(),
    })
}

pub fn set_history_policy(
    db: &Database,
    identity: &crypto::Identity,
    own_peer_id: &str,
    group_id: i64,
    enabled: bool,
    limit: i64,
) -> Result<RosterOp, String> {
    build_and_apply(db, identity, own_peer_id, group_id, OpKind::SetHistoryPolicy { enabled, limit })
}

pub fn disband_group(
    db: &Database,
    identity: &crypto::Identity,
    own_peer_id: &str,
    group_id: i64,
) -> Result<RosterOp, String> {
    build_and_apply(db, identity, own_peer_id, group_id, OpKind::Disband {})
}

/// Leave: broadcast a self-removal op, then drop local membership.
pub fn leave_group(
    db: &Database,
    identity: &crypto::Identity,
    own_peer_id: &str,
    group_id: i64,
) -> Result<(Option<RosterOp>, String), String> {
    let group = get_group(db, group_id).ok_or("group not found")?;
    if group.my_role == Role::Owner {
        return Err("owner must transfer ownership or disband the group first".into());
    }
    let op = build_and_apply(db, identity, own_peer_id, group_id, OpKind::RemoveMember {
        target: own_peer_id.to_string(),
    })
    .ok();
    db.execute("DELETE FROM groups WHERE id = ?1", &[&group_id])
        .map_err(|e| e.to_string())?;
    Ok((op, group.topic))
}

// ---------------------------------------------------------------------------
// Invite codes
// ---------------------------------------------------------------------------

pub fn issue_invite_code(
    db: &Database,
    identity: &crypto::Identity,
    own_peer_id: &str,
    group_id: i64,
    ttl_hours: i64,
    max_uses: i64,
) -> Result<(InviteCodeRow, RosterOp), String> {
    let ttl = ttl_hours.clamp(1, 24 * 7);
    let uses = max_uses.clamp(1, 1000);
    let code = random_code(db);
    let expires_at =
        (chrono::Utc::now() + chrono::Duration::hours(ttl)).to_rfc3339();
    let op = build_and_apply(db, identity, own_peer_id, group_id, OpKind::IssueCode {
        code: code.clone(),
        expires_at: expires_at.clone(),
        max_uses: uses,
    })?;
    Ok((InviteCodeRow {
        code,
        created_by: own_peer_id.to_string(),
        issued_at: chrono::Utc::now().to_rfc3339(),
        expires_at,
        max_uses: uses,
        used: 0,
        revoked: false,
        active: true,
    }, op))
}

pub fn revoke_invite_code(
    db: &Database,
    identity: &crypto::Identity,
    own_peer_id: &str,
    group_id: i64,
    code: &str,
) -> Result<RosterOp, String> {
    build_and_apply(db, identity, own_peer_id, group_id, OpKind::RevokeCode {
        code: code.trim().to_uppercase(),
    })
}

/// List codes of a group with liveness computed against `now` (RFC3339).
pub fn list_codes(db: &Database, group_id: i64, now: &str) -> Vec<InviteCodeRow> {
    db.query_all(
        "SELECT code, created_by, issued_at, expires_at, max_uses, used, revoked
         FROM invite_codes WHERE group_id = ?1 ORDER BY issued_at DESC",
        &[&group_id],
        |r| {
            let expires_at: String = r.get(3)?;
            let revoked: i64 = r.get(6)?;
            let used: i64 = r.get(5)?;
            let max_uses: i64 = r.get(4)?;
            Ok(InviteCodeRow {
                code: r.get(0)?,
                created_by: r.get(1)?,
                issued_at: r.get(2)?,
                expires_at: expires_at.clone(),
                max_uses,
                used,
                revoked: revoked != 0,
                active: revoked == 0 && used < max_uses && expires_at.as_str() >= now,
            })
        },
    )
    .unwrap_or_default()
}

/// Find the group behind an invite code that is still usable.
/// `now_slack` = now minus the clock-skew tolerance (10 min), RFC3339.
pub fn find_group_by_active_code(db: &Database, code: &str, now_slack: &str) -> Option<(i64, String)> {
    let row: Option<(i64, String, i64, i64, i64, String, i64)> = db
        .query_row(
            "SELECT c.group_id, g.topic, c.used, c.max_uses, c.revoked, c.expires_at, g.disbanded
             FROM invite_codes c JOIN groups g ON g.id = c.group_id
             WHERE c.code = ?1",
            &[&code],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )
        .ok();
    let (group_id, topic, used, max_uses, revoked, expires_at, disbanded) = row?;
    if revoked != 0 || used >= max_uses || disbanded != 0 || expires_at.as_str() < now_slack {
        return None;
    }
    Some((group_id, topic))
}

pub fn increment_code_use(db: &Database, code: &str) {
    let _ = db.execute(
        "UPDATE invite_codes SET used = used + 1 WHERE code = ?1",
        &[&code],
    );
}

/// Simple per-code/per-peer rate limit for join-handshake responses (anti-scan).
/// Keyed by requester so a legitimate joiner that repeats its hello while the
/// gossip mesh forms is not throttled, while a single scanner still is.
pub fn join_rate_limited(db: &Database, code: &str, peer: &str, limit: u32) -> bool {
    let minute = chrono::Utc::now().timestamp() / 60;
    let key = format!("joinrl_{code}_{peer}_{minute}");
    let cur: u32 = crate::user::get_setting(db, &key)
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    if cur >= limit {
        return true;
    }
    crate::user::set_setting(db, &key, &(cur + 1).to_string());
    false
}

// ---------------------------------------------------------------------------
// Join completion (op replay)
// ---------------------------------------------------------------------------

/// Rebuild a group locally from a handshake offer: replay every signed op,
/// verify signatures, and fail closed on any invalid op.
pub fn complete_join(
    db: &Database,
    own_peer_id: &str,
    secret: &[u8],
    ops_json: &[String],
) -> Result<GroupRow, String> {
    if secret.len() != 32 {
        return Err("invalid group secret".into());
    }
    let mut secret_arr = [0u8; 32];
    secret_arr.copy_from_slice(secret);
    let topic = topic_from_secret(&secret_arr);
    if group_id_by_topic(db, &topic).is_some() {
        return Err("already in this group".into());
    }

    // Parse all ops first; reject the whole offer if any is malformed.
    let mut ops: Vec<RosterOp> = Vec::with_capacity(ops_json.len());
    for json in ops_json {
        let op: RosterOp = serde_json::from_str(json).map_err(|_| "malformed op")?;
        if op.group_topic != topic {
            return Err("op/group topic mismatch".into());
        }
        ops.push(op);
    }
    if ops.is_empty() {
        return Err("empty roster history".into());
    }

    // Derive a provisional name from the first meta op if present.
    let name = ops.iter().find_map(|op| match &op.kind {
        OpKind::UpdateMeta { name: Some(n), .. } => Some(n.clone()),
        _ => None,
    }).unwrap_or_else(|| topic.clone());

    let id = db
        .insert(
            "INSERT INTO groups (name, secret, topic, my_role) VALUES (?1, ?2, ?3, 'member')",
            &[&name, &secret, &topic],
        )
        .map_err(|e| e.to_string())?;

    for op in &ops {
        if let Err(e) = apply_op(db, op, own_peer_id) {
            // Roll back the partially built group and fail closed.
            let _ = db.execute("DELETE FROM groups WHERE id = ?1", &[&id]);
            return Err(format!("invalid roster op: {e}"));
        }
    }
    get_group(db, id).ok_or("join failed".into())
}

// ---------------------------------------------------------------------------
// Queries
// ---------------------------------------------------------------------------

pub fn get_groups(db: &Database) -> Vec<GroupRow> {
    db.query_all(
        "SELECT g.id, g.name, g.announcement, g.topic, g.my_role,
                (SELECT COUNT(*) FROM group_members m WHERE m.group_id = g.id),
                g.history_sync_enabled, g.history_sync_limit, g.disbanded, g.roster_version
         FROM groups g ORDER BY g.created_at DESC",
        &[],
        |r| Ok(GroupRow {
            id: r.get(0)?,
            name: r.get(1)?,
            announcement: r.get(2)?,
            topic: r.get(3)?,
            my_role: Role::parse(&r.get::<_, String>(4)?),
            member_count: r.get(5)?,
            history_sync_enabled: r.get::<_, i64>(6)? != 0,
            history_sync_limit: r.get(7)?,
            disbanded: r.get::<_, i64>(8)? != 0,
            roster_version: r.get(9)?,
        }),
    )
    .unwrap_or_default()
}

pub fn get_members(db: &Database, group_id: i64) -> Vec<MemberRow> {
    db.query_all(
        "SELECT peer_id, username, role, joined_at FROM group_members
         WHERE group_id = ?1 ORDER BY joined_at ASC",
        &[&group_id],
        |r| Ok(MemberRow {
            peer_id: r.get(0)?,
            username: r.get(1)?,
            role: Role::parse(&r.get::<_, String>(2)?),
            joined_at: r.get(3)?,
        }),
    )
    .unwrap_or_default()
}

/// All applied ops of a group, in order (for handshake offers / roster sync).
pub fn all_ops(db: &Database, group_id: i64) -> Vec<String> {
    db.query_all(
        "SELECT payload FROM group_ops WHERE group_id = ?1 ORDER BY applied_order ASC",
        &[&group_id],
        |r| r.get::<_, String>(0),
    )
    .unwrap_or_default()
}

/// Current roster version of a group (0 when the row is gone). Used by the
/// live integration tests to observe anti-entropy convergence.
#[cfg(test)]
pub fn roster_version(db: &Database, group_id: i64) -> i64 {
    get_group(db, group_id).map(|g| g.roster_version).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Receipts
// ---------------------------------------------------------------------------

pub fn store_receipt(db: &Database, msg_id: &str, peer_id: &str) -> Option<i64> {
    let message_db_id: i64 = db
        .query_row(
            "SELECT id FROM messages WHERE msg_id = ?1 LIMIT 1",
            &[&msg_id],
            |r| r.get(0),
        )
        .ok()?;
    let _ = db.execute(
        "INSERT OR IGNORE INTO group_receipts (message_id, peer_id) VALUES (?1, ?2)",
        &[&message_db_id, &peer_id],
    );
    Some(message_db_id)
}

/// (msg_id -> receipt count) for every message of a group chat.
pub fn receipt_counts(db: &Database, chat_id: &str) -> Vec<(String, i64)> {
    db.query_all(
        "SELECT m.msg_id, COUNT(r.peer_id) FROM messages m
         JOIN group_receipts r ON r.message_id = m.id
         WHERE m.chat_id = ?1 AND m.msg_id != ''
         GROUP BY m.msg_id",
        &[&chat_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Incoming group chat persistence (signature already verified by caller)
// ---------------------------------------------------------------------------

pub fn store_incoming_group_message(
    db: &Database,
    topic: &str,
    payload: &GroupPayload,
) -> crate::messaging::MessageRow {
    if let Some(group_id) = group_id_by_topic(db, topic) {
        if !payload.group_name.is_empty() {
            let _ = db.execute(
                "UPDATE groups SET name = ?2 WHERE id = ?1 AND name != ?2",
                &[&group_id, &payload.group_name],
            );
        }
        if let Some(role) = role_of(db, group_id, &payload.sender_peer_id) {
            upsert_member(db, group_id, &payload.sender_peer_id, &payload.sender_username, role);
        }
    }
    // File/image payloads carry a GroupFileMeta JSON blob in `content`; decode
    // it so the bubble shows the name/size/thumbnail and can be downloaded.
    if let Some(meta) = group_file_meta(payload) {
        return crate::messaging::insert_message_with_transfer(
            db,
            topic,
            "group",
            &payload.sender_peer_id,
            &payload.sender_username,
            &payload.content_type,
            &payload.content,
            Some(&meta.name),
            Some(meta.size as i64),
            meta.thumbnail.as_deref(),
            &payload.timestamp,
            true,
            &payload.msg_id,
            &meta.transfer_id,
        );
    }
    crate::messaging::insert_message_with_mentions_reply(
        db,
        topic,
        "group",
        &payload.sender_peer_id,
        &payload.sender_username,
        &payload.content_type,
        &payload.content,
        &payload.timestamp,
        true,
        &payload.msg_id,
        &payload.mentions,
        payload.reply_to.as_ref(),
    )
}

/// Decode the file metadata carried by a "file"/"image" group payload, if any.
pub fn group_file_meta(payload: &GroupPayload) -> Option<GroupFileMeta> {
    if payload.content_type != "file" && payload.content_type != "image" {
        return None;
    }
    serde_json::from_str::<GroupFileMeta>(&payload.content).ok()
}

/// Tear a group down locally (we were removed, or it was disbanded).
pub fn destroy_local_group(db: &Database, group_id: i64) {
    debug!(group_id, "Destroying local group");
    let _ = db.execute("DELETE FROM groups WHERE id = ?1", &[&group_id]);
}

// ---------------------------------------------------------------------------
// Tests (API-level, no UI involved)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn test_db(tag: &str) -> Database {
        let dir = std::env::temp_dir().join(format!("cchat-gtest-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Database::new(&dir.join("test.db")).expect("open test db")
    }

    fn test_identity(tag: &str) -> (crate::crypto::Identity, String) {
        let dir = std::env::temp_dir().join(format!("cchat-gid-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{tag}.key"));
        let id = crate::crypto::Identity::load_or_generate(&path).unwrap();
        let peer = crate::network::peer_id_from_ed_secret(id.signing_key_bytes());
        (id, peer)
    }

    fn add_member(db: &Database, identity: &crate::crypto::Identity, peer: &str, name: &str, topic: &str, version: u64, own: &str) {
        let op = sign_op(identity, peer, topic, version, OpKind::Join {
            username: name.into(),
            founder: false,
        });
        apply_op(db, &op, own).expect("join should apply");
    }

    #[test]
    fn permission_matrix_and_ownership_transfer() {
        let db = test_db("perm");
        let (owner_id, owner_peer) = test_identity("owner");
        let (admin_id, admin_peer) = test_identity("admin");
        let (member_id, member_peer) = test_identity("member");

        let (info, _genesis) =
            create_group(&db, &owner_id, &owner_peer, "owner", "Test Group").unwrap();
        let gid = info.row.id;
        let topic = info.row.topic.clone();
        assert_eq!(info.row.my_role, Role::Owner);

        add_member(&db, &admin_id, &admin_peer, "admin", &topic, 3, &owner_peer);
        add_member(&db, &member_id, &member_peer, "member", &topic, 4, &owner_peer);
        assert_eq!(role_of(&db, gid, &admin_peer), Some(Role::Member));

        // Plain members have no admin powers
        assert!(update_meta(&db, &member_id, &member_peer, gid, Some("hax".into()), None).is_err());
        assert!(set_member_role(&db, &member_id, &member_peer, gid, &admin_peer, Role::Member).is_err());

        // Owner promotes member to admin
        set_member_role(&db, &owner_id, &owner_peer, gid, &member_peer, Role::Admin).unwrap();
        assert_eq!(role_of(&db, gid, &member_peer), Some(Role::Admin));

        // Non-owner cannot transfer ownership
        assert!(transfer_ownership(&db, &member_id, &member_peer, gid, &admin_peer).is_err());

        // Admin can update metadata; plain member (admin_peer) cannot
        update_meta(&db, &admin_id, &admin_peer, gid, Some("hax2".into()), None).unwrap_err();
        update_meta(&db, &admin_id, &admin_peer, gid, None, Some("hax".into())).unwrap_err();
        update_meta(&db, &owner_id, &owner_peer, gid, Some("New Name".into()), Some("hello".into())).unwrap();
        let g = get_group(&db, gid).unwrap();
        assert_eq!(g.name, "New Name");
        assert_eq!(g.announcement, "hello");
        update_meta(&db, &member_id, &member_peer, gid, Some("Admin Name".into()), None).unwrap();
        assert_eq!(get_group(&db, gid).unwrap().name, "Admin Name");

        // Two admins: one cannot remove the other
        set_member_role(&db, &owner_id, &owner_peer, gid, &admin_peer, Role::Admin).unwrap();
        assert!(remove_member(&db, &member_id, &member_peer, gid, &admin_peer).is_err());
        // After demotion to plain member, removal succeeds
        set_member_role(&db, &owner_id, &owner_peer, gid, &admin_peer, Role::Member).unwrap();
        remove_member(&db, &member_id, &member_peer, gid, &admin_peer).unwrap();
        assert_eq!(role_of(&db, gid, &admin_peer), None);

        // Nobody can remove the owner
        assert!(remove_member(&db, &member_id, &member_peer, gid, &owner_peer).is_err());

        // Owner transfers to member; old owner loses owner powers
        transfer_ownership(&db, &owner_id, &owner_peer, gid, &member_peer).unwrap();
        assert_eq!(role_of(&db, gid, &member_peer), Some(Role::Owner));
        assert_eq!(role_of(&db, gid, &owner_peer), Some(Role::Member));
        assert!(disband_group(&db, &owner_id, &owner_peer, gid).is_err());
        disband_group(&db, &member_id, &member_peer, gid).unwrap();
        assert!(get_group(&db, gid).unwrap().disbanded);
    }

    #[test]
    fn forged_or_tampered_ops_are_rejected() {
        let db = test_db("forge");
        let (owner_id, owner_peer) = test_identity("fowner");
        let (attacker_id, attacker_peer) = test_identity("attacker");
        let (info, _) = create_group(&db, &owner_id, &owner_peer, "owner", "G").unwrap();
        let topic = info.row.topic.clone();

        // Attacker claims to act as owner but signs with their own key:
        // issuer field spoofed -> signature check must fail.
        let mut spoofed = sign_op(&attacker_id, &attacker_peer, &topic, 2, OpKind::Disband {});
        spoofed.issuer = owner_peer.clone();
        assert!(apply_op(&db, &spoofed, &owner_peer).is_err());
        assert!(!get_group(&db, info.row.id).unwrap().disbanded);

        // Tampered signature is rejected as well.
        let mut tampered = sign_op(&owner_id, &owner_peer, &topic, 3, OpKind::UpdateMeta {
            name: Some("X".into()),
            announcement: None,
        });
        tampered.signature.pop();
        assert!(apply_op(&db, &tampered, &owner_peer).is_err());

        // Replayed (duplicate) ops are idempotent no-ops.
        let op = sign_op(&owner_id, &owner_peer, &topic, 4, OpKind::UpdateMeta {
            name: Some("Y".into()),
            announcement: None,
        });
        apply_op(&db, &op, &owner_peer).unwrap();
        let again = apply_op(&db, &op, &owner_peer).unwrap();
        assert_eq!(again, ApplyEffect::None);
    }

    #[test]
    fn join_replay_rebuilds_roster_and_rejects_invalid_offers() {
        // Original chain: owner creates, admin joins.
        let db1 = test_db("src");
        let (owner_id, owner_peer) = test_identity("jowner");
        let (admin_id, admin_peer) = test_identity("jadmin");
        let (info, _genesis) = create_group(&db1, &owner_id, &owner_peer, "owner", "Replay").unwrap();
        let admin_join = sign_op(&admin_id, &admin_peer, &info.row.topic, 2, OpKind::Join {
            username: "admin".into(),
            founder: false,
        });
        apply_op(&db1, &admin_join, &owner_peer).unwrap();
        let secret = group_secret(&db1, info.row.id).unwrap();
        let ops = all_ops(&db1, info.row.id);

        // Newcomer replays the offer in a fresh database.
        let (newcomer_id, newcomer_peer) = test_identity("newcomer");
        let db2 = test_db("join");
        let row = complete_join(&db2, &newcomer_peer, &secret, &ops).unwrap();
        assert_eq!(row.name, "Replay");
        let members = get_members(&db2, row.id);
        assert!(members.iter().any(|m| m.peer_id == owner_peer && m.role == Role::Owner));
        assert!(members.iter().any(|m| m.peer_id == admin_peer));

        // An offer containing a forged op must fail closed (no group created).
        let mut bad_ops = ops.clone();
        bad_ops.push(serde_json::to_string(&sign_op(
            &newcomer_id, &owner_peer, &row.topic, 99, OpKind::Disband {},
        )).unwrap());
        let db3 = test_db("joinbad");
        assert!(complete_join(&db3, &newcomer_peer, &secret, &bad_ops).is_err());
        assert!(get_groups(&db3).is_empty());
    }

    #[test]
    fn invite_code_expiry_and_lifecycle() {
        let db = test_db("codes");
        let (owner_id, owner_peer) = test_identity("cowner");
        let (info, _) = create_group(&db, &owner_id, &owner_peer, "owner", "Codes").unwrap();
        let gid = info.row.id;

        let (code, _op) = issue_invite_code(&db, &owner_id, &owner_peer, gid, 24, 1).unwrap();
        let now = chrono::Utc::now().to_rfc3339();
        let slack = (chrono::Utc::now() - chrono::Duration::minutes(10)).to_rfc3339();
        assert!(find_group_by_active_code(&db, &code.code, &slack).is_some());
        assert_eq!(list_codes(&db, gid, &now).len(), 1);

        // After the single allowed use, the code stops working.
        increment_code_use(&db, &code.code);
        assert!(find_group_by_active_code(&db, &code.code, &slack).is_none());

        // Revocation kills a fresh code too.
        let (code2, op2) = issue_invite_code(&db, &owner_id, &owner_peer, gid, 24, 5).unwrap();
        revoke_invite_code(&db, &owner_id, &owner_peer, gid, &code2.code).unwrap();
        let _ = op2;
        assert!(find_group_by_active_code(&db, &code2.code, &slack).is_none());

        // Expired code (manually backdated) is rejected.
        let (code3, _) = issue_invite_code(&db, &owner_id, &owner_peer, gid, 1, 1).unwrap();
        db.execute("UPDATE invite_codes SET expires_at = '2000-01-01T00:00:00+00:00' WHERE code = ?1", &[&code3.code]).unwrap();
        assert!(find_group_by_active_code(&db, &code3.code, &slack).is_none());

        // Plain member cannot issue codes.
        let (member_id, member_peer) = test_identity("cmember");
        add_member(&db, &member_id, &member_peer, "m", &info.row.topic, 50, &owner_peer);
        assert!(issue_invite_code(&db, &member_id, &member_peer, gid, 24, 1).is_err());
    }

    #[test]
    fn group_file_payload_roundtrips_into_a_file_message() {
        let db = test_db("gfile");
        let (owner_id, owner_peer) = test_identity("gowner");
        let (info, _) = create_group(&db, &owner_id, &owner_peer, "owner", "Files").unwrap();
        let topic = info.row.topic.clone();

        let meta = GroupFileMeta {
            transfer_id: "t-1".into(),
            name: "holiday.png".into(),
            size: 2048,
            thumbnail: Some("data:image/png;base64,AAAA".into()),
        };
        let payload = GroupPayload {
            group_name: "Files".into(),
            content_type: "image".into(),
            content: serde_json::to_string(&meta).unwrap(),
            sender_peer_id: owner_peer.clone(),
            sender_username: "owner".into(),
            avatar_type: String::new(),
            avatar_data: String::new(),
            timestamp: chrono::Utc::now().to_rfc3339(),
            msg_id: "m-1".into(),
            roster_version: 1,
            reply_to: None,
            signature: String::new(),
            mentions: Vec::new(),
        };

        // The decoded meta matches, and a non-file payload yields None.
        assert!(group_file_meta(&payload).is_some());
        let text_payload = GroupPayload { content_type: "text".into(), ..payload.clone() };
        assert!(group_file_meta(&text_payload).is_none());

        let row = store_incoming_group_message(&db, &topic, &payload);
        assert_eq!(row.chat_type, "group");
        assert_eq!(row.content_type, "image");
        assert_eq!(row.file_name.as_deref(), Some("holiday.png"));
        assert_eq!(row.file_size, Some(2048));
        assert_eq!(row.transfer_id, "t-1");
    }
}
