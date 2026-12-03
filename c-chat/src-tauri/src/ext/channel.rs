//! The realtime band (card 8): **rooms + frames + presence**.
//!
//! This is the "port" the platform was missing. A chat client can already carry
//! text; an extension that wants a live surface (a shared whiteboard, a LAN-free
//! game lobby, a presence dot) needs something the message table cannot give:
//! many small, disposable packets that must never become chat bubbles.
//!
//! The four locks, all enforced here rather than promised in a doc:
//!
//!   1. **Only people you already accepted as friends.** Every send goes
//!      through [`messaging::send_plugin_frame`], which refuses non-friends
//!      before a byte leaves the process.
//!   2. **Only its own extension.** A frame's wire type is
//!      `plugin:<ext_id>/frame`; the receiving side looks `ext_id` up in its own
//!      registry and drops anything that is disabled, ungranted, or not
//!      declaring that room.
//!   3. **Never stored, never replayed.** Frames take a separate branch inbound
//!      *before* the persistence path, and they are never queued for an offline
//!      peer. A stale frame is garbage, not history.
//!   4. **Quota and visibility.** A per-room outbound budget and a per-peer
//!      inbound budget; a room nobody joined locally receives nothing (no
//!      "deliver it anyway and hope"), and the sender only talks to peers whose
//!      presence says they are in that room right now.
//!
//! Presence is the room roster: a small `plugin:<ext_id>/presence` frame listing
//! the rooms a peer joined, refreshed while a view stays open and expired after
//! [`PRESENCE_TTL`]. Without it, "send to the room" would either broadcast to
//! every friend or dead-end on the first player.
//!
//! What is deliberately NOT here: frames are not handed to the wasm guest.
//! A fuel-metered, import-free guest cannot keep 20 Hz, and pretending it can
//! would be another promise the host cannot keep. The view (HTML in its own
//! frame) is the low-latency surface; the guest is the slow brain.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Runtime};

use crate::db::Database;
use crate::ext::{self, manifest::Manifest};
use crate::AppState;

/// Wire suffix for a data frame and a presence announcement.
pub const FRAME: &str = "frame";
pub const PRESENCE: &str = "presence";

/// A frame is a state delta, not a file: 2 KiB is already a large canvas patch.
pub const MAX_PAYLOAD_BYTES: usize = 2048;
/// Outbound budget per extension+room, fixed one-second window.
pub const MAX_FRAMES_PER_SEC: u32 = 30;
/// Inbound budget per extension+peer, fixed one-second window.
pub const MAX_INBOUND_PER_SEC: u32 = 120;
/// A peer that has not re-announced in this long is not "in the room" anymore.
pub const PRESENCE_TTL: Duration = Duration::from_secs(120);
/// While a view stays open, presence is refreshed on this period.
pub const ANNOUNCE_PERIOD: Duration = Duration::from_secs(45);
/// Reacting to somebody else's presence is throttled to this.
pub const REANNOUNCE_MIN_GAP: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------
// Weird little state: what this process knows, kept out of the database
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub struct PresenceEntry {
    pub at: Instant,
}

#[derive(Default)]
struct Shared {
    /// ext_id -> peer -> when we last heard that peer is in some room
    presence: HashMap<String, HashMap<String, PresenceEntry>>,
    /// ext_id -> peer -> the rooms that peer announced
    peer_rooms: HashMap<String, HashMap<String, Vec<String>>>,
    /// ext_id -> rooms this process has open right now
    local: HashMap<String, Vec<String>>,
    /// (ext_id, room) -> fixed-window counter
    out_bucket: HashMap<(String, String), (Instant, u32)>,
    /// (ext_id, peer) -> fixed-window counter
    in_bucket: HashMap<(String, String), (Instant, u32)>,
    /// ext_id -> last time we announced
    last_announce: HashMap<String, Instant>,
    /// ext ids that already have a refresh task
    ticked: HashSet<String>,
}

static SHARED: OnceLock<Mutex<Shared>> = OnceLock::new();

fn shared() -> MutexGuard<'static, Shared> {
    SHARED
        .get_or_init(|| Mutex::new(Shared::default()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Fixed-window limiter: `true` when this call fits in the budget.
fn take(bucket: &mut HashMap<(String, String), (Instant, u32)>, key: (String, String), limit: u32, now: Instant) -> bool {
    match bucket.get_mut(&key) {
        Some((start, count)) if now.duration_since(*start) < Duration::from_secs(1) => {
            if *count >= limit {
                false
            } else {
                *count += 1;
                true
            }
        }
        Some((start, count)) => {
            *start = now;
            *count = 1;
            true
        }
        None => {
            bucket.insert(key, (now, 1));
            true
        }
    }
}

// ---------------------------------------------------------------------------
// Wire types
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
struct FrameWire {
    room: String,
    payload: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct PresenceWire {
    rooms: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExtFrameEvent {
    pub extension_id: String,
    pub room: String,
    /// The authenticated connection peer, never a self-reported field.
    pub from: String,
    pub payload: String,
    pub at: String,
}

/// `plugin:<ext_id>/frame` and `plugin:<ext_id>/<presence>` are the only two
/// shapes this module answers to. Everything else keeps flowing as a message.
pub fn parse_content_type(content_type: &str) -> Option<(String, &'static str)> {
    let rest = content_type.strip_prefix("plugin:")?;
    if let Some(id) = rest.strip_suffix("/frame") {
        if ext::manifest::valid_id(id) {
            return Some((id.to_string(), FRAME));
        }
    }
    if let Some(id) = rest.strip_suffix("/presence") {
        if ext::manifest::valid_id(id) {
            return Some((id.to_string(), PRESENCE));
        }
    }
    None
}

fn content_type_for(ext_id: &str, kind: &str) -> String {
    format!("plugin:{ext_id}/{kind}")
}

// ---------------------------------------------------------------------------
// Validation (pure given a database, so tests can hit it directly)
// ---------------------------------------------------------------------------

fn room_declared(manifest: &Manifest, room: &str) -> bool {
    manifest
        .realtime
        .as_ref()
        .map(|r| r.rooms.iter().any(|x| x.id == room))
        .unwrap_or(false)
}

fn enabled(db: &Database, id: &str) -> bool {
    ext::state_of(db, id).as_deref() == Some("enabled")
}

/// Everything the sending side must be true before a frame is built.
pub fn check_outbound(db: &Database, id: &str, room: &str, payload_len: usize) -> Result<Manifest, String> {
    let manifest = ext::stored_manifest(db, id)?;
    if !enabled(db, id) {
        return Err(format!("extension `{id}` is not enabled"));
    }
    if !room_declared(&manifest, room) {
        return Err(format!("`{id}` does not declare the room `{room}`"));
    }
    if ext::grant_of(db, id, "access:network").as_deref() == Some("deny") {
        return Err(format!(
            "`access:network` is denied for `{id}` — the user closed this door"
        ));
    }
    if payload_len > MAX_PAYLOAD_BYTES {
        return Err(format!(
            "frame is {payload_len} bytes (limit {MAX_PAYLOAD_BYTES})"
        ));
    }
    Ok(manifest)
}

/// Everything the receiving side must be true before a frame is shown.
pub fn check_inbound(db: &Database, id: &str, room: &str, payload_len: usize) -> Result<Manifest, String> {
    let manifest = ext::stored_manifest(db, id)?;
    if !enabled(db, id) {
        return Err(format!("extension `{id}` is not enabled here"));
    }
    if !room_declared(&manifest, room) {
        return Err(format!("room `{room}` is not declared by `{id}`"));
    }
    if ext::grant_of(db, id, "access:network").as_deref() == Some("deny") {
        return Err(format!("`access:network` is denied for `{id}`"));
    }
    if payload_len > MAX_PAYLOAD_BYTES {
        return Err(format!("frame is {payload_len} bytes (limit {MAX_PAYLOAD_BYTES})"));
    }
    Ok(manifest)
}

fn room_open_locally(ext_id: &str, room: &str) -> bool {
    shared()
        .local
        .get(ext_id)
        .map(|rooms| rooms.iter().any(|r| r == room))
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Presence / roster
// ---------------------------------------------------------------------------

/// Peers in `room` right now: known friends, present within the TTL, online,
/// announced under this very extension.
pub fn targets_in_room(
    peer_rooms: &HashMap<String, Vec<String>>,
    seen: &HashMap<String, PresenceEntry>,
    room: &str,
    friends: &[String],
    online: &HashSet<String>,
    now: Instant,
) -> Vec<String> {
    friends
        .iter()
        .filter(|p| online.contains(p.as_str()))
        .filter(|p| {
            seen.get(p.as_str())
                .map(|e| now.duration_since(e.at) <= PRESENCE_TTL)
                .unwrap_or(false)
        })
        .filter(|p| {
            peer_rooms
                .get(p.as_str())
                .map(|rooms| rooms.iter().any(|r| r == room))
                .unwrap_or(false)
        })
        .cloned()
        .collect()
}

fn friend_ids(db: &Database) -> Vec<String> {
    crate::friends::get_friends(db)
        .into_iter()
        .filter(|f| f.is_accepted)
        .map(|f| f.peer_id)
        .collect()
}

fn online_ids(state: &Arc<AppState>) -> HashSet<String> {
    state
        .online
        .lock()
        .expect("online mutex")
        .iter()
        .cloned()
        .collect()
}

/// Tell every online friend which rooms we have open under this extension.
pub async fn announce(state: &Arc<AppState>, ext_id: &str) -> usize {
    let rooms = {
        let s = shared();
        s.local.get(ext_id).cloned().unwrap_or_default()
    };
    if rooms.is_empty() {
        return 0;
    }
    let friends = friend_ids(&state.db);
    let online = online_ids(state);
    let content = match serde_json::to_string(&PresenceWire { rooms }) {
        Ok(c) => c,
        Err(_) => return 0,
    };
    let ct = content_type_for(ext_id, PRESENCE);
    let mut sent = 0;
    for peer in friends.iter().filter(|p| online.contains(p.as_str())) {
        if crate::messaging::send_plugin_frame(state, peer, &ct, &content)
            .await
            .is_ok()
        {
            sent += 1;
        }
    }
    shared()
        .last_announce
        .insert(ext_id.to_string(), Instant::now());
    sent
}

/// Keep presence alive while a view is open: without this, every room would go
/// dark two minutes after opening.
fn ensure_ticker(state: Arc<AppState>, ext_id: String) {
    {
        let mut s = shared();
        if !s.ticked.insert(ext_id.clone()) {
            return;
        }
    }
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(ANNOUNCE_PERIOD).await;
            let still_open = {
                let s = shared();
                s.local
                    .get(&ext_id)
                    .map(|r| !r.is_empty())
                    .unwrap_or(false)
            };
            if !still_open {
                shared().ticked.remove(&ext_id);
                return;
            }
            // A view is open: keep the roster warm.
            announce(&state, &ext_id).await;
        }
    });
}

// ---------------------------------------------------------------------------
// View-facing operations
// ---------------------------------------------------------------------------

pub async fn join(state: &Arc<AppState>, ext_id: &str, room: &str) -> Result<(), String> {
    let manifest = check_outbound(&state.db, ext_id, room, 0)?;
    // One question per room, not per frame: a room is a conversation, and a
    // prompt on every heartbeat would make the door unusable rather than safer.
    ext::guard(
        &state.db,
        ext_id,
        "access:network",
        &format!("加入房间「{room}」，开始和群里的人收发消息"),
    )?;
    // Card 14: a declared seat count is a promise the host keeps. Counting only
    // peers we have heard from inside the presence TTL means a crashed friend
    // stops holding a seat after a few seconds instead of until restart.
    let already_in = {
        let s = shared();
        s.local
            .get(ext_id)
            .map(|rooms| rooms.iter().any(|r| r == room))
            .unwrap_or(false)
    };
    if !already_in {
        if let Some(decl) = manifest.room_decls().iter().find(|r| r.id == room) {
            let inside = {
                let s = shared();
                let now = Instant::now();
                let seen = s.presence.get(ext_id);
                s.peer_rooms
                    .get(ext_id)
                    .map(|peers| {
                        peers
                            .iter()
                            .filter(|(peer, rooms)| {
                                rooms.iter().any(|r| r == room)
                                    && seen
                                        .and_then(|m| m.get(peer.as_str()))
                                        .map(|e| now.duration_since(e.at) <= PRESENCE_TTL)
                                        .unwrap_or(false)
                            })
                            .count()
                    })
                    .unwrap_or(0)
            };
            let seats = decl.seats() as usize;
            if inside + 1 > seats {
                return Err(format!("room `{room}` is full ({inside}/{seats})"));
            }
        }
    }
    {
        let mut s = shared();
        let rooms = s.local.entry(ext_id.to_string()).or_default();
        if !rooms.iter().any(|r| r == room) {
            rooms.push(room.to_string());
        }
    }
    ensure_ticker(state.clone(), ext_id.to_string());
    announce(state, ext_id).await;
    Ok(())
}

pub async fn leave(state: &Arc<AppState>, ext_id: &str, room: &str) -> Result<(), String> {
    {
        let mut s = shared();
        if let Some(rooms) = s.local.get_mut(ext_id) {
            rooms.retain(|r| r != room);
        }
    }
    announce(state, ext_id).await;
    Ok(())
}

/// Close every room of an extension (view unmounted, extension disabled,
/// account switched). Presence stops being announced; no frame is queued.
pub fn close_all(ext_id: &str) {
    let mut s = shared();
    s.local.remove(ext_id);
    s.presence.remove(ext_id);
    s.peer_rooms.remove(ext_id);
    s.out_bucket.retain(|(e, _), _| e != ext_id);
    s.in_bucket.retain(|(e, _), _| e != ext_id);
    s.last_announce.remove(ext_id);
    s.ticked.remove(ext_id);
}

/// Close every room of every extension (account switch, app shutdown).
pub fn close_everything() {
    let mut s = shared();
    s.local.clear();
    s.presence.clear();
    s.peer_rooms.clear();
    s.out_bucket.clear();
    s.in_bucket.clear();
    s.last_announce.clear();
    s.ticked.clear();
}

/// Send one frame into `room`, to the friends who are in it right now.
pub async fn send_frame(
    state: &Arc<AppState>,
    ext_id: &str,
    room: &str,
    payload: &str,
) -> Result<usize, String> {
    check_outbound(&state.db, ext_id, room, payload.len())?;
    if !room_open_locally(ext_id, room) {
        return Err(format!("room `{room}` is not open — join it before sending"));
    }
    let now = Instant::now();
    if !take(
        &mut shared().out_bucket,
        (ext_id.to_string(), room.to_string()),
        MAX_FRAMES_PER_SEC,
        now,
    ) {
        return Err(format!(
            "frame budget exhausted ({} per second in `{room}`)",
            MAX_FRAMES_PER_SEC
        ));
    }

    let friends = friend_ids(&state.db);
    let online = online_ids(state);
    let (peer_rooms, seen) = {
        let s = shared();
        (
            s.peer_rooms.get(ext_id).cloned().unwrap_or_default(),
            s.presence.get(ext_id).cloned().unwrap_or_default(),
        )
    };
    let targets = targets_in_room(&peer_rooms, &seen, room, &friends, &online, now);
    if targets.is_empty() {
        return Err("nobody in this room right now".into());
    }

    let content = serde_json::to_string(&FrameWire {
        room: room.to_string(),
        payload: payload.to_string(),
    })
    .map_err(|e| format!("cannot encode frame: {e}"))?;
    let ct = content_type_for(ext_id, FRAME);
    let mut delivered = 0;
    for peer in &targets {
        match crate::messaging::send_plugin_frame(state, peer, &ct, &content).await {
            Ok(()) => delivered += 1,
            Err(e) => tracing::debug!(peer, error = %e, "frame did not leave"),
        }
    }
    if delivered == 0 {
        return Err("no frame reached a peer (they may have just left)".into());
    }
    Ok(delivered)
}

// ---------------------------------------------------------------------------
// Inbound
// ---------------------------------------------------------------------------

/// A frame arrived. Called from the network handler *before* anything can be
/// stored, and only after the friend gate has already passed upstream.
pub async fn deliver<R: Runtime>(
    app: &AppHandle<R>,
    state: &Arc<AppState>,
    peer: &str,
    content_type: &str,
    content: &str,
) {
    let Some((ext_id, kind)) = parse_content_type(content_type) else {
        return;
    };
    let now = Instant::now();
    if !take(
        &mut shared().in_bucket,
        (ext_id.clone(), peer.to_string()),
        MAX_INBOUND_PER_SEC,
        now,
    ) {
        return;
    }

    if kind == PRESENCE {
        let Ok(wire) = serde_json::from_str::<PresenceWire>(content) else {
            return;
        };
        // Only rooms this copy of the extension knows are worth remembering.
        let Ok(manifest) = ext::stored_manifest(&state.db, &ext_id) else {
            return;
        };
        let rooms: Vec<String> = wire
            .rooms
            .into_iter()
            .filter(|r| room_declared(&manifest, r))
            .take(8)
            .collect();
        {
            let mut s = shared();
            s.presence
                .entry(ext_id.clone())
                .or_default()
                .insert(peer.to_string(), PresenceEntry { at: now });
            s.peer_rooms
                .entry(ext_id.clone())
                .or_default()
                .insert(peer.to_string(), rooms);
        }
        // If somebody just arrived, make sure they know we are here too —
        // otherwise the first joiner would never learn about the second.
        let stale = {
            let s = shared();
            let ours = s.local.get(&ext_id).map(|r| !r.is_empty()).unwrap_or(false);
            ours && s
                .last_announce
                .get(&ext_id)
                .map(|t| now.duration_since(*t) > REANNOUNCE_MIN_GAP)
                .unwrap_or(true)
        };
        if stale {
            announce(state, &ext_id).await;
        }
        return;
    }

    let Ok(wire) = serde_json::from_str::<FrameWire>(content) else {
        return;
    };
    if let Err(reason) = check_inbound(&state.db, &ext_id, &wire.room, wire.payload.len()) {
        tracing::debug!(ext = %ext_id, room = %wire.room, %reason, "frame dropped");
        return;
    }
    if !room_open_locally(&ext_id, &wire.room) {
        // No view has this room open: there is nothing to draw on, and a frame
        // that waits is a frame that lies. Drop it.
        return;
    }
    let _ = app.emit(
        "ext-frame",
        &ExtFrameEvent {
            extension_id: ext_id,
            room: wire.room,
            from: peer.to_string(),
            payload: wire.payload,
            at: chrono::Utc::now().to_rfc3339(),
        },
    );
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::{scan_at, set_enabled_at, set_permission};
    use std::path::PathBuf;

    struct Fixture {
        base: PathBuf,
        root: PathBuf,
        db: Database,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn fixture(tag: &str) -> Fixture {
        let base = std::env::temp_dir().join(format!(
            "cchat-channel-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("ext")).unwrap();
        let db = Database::new(&base.join("data.db")).unwrap();
        Fixture { root: base.join("ext"), db, base }
    }

    fn install(fx: &Fixture, id: &str, realtime: &str, perms: &str) {
        let dir = fx.root.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"manifest_version":2,"id":"{id}","name":"Lobby","version":"1.0.0",
                    "views":[{{"id":"main","title":"Lobby","container":"canvas","entry":"panel.html"}}],
                    "permissions":[{perms}],{realtime}}}"#
            ),
        )
        .unwrap();
        std::fs::write(dir.join("panel.html"), "<html></html>").unwrap();
    }

    fn enable(fx: &Fixture, id: &str, net: &str) {
        scan_at(&fx.db, &fx.root);
        set_permission(&fx.db, id, "access:network", net).unwrap();
        if net == "allow" {
            set_enabled_at(&fx.db, &fx.root, id, true).unwrap();
        }
    }

    #[test]
    fn content_types_parse_only_the_two_shapes() {
        assert_eq!(
            parse_content_type("plugin:cc.lobby/frame").unwrap().1,
            FRAME
        );
        assert_eq!(
            parse_content_type("plugin:cc.lobby/presence").unwrap().1,
            PRESENCE
        );
        assert!(parse_content_type("plugin:cc.lobby/text").is_none());
        assert!(parse_content_type("plugin:../frame").is_none());
        assert!(parse_content_type("text").is_none());
    }

    #[test]
    fn outbound_requires_enabled_declared_room_and_granted_door() {
        let fx = fixture("out");
        install(&fx, "cc.lobby", r#""realtime":{"rooms":["table-1"]}"#, r#""access:network""#);
        scan_at(&fx.db, &fx.root);

        // Switched off: no frames, whichever way the door is set.
        let err = check_outbound(&fx.db, "cc.lobby", "table-1", 4).unwrap_err();
        assert!(err.contains("not enabled"), "{err}");

        enable(&fx, "cc.lobby", "allow");
        assert!(check_outbound(&fx.db, "cc.lobby", "table-1", 4).is_ok());

        // The user can close the door again without switching the package off.
        set_permission(&fx.db, "cc.lobby", "access:network", "deny").unwrap();
        let err = check_outbound(&fx.db, "cc.lobby", "table-1", 4).unwrap_err();
        assert!(err.contains("access:network"), "{err}");
        set_permission(&fx.db, "cc.lobby", "access:network", "allow").unwrap();
        assert!(check_outbound(&fx.db, "cc.lobby", "table-1", 4).is_ok());

        // Undeclared room, oversize frame, unknown extension.
        assert!(check_outbound(&fx.db, "cc.lobby", "table-2", 4).is_err());
        assert!(check_outbound(&fx.db, "cc.lobby", "table-1", MAX_PAYLOAD_BYTES + 1).is_err());
        assert!(check_outbound(&fx.db, "cc.nothing", "table-1", 4).is_err());

        // Disabling the extension closes the door again.
        set_enabled_at(&fx.db, &fx.root, "cc.lobby", false).unwrap();
        assert!(check_outbound(&fx.db, "cc.lobby", "table-1", 4).is_err());
    }

    #[test]
    fn inbound_refuses_what_outbound_would_have_refused() {
        let fx = fixture("in");
        install(&fx, "cc.lobby", r#""realtime":{"rooms":["table-1"]}"#, r#""access:network""#);
        scan_at(&fx.db, &fx.root);

        // Nothing installed / enabled: refuse.
        assert!(check_inbound(&fx.db, "cc.other", "table-1", 4).is_err());
        assert!(check_inbound(&fx.db, "cc.lobby", "table-1", 4).is_err());

        enable(&fx, "cc.lobby", "allow");
        assert!(check_inbound(&fx.db, "cc.lobby", "table-1", 4).is_ok());

        // A room this copy does not declare is not a room.
        assert!(check_inbound(&fx.db, "cc.lobby", "table-9", 4).is_err());
        // An oversized frame never reaches a view.
        assert!(check_inbound(&fx.db, "cc.lobby", "table-1", MAX_PAYLOAD_BYTES + 1).is_err());

        // Denying the door stops delivery even while enabled.
        set_enabled_at(&fx.db, &fx.root, "cc.lobby", false).unwrap();
        set_permission(&fx.db, "cc.lobby", "access:network", "deny").unwrap();
        set_enabled_at(&fx.db, &fx.root, "cc.lobby", true).unwrap();
        assert!(check_inbound(&fx.db, "cc.lobby", "table-1", 4).is_err());
    }

    #[test]
    fn a_room_targets_only_friends_who_are_present_online_and_in_it() {
        let now = Instant::now();
        let mut peer_rooms = HashMap::new();
        peer_rooms.insert("a".to_string(), vec!["table-1".to_string()]);
        peer_rooms.insert("b".to_string(), vec!["table-1".to_string()]);
        peer_rooms.insert("c".to_string(), vec!["table-1".to_string()]);
        peer_rooms.insert("d".to_string(), vec!["table-2".to_string()]);
        let mut seen = HashMap::new();
        for p in ["a", "b", "c", "d"] {
            seen.insert(p.to_string(), PresenceEntry { at: now });
        }
        // `c` went quiet two minutes ago; `b` is offline; `a` is a stranger.
        seen.insert(
            "c".to_string(),
            PresenceEntry {
                at: now - PRESENCE_TTL - Duration::from_secs(1),
            },
        );
        let friends = vec!["b".to_string(), "c".to_string(), "d".to_string()];
        let online: HashSet<String> = ["a", "c", "d"].iter().map(|s| s.to_string()).collect();

        let got = targets_in_room(&peer_rooms, &seen, "table-1", &friends, &online, now);
        assert!(got.is_empty(), "b offline, c stale, a not a friend: {got:?}");

        let online: HashSet<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
        let got = targets_in_room(&peer_rooms, &seen, "table-1", &friends, &online, now);
        assert_eq!(got, vec!["b".to_string()]);
    }

    #[test]
    fn budgets_are_per_second_and_per_key() {
        let mut bucket = HashMap::new();
        let now = Instant::now();
        for i in 0..MAX_FRAMES_PER_SEC {
            assert!(take(&mut bucket, ("x".into(), "r".into()), MAX_FRAMES_PER_SEC, now), "frame {i}");
        }
        assert!(!take(&mut bucket, ("x".into(), "r".into()), MAX_FRAMES_PER_SEC, now));
        // Another room has its own budget.
        assert!(take(&mut bucket, ("x".into(), "r2".into()), MAX_FRAMES_PER_SEC, now));
        // A second later the window resets.
        assert!(take(
            &mut bucket,
            ("x".into(), "r".into()),
            MAX_FRAMES_PER_SEC,
            now + Duration::from_secs(1)
        ));
    }

    #[test]
    fn room_names_are_boring_on_purpose() {
        let fx = fixture("names");
        let long = "x".repeat(65);
        for (tag, room) in [
            ("upper", "Table-1".to_string()),
            ("path", "../x".to_string()),
            ("space", "a b".to_string()),
            ("empty", String::new()),
            ("long", long),
        ] {
            let id = format!("cc.{tag}");
            let dir = fx.root.join(&id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("manifest.json"),
                format!(
                    r#"{{"manifest_version":2,"id":"{id}","name":"N","version":"1.0.0",
                        "views":[{{"id":"main","title":"N","container":"sidebar","entry":"p.html"}}],
                        "permissions":["access:network"],
                        "realtime":{{"rooms":["{room}"]}}}}"#
                ),
            )
            .unwrap();
            std::fs::write(dir.join("p.html"), "<html></html>").unwrap();
        }
        let list = scan_at(&fx.db, &fx.root);
        for e in &list {
            assert_eq!(e.state, "fault", "`{}` accepted a bad room: {:?}", e.id, e.realtime);
        }
    }
}
