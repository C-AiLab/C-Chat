// Friends management module
//
// Friend requests (accept/reject), friend list persistence, and profile
// updates when a known peer shows up with a fresh profile.

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde::{Deserialize, Serialize};
use tracing::info;

use crate::db::Database;
use crate::logging::redact_username;
use crate::network::Profile;

#[derive(Serialize, Deserialize, Clone)]
pub struct FriendRow {
    pub peer_id: String,
    pub username: String,
    pub avatar_type: String,
    pub avatar_data: String,
    pub is_accepted: bool,
    pub is_incoming: bool,
    /// Filled in at read time from live connection state
    #[serde(default)]
    pub online: bool,
    /// How the peer is reachable, filled in at read time:
    /// `direct` (hole punch worked) · `relay` (punched through failed, traffic
    /// goes via a relay) · `failed` (was reachable, the last dial failed) ·
    /// `offline` (no connection right now). Never persisted — a stale "direct"
    /// in the database would be a lie the moment the app starts.
    #[serde(default = "default_link")]
    pub link: String,
    /// What this contact is: `friend` (a real peer) or `assistant` (the
    /// account's own local AI assistant). Read-only classification — the
    /// frontend only uses it to badge the row and to skip actions that make no
    /// sense for a peer that never goes on the wire (e.g. "remove friend").
    #[serde(default = "default_kind")]
    pub kind: String,
}

fn default_link() -> String {
    "offline".to_string()
}

fn default_kind() -> String {
    "friend".to_string()
}

fn row_from_db(db: &Database, peer_id: String) -> Option<FriendRow> {
    db.query_row(
        "SELECT peer_id, username, avatar_type, avatar_data, is_accepted, is_incoming, kind
         FROM friends WHERE peer_id = ?1",
        &[&peer_id],
        |r| Ok(FriendRow {
            peer_id: r.get(0)?,
            username: r.get(1)?,
            avatar_type: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            avatar_data: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
            is_accepted: r.get::<_, i64>(4)? != 0,
            is_incoming: r.get::<_, i64>(5)? != 0,
            online: false,
            link: default_link(),
            kind: r.get::<_, Option<String>>(6)?.unwrap_or_else(default_kind),
        }),
    )
    .ok()
}

pub fn friend_row(db: &Database, peer_id: String) -> Option<FriendRow> {
    row_from_db(db, peer_id)
}

/// Store an incoming friend request (pending acceptance).
///
/// A row for this peer may already exist — most commonly because we sent
/// *them* an outgoing request earlier (mutual add). The upsert must then flip
/// the row into an incoming pending request (`is_incoming = 1`), otherwise it
/// would match neither the "incoming requests" filter nor the "outgoing
/// pending" one once the profile is filled in, and the request would be
/// stored but invisible. `is_accepted` is deliberately left untouched so an
/// already-accepted friendship is not downgraded by a stray re-request.
pub fn upsert_incoming_request(db: &Database, profile: &Profile, peer_id: String) {
    let _ = db.execute(
        "INSERT INTO friends (peer_id, username, public_key, avatar_type, avatar_data, is_accepted, is_incoming)
         VALUES (?1, ?2, ?3, ?4, ?5, 0, 1)
         ON CONFLICT(peer_id) DO UPDATE SET
             username = excluded.username,
             avatar_type = excluded.avatar_type,
             avatar_data = excluded.avatar_data,
             is_incoming = 1",
        &[
            &peer_id,
            &profile.username,
            &B64.decode(profile.ed_pub.as_bytes()).unwrap_or_default(),
            &profile.avatar_type,
            &profile.avatar_data,
        ],
    );
    // Also cache their X25519 key in settings so sessions survive restarts
    crate::user::set_setting(db, &format!("xpub_{peer_id}"), &profile.x_pub);
    info!(peer = %crate::logging::redact_peer_id(&peer_id), "Incoming friend request stored");
}

/// Record an outgoing friend request we sent (pending their acceptance).
pub fn add_outgoing_request(db: &Database, peer_id: String) {
    let _ = db.execute(
        "INSERT INTO friends (peer_id, username, public_key, is_accepted, is_incoming)
         VALUES (?1, '', X'', 0, 0)
         ON CONFLICT(peer_id) DO NOTHING",
        &[&peer_id],
    );
}

/// Called when the remote side accepts our request: fill in their profile.
pub fn mark_outgoing_accepted(db: &Database, profile: &Profile, peer_id: String) {
    let _ = db.execute(
        "UPDATE friends SET username = ?2, public_key = ?3, avatar_type = ?4,
             avatar_data = ?5, is_accepted = 1
         WHERE peer_id = ?1",
        &[
            &peer_id,
            &profile.username,
            &B64.decode(profile.ed_pub.as_bytes()).unwrap_or_default(),
            &profile.avatar_type,
            &profile.avatar_data,
        ],
    );
    crate::user::set_setting(db, &format!("xpub_{peer_id}"), &profile.x_pub);
    info!(user = %redact_username(&profile.username), "Friend request accepted by remote");
}

/// Accept an incoming request locally. Returns the profile to send back.
pub fn accept_incoming(db: &Database, peer_id: String) -> Option<FriendRow> {
    let _ = db.execute(
        "UPDATE friends SET is_accepted = 1 WHERE peer_id = ?1",
        &[&peer_id],
    );
    row_from_db(db, peer_id)
}

/// Refresh a friend's cached profile whenever we see a newer one.
pub fn update_seen_profile(db: &Database, profile: &Profile, peer_id: String) {
    let _ = db.execute(
        "UPDATE friends SET username = ?2, avatar_type = ?3, avatar_data = ?4
         WHERE peer_id = ?1",
        &[&peer_id, &profile.username, &profile.avatar_type, &profile.avatar_data],
    );
}

pub fn remove_friend(db: &Database, peer_id: String) {
    // 本地助手不是"对端删除我"能发生的关系，也不会因为删行消失（下一次建
    // AppState 会重新种回来）。与其留下一个"删了又回来"的鬼影，直接拒绝。
    if crate::assistant::is_local(db, &peer_id) {
        info!("Refusing to remove the local assistant from the contact list");
        return;
    }
    let _ = db.execute("DELETE FROM friends WHERE peer_id = ?1", &[&peer_id]);
}

/// All friends (accepted) plus pending requests.
pub fn get_friends(db: &Database) -> Vec<FriendRow> {
    db.query_all(
        "SELECT peer_id, username, avatar_type, avatar_data, is_accepted, is_incoming, kind
         FROM friends ORDER BY added_at DESC",
        &[],
        |r| Ok(FriendRow {
            peer_id: r.get(0)?,
            username: r.get(1)?,
            avatar_type: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            avatar_data: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
            is_accepted: r.get::<_, i64>(4)? != 0,
            is_incoming: r.get::<_, i64>(5)? != 0,
            online: false,
            link: default_link(),
            kind: r.get::<_, Option<String>>(6)?.unwrap_or_else(default_kind),
        }),
    )
    .unwrap_or_default()
}

pub fn is_friend(db: &Database, peer_id: &str) -> bool {
    db.exists(
        "SELECT COUNT(*) FROM friends WHERE peer_id = ?1 AND is_accepted = 1",
        &[&peer_id],
    )
    .unwrap_or(false)
}

/// Cached X25519 public key for a peer (stored on profile exchange).
pub fn cached_x_pub(db: &Database, peer_id: &str) -> Option<Vec<u8>> {
    let b64 = crate::user::get_setting(db, &format!("xpub_{peer_id}"))?;
    B64.decode(b64.as_bytes()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db(tag: &str) -> Database {
        let dir = std::env::temp_dir().join(format!("cchat-friends-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Database::new(&dir.join("test.db")).expect("open test db")
    }

    fn profile(name: &str) -> Profile {
        Profile {
            username: name.to_string(),
            avatar_type: String::new(),
            avatar_data: String::new(),
            ed_pub: "AAAA".to_string(),
            x_pub: "BBBB".to_string(),
        }
    }

    /// 助手行删不掉：它不是一个可能"删了还回来"的对端，而是一个会在下次
    /// 建 AppState 时被重新种回来的本地联系人。删行只会让人以为成功了。
    #[test]
    fn the_local_assistant_cannot_be_removed() {
        let db = temp_db("assistant-immutable");
        let peer = crate::network::peer_id_from_ed_secret(&[21u8; 32]);
        db.execute(
            "INSERT INTO friends (peer_id, username, public_key, is_accepted, is_incoming, kind)
             VALUES (?1, '本地助手', X'', 1, 0, 'assistant')",
            &[&peer],
        )
        .unwrap();
        crate::user::set_setting(&db, "assistant_peer", &peer);

        remove_friend(&db, peer.clone());
        assert!(is_friend(&db, &peer), "助手必须还在通讯录里");
        assert_eq!(get_friends(&db)[0].kind, "assistant");
    }

    #[test]
    fn removing_a_friend_revokes_friend_status() {
        let db = temp_db("remove");
        let peer = "abc123";
        db.execute(
            "INSERT INTO friends (peer_id, username, public_key, is_accepted, is_incoming)
             VALUES (?1, 'bob', X'', 1, 0)",
            &[&peer],
        )
        .unwrap();
        // Pending requests are not friends.
        assert!(is_friend(&db, peer));
        assert!(!is_friend(&db, "not-a-friend"));

        remove_friend(&db, peer.to_string());
        assert!(!is_friend(&db, peer));
        assert!(get_friends(&db).is_empty());
    }

    /// Regression: a mutual add stores an incoming request on top of our own
    /// earlier outgoing row. The upsert must flip the row to a *visible*
    /// incoming pending request — before the fix it kept `is_incoming = 0`
    /// and matched neither the incoming nor the outgoing UI filter, so the
    /// request was received but never shown ("收不到好友申请").
    #[test]
    fn incoming_request_flips_stale_outgoing_row() {
        let db = temp_db("mutual-add");
        let peer = "cafe01".to_string();
        // We sent them a request first: outgoing pending row.
        add_outgoing_request(&db, peer.clone());
        // Their request now arrives on top of it.
        upsert_incoming_request(&db, &profile("alice"), peer.clone());

        let rows = get_friends(&db);
        assert_eq!(rows.len(), 1, "one row per peer, not two");
        let row = &rows[0];
        assert_eq!(row.username, "alice");
        assert!(row.is_incoming, "row must count as an incoming request");
        assert!(!row.is_accepted, "still pending until we accept");
        assert!(!is_friend(&db, &peer), "pending requests are not friends");

        // Accepting via the normal path completes the friendship.
        accept_incoming(&db, peer.clone()).expect("accept the flipped row");
        assert!(is_friend(&db, &peer));
    }

    /// A stray re-request from an already-accepted friend must not downgrade
    /// the friendship back to pending.
    #[test]
    fn stray_request_keeps_accepted_friendship() {
        let db = temp_db("stray");
        let peer = "beef02".to_string();
        upsert_incoming_request(&db, &profile("bob"), peer.clone());
        accept_incoming(&db, peer.clone()).expect("accept");
        assert!(is_friend(&db, &peer));

        // Duplicate FriendRequest arrives (e.g. peer re-added without a
        // removal reaching us first): profile refreshes, friendship stays.
        upsert_incoming_request(&db, &profile("bob2"), peer.clone());
        assert!(is_friend(&db, &peer), "accepted friendship must survive");
        let row = friend_row(&db, peer.clone()).expect("row exists");
        assert!(row.is_accepted);
        assert_eq!(row.username, "bob2", "profile still refreshes");
    }
}

#[cfg(test)]
mod link_tests {
    use super::*;

    #[test]
    fn a_friend_starts_offline_in_the_link_field() {
        // Never persisted, so the default must be the honest one: nothing is
        // known about a friend until the transport says something.
        assert_eq!(default_link(), "offline");
        let row = FriendRow {
            peer_id: "p".into(),
            username: "n".into(),
            avatar_type: "pixel".into(),
            avatar_data: String::new(),
            is_accepted: true,
            is_incoming: false,
            online: false,
            link: default_link(),
            kind: default_kind(),
        };
        let json = serde_json::to_string(&row).unwrap();
        assert!(json.contains("\"link\":\"offline\""), "{json}");
        assert!(json.contains("\"kind\":\"friend\""), "{json}");
    }
}
