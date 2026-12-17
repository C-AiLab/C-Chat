// Network module for P2P communication (Iroh transport)
//
// The transport stack is Iroh (QUIC + n0 relay + Pkarr/DNS discovery + mDNS):
// - Endpoint: builder(presets::N0).secret_key(..).bind() — n0 relays, Pkarr
//   publishing + resolution, DNS address lookup and mDNS LAN discovery.
// - Router: one accept loop that multiplexes three ALPNs:
//     /cchat/msg/1.0.0  → the WireRequest JSON protocol (this file)
//     /iroh-bytes/4     → iroh-blobs BlobsProtocol (Phase 3 file transfer)
//     /iroh-gossip/1    → iroh-gossip (group topics, replaces GossipSub)
// - Direct messaging / friend flow / files travel as length-prefixed JSON
//   frames, one bidirectional stream per request (the stream correlates
//   request and response, so no request ids are needed).
// - Group messaging uses gossip topics named `cchat-g2-*`; every group
//   payload stays signed by the sender's ed25519 identity key (iroh-gossip
//   does not carry an original author, so authenticity comes from the
//   signature alone — stronger than the old gossip `source` check).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use bytes::Bytes;
use futures::StreamExt;
use iroh::endpoint::presets;
use iroh::endpoint::{Connection, Incoming, IncomingAddr, SendStream, VarInt};
use iroh::protocol::{IncomingFilterOutcome, ProtocolHandler, Router};
use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, TransportAddr, Watcher,
};
use iroh_blobs::store::mem::MemStore;
use iroh_blobs::BlobsProtocol;
use iroh_gossip::api::{Event as GossipEvent, GossipSender};
use iroh_gossip::{Gossip, TopicId};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::Runtime;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, error, info, warn};
use x25519_dalek::PublicKey;

use crate::{events, files, friends, groups, messaging, AppState};

/// ALPN for the C-Chat direct-messaging protocol.
pub const ALPN: &[u8] = b"/cchat/msg/1.0.0";
const MAX_FRAME: usize = 4 * 1024 * 1024;
/// iroh-gossip's default per-message cap (4096) is far too small for group
/// chat; raise it back to the old GossipSub limit.
const MAX_GOSSIP_SIZE: usize = 2 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);
/// QUIC application close code sent when privacy mode refuses a relayed
/// inbound connection (0x43505256 is ASCII "CPRV").
const PRIVACY_REJECT_CODE: u32 = 0x4350_5256;
/// Human-readable reason that accompanies [`PRIVACY_REJECT_CODE`].
const PRIVACY_REJECT_REASON: &[u8] = b"privacy mode: relayed connection refused";
/// Sentinel returned to callers when a peer's privacy guard refused our
/// relayed connection. The frontend maps it to a dedicated explanation.
pub const PRIVACY_REJECTED: &str = "privacy_rejected";

/// P2-2: how long the status watcher stays amber ("connecting") after the
/// endpoint binds before an un-discovered relay flips the lamp to offline.
const NET_CONNECT_GRACE: Duration = Duration::from_secs(20);

// ---------------------------------------------------------------------------
// Wire protocol types
// ---------------------------------------------------------------------------

/// Public profile exchanged between peers.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Profile {
    pub username: String,
    pub avatar_type: String,
    pub avatar_data: String,
    /// ed25519 public key (base64) — used for the safety code
    pub ed_pub: String,
    /// x25519 public key (base64) — used for E2E session key exchange
    pub x_pub: String,
}

/// Decrypted chat payload (inside `Encrypted` requests).
#[derive(Serialize, Deserialize, Clone)]
pub struct ChatPayload {
    pub chat_id: String,
    pub chat_type: String,     // "direct" | "group"
    pub content_type: String,  // "text" | "image" | "file" | "recall"
    pub content: String,
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default)]
    pub file_size: Option<u64>,
    #[serde(default)]
    pub thumbnail: Option<String>,
    pub sender_peer_id: String,
    pub sender_username: String,
    pub timestamp: String,
    /// Stable UUID of the carried message — the recall target locator and
    /// the redelivery dedupe key. Empty for payloads from older clients;
    /// for `content_type = "recall"` this is the recall's own fresh id
    /// (the target rides inside the JSON body instead).
    #[serde(default)]
    pub msg_id: String,
    /// `metadata.mentions`: @-mentioned Peer IDs (canonical hex) and/or the
    /// "all" sentinel (@所有人). Empty for older clients — receiving side
    /// then falls back to plain rendering without highlight/priority notify.
    /// `skip_serializing_if` keeps the canonical bytes identical to older
    /// clients while the array is empty (signature stays cross-compatible).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
    /// Who drafted the message when it was not typed by the sender:
    /// `None`/absent = the human, `"assistant"`, `"ext:<id>"`.
    /// Absent on the wire for ordinary messages, so older clients see the
    /// exact same bytes they always did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// Quoted reply snapshot; absent on the wire for ordinary messages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<crate::messaging::ReplyRef>,
}

/// Inner requests, always E2E encrypted between friends.
#[derive(Serialize, Deserialize, Clone)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum InnerRequest {
    Chat {
        msg: ChatPayload,
    },
    FileOffer {
        transfer_id: String,
        name: String,
        size: u64,
        /// base64 PNG thumbnail data URL for image offers, so the receiver can
        /// render a preview before downloading.
        #[serde(default)]
        thumbnail: Option<String>,
    },
    FileChunk {
        transfer_id: String,
        seq: u32,
        /// base64 chunk bytes
        data: String,
        last: bool,
    },
    /// Receiver -> sender: the recipient decided whether to download (accept)
    /// or decline the offered file. This lets the sender proceed or abort.
    FileDecision {
        transfer_id: String,
        accept: bool,
    },
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum InnerResponse {
    Ack,
    FileAccepted,
    FileDeclined,
}

/// Top-level request on the wire. Profile exchange is cleartext (it only
/// carries public profile data and is required to bootstrap key exchange);
/// all content travels inside `Encrypted`.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum WireRequest {
    Hello(Profile),
    FriendRequest(Profile),
    FriendAccept(Profile),
    FriendReject,
    /// The sender removed us as a friend. On receipt we drop the matching
    /// friend record and notify the UI ("the other party removed you").
    FriendRemove,
    Encrypted { ciphertext: String },
    // --- Group v2 unicast (fire-and-forget unless noted) -----------------
    /// Newcomer -> a specific member: direct join handshake using the peer id
    /// embedded in an invite link (skips the gossip rendezvous topic).
    GroupJoinHello { code: String },
    /// Member -> newcomer: group secret, full signed op history, history msgs.
    GroupJoinOffer { code: String, secret_b64: String, ops: Vec<String>, history: Vec<String> },
    /// Receiver -> sender: delivery receipt for a group message.
    GroupReceipt { topic: String, msg_id: String },
    /// Ask a peer for the group's signed op history (roster catch-up).
    GroupRosterRequest { topic: String },
    /// Answer to GroupRosterRequest, pushed back as a plain request.
    GroupRosterPush { topic: String, ops: Vec<String> },
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum WireResponse {
    Ack,
    Hello(Profile),
    Encrypted { ciphertext: String },
}

/// Group message payload published on a gossip topic (encrypted with the
/// group message key). Every payload is signed by the sender's identity key.
#[derive(Serialize, Deserialize, Clone)]
pub struct GroupPayload {
    pub group_name: String,
    pub content_type: String,
    pub content: String,
    pub sender_peer_id: String,
    pub sender_username: String,
    pub avatar_type: String,
    pub avatar_data: String,
    pub timestamp: String,
    #[serde(default)]
    pub msg_id: String,
    /// Sender's applied roster op count, used to trigger roster catch-up.
    #[serde(default)]
    pub roster_version: i64,
    /// `metadata.mentions` — @-mentioned Peer IDs and/or the "all" sentinel.
    /// Signed like every other field (part of the canonical payload);
    /// `skip_serializing_if` keeps the signed bytes identical to older
    /// clients while empty (cross-version signature compatibility).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
    /// Quoted reply snapshot (signed like every other field; skipped when None).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<crate::messaging::ReplyRef>,
    /// ed25519 signature (base64) over the canonical payload with this
    /// field set to the empty string.
    #[serde(default)]
    pub signature: String,
}

/// File metadata carried inside a group message payload whose content_type is
/// "file" or "image". The bytes are NOT broadcast; members pull them from the
/// sender on demand over the existing encrypted chunk protocol.
#[derive(Serialize, Deserialize, Clone)]
pub struct GroupFileMeta {
    pub transfer_id: String,
    pub name: String,
    pub size: u64,
    #[serde(default)]
    pub thumbnail: Option<String>,
}

/// Envelope for everything published on a group v2 topic.
/// k = 0: chat payload encrypted with the message key.
/// k = 1: signed RosterOp JSON encrypted with the op key.
#[derive(Serialize, Deserialize, Clone)]
pub struct GroupEnvelope {
    pub k: u8,
    pub ct: String,
}

/// Plain-text hello published on a join rendezvous topic by a prospective
/// member; listening members answer with a unicast GroupJoinOffer.
#[derive(Serialize, Deserialize, Clone)]
pub struct JoinHello {
    pub peer_id: String,
    pub username: String,
}

/// Pending join handshakes keyed by invite code (completed by GroupJoinOffer).
pub struct JoinOfferData {
    pub secret_b64: String,
    pub ops: Vec<String>,
    pub history: Vec<String>,
}

// ---------------------------------------------------------------------------
// Peer identity helpers
//
// The canonical peer identifier is an Iroh node id: 64 lowercase hex chars of
// the ed25519 public key. Legacy libp2p base58btc peer ids (identity
// multihash wrapping a protobuf-encoded ed25519 key) are still decoded so old
// data / invites keep working.
// ---------------------------------------------------------------------------

/// Decode a base58btc string into its byte representation (libp2p style).
fn base58_decode(input: &str) -> Option<Vec<u8>> {
    const ALPHABET: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    let mut digits: Vec<u8> = Vec::new(); // big-endian base-256
    for c in input.bytes() {
        let idx = ALPHABET.iter().position(|&a| a == c)?;
        let mut carry = idx as u32;
        let mut i = digits.len();
        while i > 0 {
            i -= 1;
            let v = digits[i] as u32 * 58 + carry;
            digits[i] = (v & 0xff) as u8;
            carry = v >> 8;
        }
        while carry > 0 {
            digits.insert(0, (carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    // Leading '1's encode leading zero bytes.
    let zeros = input.bytes().take_while(|&b| b == b'1').count();
    let mut out = vec![0u8; zeros];
    out.extend(digits);
    Some(out)
}

/// Extract the ed25519 public key embedded in a libp2p identity multihash
/// (`0x00 <len> <protobuf PublicKey>`).
fn ed_pubkey_from_multihash(raw: &[u8]) -> Option<[u8; 32]> {
    if raw.len() < 2 || raw[0] != 0x00 {
        return None;
    }
    let size = raw[1] as usize;
    if raw.len() < 2 + size {
        return None;
    }
    let pk = &raw[2..2 + size];
    // Minimal protobuf scan for field 2 (Data) as length-delimited bytes.
    let mut i = 0;
    let mut data: Option<&[u8]> = None;
    while i < pk.len() {
        let byte = pk[i];
        let field = byte >> 3;
        let wire = byte & 0x07;
        i += 1;
        if field == 2 && wire == 2 {
            let mut len = 0usize;
            let mut shift = 0;
            loop {
                let b = *pk.get(i)?;
                i += 1;
                len |= ((b & 0x7f) as usize) << shift;
                if b & 0x80 == 0 {
                    break;
                }
                shift += 7;
            }
            if i + len > pk.len() {
                return None;
            }
            data = Some(&pk[i..i + len]);
            break;
        } else if wire == 2 {
            let mut skip = 0usize;
            let mut shift = 0;
            loop {
                let b = *pk.get(i)?;
                i += 1;
                skip |= ((b & 0x7f) as usize) << shift;
                if b & 0x80 == 0 {
                    break;
                }
                shift += 7;
            }
            i += skip;
        } else if wire == 0 {
            loop {
                let b = *pk.get(i)?;
                i += 1;
                if b & 0x80 == 0 {
                    break;
                }
            }
        } else {
            return None;
        }
    }
    let data = data?;
    if data.len() != 32 {
        return None;
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(data);
    Some(arr)
}

/// Extract the ed25519 public key from either an Iroh hex node id or a legacy
/// libp2p base58btc peer id.
pub fn ed25519_pubkey_from_peer_str(peer: &str) -> Option<[u8; 32]> {
    if peer.len() == 64 {
        if let Ok(b) = hex::decode(peer) {
            if b.len() == 32 {
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&b);
                return Some(arr);
            }
        }
    }
    let raw = base58_decode(peer)?;
    ed_pubkey_from_multihash(&raw)
}

/// Normalize any peer id spelling to the canonical Iroh hex node id.
pub fn canonical_hex(peer: &str) -> Option<String> {
    let key = ed25519_pubkey_from_peer_str(peer)?;
    EndpointId::from_bytes(&key).ok().map(|id| id.to_string())
}

fn node_id_from_str(s: &str) -> Option<EndpointId> {
    if s.len() != 64 {
        return None;
    }
    let b = hex::decode(s).ok()?;
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&b);
    EndpointId::from_bytes(&arr).ok()
}

/// Derive a deterministic Iroh hex node id from an ed25519 secret key
/// (for tests/UI).
#[allow(dead_code)]
pub fn peer_id_from_ed_secret(secret: &[u8; 32]) -> String {
    let sk = iroh::SecretKey::from_bytes(secret);
    sk.public().to_string()
}

#[allow(dead_code)]
pub fn x_pub_b64(key: &PublicKey) -> String {
    B64.encode(key.as_bytes())
}

// ---------------------------------------------------------------------------
// JSON length-prefixed frame codec
// ---------------------------------------------------------------------------

async fn read_frame<T: AsyncRead + Unpin, D: DeserializeOwned>(io: &mut T) -> std::io::Result<D> {
    let mut len_buf = [0u8; 4];
    io.read_exact(&mut len_buf).await?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "frame size out of bounds"));
    }
    let mut buf = vec![0u8; len];
    io.read_exact(&mut buf).await?;
    serde_json::from_slice(&buf).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

async fn write_frame<T: AsyncWrite + Unpin, S: Serialize>(io: &mut T, value: &S) -> std::io::Result<()> {
    let buf = serde_json::to_vec(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    if buf.len() > MAX_FRAME {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "frame too large"));
    }
    io.write_all(&(buf.len() as u32).to_be_bytes()).await?;
    io.write_all(&buf).await
}

// ---------------------------------------------------------------------------
// Commands sent from the app into the network loop
// ---------------------------------------------------------------------------

pub type ResponseSender = oneshot::Sender<anyhow::Result<WireResponse>>;

pub enum NetCommand {
    /// Send a request to a peer; optionally await the response. The peer may
    /// be an Iroh hex node id or a legacy libp2p base58 peer id.
    SendRequest {
        peer: String,
        req: WireRequest,
        reply: Option<ResponseSender>,
    },
    /// Dial a peer by id (address resolution via PKarr/DNS/mDNS + known addrs).
    DialPeer { peer: String },
    /// Queue a request to be delivered once the peer connects, then dial it.
    DeliverOnConnect { peer: String, req: WireRequest },
    /// Recall interception: physically drop a STILL-QUEUED encrypted chat
    /// message for `peer` (matched by its local row id) from the live
    /// deliver-on-connect queue, so the peer never receives it at all.
    /// `reply` reports whether a queued entry was actually removed.
    CancelQueuedChat {
        peer: String,
        msg_row_id: i64,
        reply: oneshot::Sender<bool>,
    },
    /// Publish encrypted data on a group gossip topic. When `reply` is set the
    /// network loop confirms whether the broadcast was accepted by the topic.
    Publish { topic: String, data: Vec<u8>, reply: Option<oneshot::Sender<Result<(), String>>> },
    Subscribe { topic: String },
    Unsubscribe { topic: String },
    /// Send Hello to all currently connected peers (called after login).
    BroadcastHello,
    /// Stop the network loop and fully release its endpoints (ports). The
    /// reply fires only after the router/endpoint teardown completed, so a
    /// new endpoint can safely bind right after. Used by account switching.
    Shutdown { reply: oneshot::Sender<()> },
}

// ---------------------------------------------------------------------------
// Network runtime
// ---------------------------------------------------------------------------

/// Lifecycle hub for the connection/queue/gossip state of the network layer.
struct Hub<R: Runtime> {
    state: Arc<AppState>,
    app: tauri::AppHandle<R>,
    endpoint: Endpoint,
    gossip: Gossip,
    /// Startup snapshot of the inbound privacy policy. Relayed connections are
    /// refused unless they arrive via the configured private relay.
    privacy_guard: PrivacyGuard,
    /// One cchat connection per canonical peer id.
    conns: Arc<Mutex<HashMap<String, Connection>>>,
    /// Fire-and-forget requests awaiting the peer to come online.
    queued: Arc<Mutex<HashMap<String, Vec<WireRequest>>>>,
    /// Gossip senders per subscribed topic.
    topics: Arc<Mutex<HashMap<String, GossipSender>>>,
    /// Receiver task handles per subscribed topic.
    receivers: Arc<Mutex<HashMap<String, tokio::task::JoinHandle<()>>>>,
}

/// Why an outbound connection could not be established.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConnectFailure {
    /// Peer offline, timed out, or another ordinary transport failure.
    Unreachable,
    /// The peer refused a relayed connection because its privacy mode forbids
    /// relays (or only permits a different private relay).
    PrivacyRejected,
}

impl<R: Runtime> Clone for Hub<R> {
    fn clone(&self) -> Self {
        Hub {
            state: self.state.clone(),
            app: self.app.clone(),
            endpoint: self.endpoint.clone(),
            gossip: self.gossip.clone(),
            privacy_guard: self.privacy_guard.clone(),
            conns: self.conns.clone(),
            queued: self.queued.clone(),
            topics: self.topics.clone(),
            receivers: self.receivers.clone(),
        }
    }
}

impl<R: Runtime> Hub<R> {
    /// Reuse a previously learned EndpointAddr for the peer (IP + relay addrs
    /// persisted when the peers were last connected); otherwise fall back to a
    /// bare id, resolvable via PKarr/DNS/mDNS.
    fn known_addr(&self, peer: &str, node: EndpointId) -> EndpointAddr {
        for (peer_str, addr_str) in self.state.db.load_all_known_addresses() {
            if peer_str == peer {
                if let Ok(addr) = serde_json::from_str::<EndpointAddr>(&addr_str) {
                    if addr.id == node {
                        return addr;
                    }
                }
            }
        }
        EndpointAddr::new(node)
    }

    /// Read one request/response pair per bi-stream until the connection dies.
    /// One independent loop per connection (inbound task = router handler for
    /// the incoming side; spawned task here for the outgoing side).
    fn spawn_accept_loop(&self, peer: String, conn: Connection) {
        let hub = self.clone();
        tokio::spawn(async move {
            loop {
                let (mut send, mut recv) = match conn.accept_bi().await {
                    Ok(ok) => ok,
                    Err(_) => break,
                };
                match read_frame::<_, WireRequest>(&mut recv).await {
                    Ok(request) => {
                        handle_inbound_request(&hub, &peer, request, &mut send).await;
                    }
                    Err(_) => debug!(peer = %peer, "dropping undecodable request frame"),
                }
                let _ = send.finish();
            }
        });
    }

    /// Connect to a canonical peer id, establishing a cchat connection.
    /// Returns the connection once the cchat ALPN is usable.
    async fn ensure_connection(&self, peer: &str) -> Result<Connection, ConnectFailure> {
        if let Some(c) = self.conns.lock().expect("conns mutex").get(peer).cloned() {
            return Ok(c);
        }
        let node = node_id_from_str(peer).ok_or(ConnectFailure::Unreachable)?;
        let addr = self.known_addr(peer, node);
        let conn = match tokio::time::timeout(CONNECT_TIMEOUT, self.endpoint.connect(addr, ALPN)).await {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                if is_privacy_rejection(&e) {
                    warn!(peer, error = %e, "Peer refused the connection due to privacy mode");
                    return Err(ConnectFailure::PrivacyRejected);
                }
                debug!(peer, error = %e, "connect failed");
                self.note_connect_failure(peer);
                return Err(ConnectFailure::Unreachable);
            }
            Err(_) => {
                debug!(peer, "connect timed out");
                self.note_connect_failure(peer);
                return Err(ConnectFailure::Unreachable);
            }
        };
        self.attach_connection(peer, conn.clone()).await;
        Ok(conn)
    }

    /// A dial failed. Only a peer that was reachable earlier in this session is
    /// marked red: a friend who simply has the app closed was never "failed",
    /// they are offline, and painting them red would blame them for it.
    fn note_connect_failure(&self, peer: &str) {
        if self.state.was_live(peer) && self.state.set_link(peer.to_string(), Some(LinkKind::Failed)) {
            events::emit_event(&self.app, events::PEER_LINK, &peer.to_string());
        }
    }

    /// Surface a privacy refusal to the GUI once per explicit send attempt.
    /// Background redials intentionally stay quiet so a queued message does not
    /// toast every 30 seconds.
    fn notify_privacy_rejection(&self, peer: &str) {
        events::emit_event(&self.app, events::PRIVACY_REJECTED, &peer.to_string());
    }

    /// Register a live cchat connection: mark online, introduce ourselves,
    /// flush queued requests and watch for closure. Idempotent per peer.
    async fn attach_connection(&self, peer: &str, conn: Connection) {
        {
            let mut conns = self.conns.lock().expect("conns mutex");
            if conns.contains_key(peer) {
                return;
            }
            conns.insert(peer.to_string(), conn.clone());
        }
        // Serve inbound requests on this connection. Called for both inbound
        // (remote-dialed) and outbound (local-dialed) connections, because
        // Router::accept only yields remote-initiated connections: a peer may
        // open a new bi-stream back to us at any time, so the accept loop must
        // run on every cchat connection we hold.
        self.spawn_accept_loop(peer.to_string(), conn.clone());
        self.state.set_online(peer.to_string(), true);
        self.state.mark_live(peer);
        self.state.set_link(peer.to_string(), Some(link_kind(&conn)));
        events::emit_event(&self.app, events::PEER_ONLINE, &peer.to_string());
        events::emit_event(&self.app, events::PEER_LINK, &peer.to_string());
        // Hole punching finishes after the handshake: keep re-reading the path
        // set and tell the GUI when the verdict changes (relay → direct).
        {
            let hub = self.clone();
            let peer = peer.to_string();
            let conn = conn.clone();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
                        _ = conn.closed() => break,
                    }
                    let kind = link_kind(&conn);
                    if hub.state.set_link(peer.clone(), Some(kind)) {
                        events::emit_event(&hub.app, events::PEER_LINK, &peer);
                    }
                }
            });
        }
        // Introduce ourselves.
        if let Some(profile) = self.state.own_profile() {
            self.spawn_send(peer.to_string(), WireRequest::Hello(profile));
        }
        self.flush_queued(peer);
        // Persist the peer's current addresses for future cold-start dials.
        let node = node_id_from_str(peer);
        let st = self.state.clone();
        let endpoint = self.endpoint.clone();
        let peer_owned = peer.to_string();
        tokio::spawn(async move {
            let Some(node) = node else { return };
            if let Some(info) = endpoint.remote_info(node).await {
                let addr = EndpointAddr::from_parts(info.id(), info.into_addrs().map(|a| a.into_addr()));
                if !addr.is_empty() {
                    if let Ok(json) = serde_json::to_string(&addr) {
                        st.db.save_peer_address(&peer_owned, &json, "iroh");
                    }
                }
            }
        });
        // Roster anti-entropy: when a group member (re)connects, share our op
        // log for every shared group immediately, so a member that was offline
        // while rosters changed converges promptly instead of waiting for the
        // periodic sync. Idempotent at receivers.
        let member_of: Vec<i64> = groups::get_groups(&self.state.db)
            .into_iter()
            .filter(|g| !g.disbanded && groups::role_of(&self.state.db, g.id, peer).is_some())
            .map(|g| g.id)
            .collect();
        for gid in member_of {
            let hub = self.clone();
            tokio::spawn(async move {
                hub.publish_group_op_log(gid);
            });
        }
        // Closed watcher: transitions the peer to offline once the last cchat
        // connection goes away.
        let hub = self.clone();
        let peer_k = peer.to_string();
        tokio::spawn(async move {
            let _ = conn.closed().await;
            if hub.conns.lock().expect("conns mutex").remove(&peer_k).is_some() {
                hub.state.set_online(peer_k.clone(), false);
                hub.state.set_link(peer_k.clone(), None);
                events::emit_event(&hub.app, events::PEER_OFFLINE, &peer_k);
                events::emit_event(&hub.app, events::PEER_LINK, &peer_k);
            }
        });
    }

    /// Track a fire-and-forget request as queued, persist it and dial later.
    fn queue_and_dial(&self, peer: String, req: WireRequest) {
        if let Ok(json) = serde_json::to_string(&req) {
            // Persisted pending deliveries only need the local row id.
            let row_id = queued_chat_msg_id(&self.state, &json).map(|(id, _)| id);
            self.state.db.save_pending_delivery(&peer, &json, row_id);
        }
        self.queued
            .lock()
            .expect("queued mutex")
            .entry(peer.clone())
            .or_default()
            .push(req);
        let hub = self.clone();
        tokio::spawn(async move {
            if let Err(failure) = hub.ensure_connection(&peer).await {
                if failure == ConnectFailure::PrivacyRejected {
                    hub.notify_privacy_rejection(&peer);
                }
            }
        });
    }

    /// Deliver every queued request for a peer (called on connect).
    fn flush_queued(&self, peer: &str) {
        let reqs = self.queued.lock().expect("queued mutex").remove(peer);
        let Some(reqs) = reqs else { return };
        self.state.db.clear_pending_deliveries_for(peer);
        for req in reqs {
            self.spawn_send(peer.to_string(), req);
        }
    }

    /// Recall interception: physically drop a still-queued encrypted chat
    /// message for `peer` (matched via its local row id) from the in-memory
    /// deliver-on-connect queue. Returns true when an entry was removed.
    /// The persisted `pending_deliveries` row is deleted by the caller (the
    /// DB handle is shared); this covers the live queue.
    fn cancel_queued_chat(&self, peer: &str, msg_row_id: i64) -> bool {
        let mut removed = false;
        if let Some(reqs) = self.queued.lock().expect("queued mutex").get_mut(peer) {
            reqs.retain(|req| {
                let hit = match req {
                    WireRequest::Encrypted { ciphertext } => {
                        queued_chat_msg_id(&self.state, ciphertext)
                            .is_some_and(|(id, _)| id == msg_row_id)
                    }
                    _ => false,
                };
                if hit {
                    removed = true;
                }
                !hit
            });
        }
        removed
    }

    /// Fire-and-forget send on a background task.
    fn spawn_send(&self, peer: String, req: WireRequest) {
        let hub = self.clone();
        tokio::spawn(async move {
            hub.send_req(peer, req, None).await;
        });
    }

    /// Core outbound path: resolve the connection (connecting if needed and a
    /// reply is awaited), write a request frame, read the response and either
    /// resolve the oneshot or run the fire-and-forget handler.
    async fn send_req(&self, peer: String, req: WireRequest, reply: Option<ResponseSender>) {
        let existing = self.conns.lock().expect("conns mutex").get(&peer).cloned();
        let conn = match existing {
            Some(c) => c,
            None => {
                if reply.is_some() {
                    match self.ensure_connection(&peer).await {
                        Ok(c) => c,
                        Err(failure) => {
                            if failure == ConnectFailure::PrivacyRejected {
                                self.notify_privacy_rejection(&peer);
                                if let Some(tx) = reply {
                                    let _ = tx.send(Err(anyhow::Error::msg(PRIVACY_REJECTED)));
                                }
                            } else {
                                events::emit_event(&self.app, events::CONNECT_FAILED, &peer);
                                if let Some(tx) = reply {
                                    let _ = tx.send(Err(anyhow::anyhow!("peer not connected")));
                                }
                            }
                            return;
                        }
                    }
                } else {
                    self.queue_and_dial(peer, req);
                    return;
                }
            }
        };
        // Handing the chat message to the transport counts as delivered.
        // Returns the chat message UUID when the frame was an encrypted chat
        // message — used to patch its telemetry record (transport, latency).
        let telem_uuid = self.mark_chat_sent_if_encrypted(&req);
        if let (Some(uuid), Some(node)) = (&telem_uuid, node_id_from_str(&peer)) {
            let transport =
                crate::telemetry::transport_of(&self.endpoint, &node).await;
            self.state.telemetry.set_transport(uuid, transport);
        }
        // Telemetry: write→ack round trip starts when the frame goes out.
        let t_wire = std::time::Instant::now();
        let (mut send, mut recv) = match conn.open_bi().await {
            Ok(ok) => ok,
            Err(e) => {
                warn!(peer = %peer, error = %e, "open_bi failed");
                if is_privacy_close(&e) {
                    self.notify_privacy_rejection(&peer);
                    if let Some(tx) = reply {
                        let _ = tx.send(Err(anyhow::Error::msg(PRIVACY_REJECTED)));
                    }
                } else if let Some(tx) = reply {
                    let _ = tx.send(Err(anyhow::anyhow!("request failed: {e}")));
                }
                return;
            }
        };
        if let Err(e) = write_frame(&mut send, &req).await {
            warn!(peer = %peer, error = %e, "failed to write request frame");
            if conn.close_reason().as_ref().is_some_and(is_privacy_close) {
                self.notify_privacy_rejection(&peer);
                if let Some(tx) = reply {
                    let _ = tx.send(Err(anyhow::Error::msg(PRIVACY_REJECTED)));
                }
            } else if let Some(tx) = reply {
                let _ = tx.send(Err(anyhow::anyhow!("request failed: {e}")));
            }
            return;
        }
        let _ = send.finish();
        let resp = tokio::time::timeout(RESPONSE_TIMEOUT, read_frame::<_, WireResponse>(&mut recv)).await;
        let response = match resp {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                warn!(peer = %peer, error = %e, "response read failed");
                if conn.close_reason().as_ref().is_some_and(is_privacy_close) {
                    self.notify_privacy_rejection(&peer);
                    if let Some(tx) = reply {
                        let _ = tx.send(Err(anyhow::Error::msg(PRIVACY_REJECTED)));
                    }
                } else if let Some(tx) = reply {
                    let _ = tx.send(Err(anyhow::anyhow!("request failed: {e}")));
                }
                return;
            }
            Err(_) => {
                warn!(peer = %peer, "response timed out");
                if let Some(tx) = reply {
                    let _ = tx.send(Err(anyhow::anyhow!("request failed: response timed out")));
                }
                return;
            }
        };
        match reply {
            Some(tx) => {
                let _ = tx.send(Ok(response));
            }
            None => {
                // Telemetry: the response ack closes the write→ack window.
                if let Some(uuid) = &telem_uuid {
                    self.state
                        .telemetry
                        .set_latency(uuid, t_wire.elapsed().as_millis() as u64);
                }
                handle_fire_forget_response(&self.state, &self.app, &peer, response);
            }
        }
    }

    /// Join and subscribe to a gossip topic. Bootstrap peers come from live
    /// connections, accepted friends and (for group topics) the local roster.
    async fn subscribe_topic(&self, topic: &str) {
        if self.topics.lock().expect("topics mutex").contains_key(topic) {
            return;
        }
        let digest: [u8; 32] = Sha256::digest(topic.as_bytes()).into();
        let topic_id = TopicId::from_bytes(digest);
        let bootstrap = self.bootstrap_for(topic);
        let sub = self.gossip.subscribe(topic_id, bootstrap).await;
        let sub = match sub {
            Ok(t) => t,
            Err(e) => {
                warn!(topic, error = %e, "gossip subscribe failed");
                return;
            }
        };
        let (sender, receiver) = sub.split();
        self.topics
            .lock()
            .expect("topics mutex")
            .insert(topic.to_string(), sender);
        let hub = self.clone();
        let topic_owned = topic.to_string();
        let handle = tokio::spawn(async move {
            let mut rx = receiver;
            loop {
                match rx.next().await {
                    Some(Ok(GossipEvent::Received(msg))) => {
                        handle_gossip_message(&hub, &topic_owned, &msg.content);
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => {
                        warn!(topic = %topic_owned, error = %e, "gossip receiver error");
                        break;
                    }
                    None => break,
                }
            }
        });
        self.receivers
            .lock()
            .expect("receivers mutex")
            .insert(topic.to_string(), handle);
    }

    fn unsubscribe_topic(&self, topic: &str) {
        if let Some(handle) = self.receivers.lock().expect("receivers mutex").remove(topic) {
            handle.abort();
        }
        self.topics.lock().expect("topics mutex").remove(topic);
    }

    /// Anti-entropy: re-broadcast the full applied op log of one of our groups
    /// to its topic, so members that missed any op (offline window or a dropped
    /// gossip broadcast) can converge. Recipents dedupe via `apply_op`'s op_id
    /// check; replaying our own log is a no-op locally.
    fn publish_group_op_log(&self, group_id: i64) {
        let state = &self.state;
        if groups::role_of(&state.db, group_id, &state.peer_id_str).is_none() {
            return; // not a member of this group — nothing to announce
        }
        let Some(group) = groups::get_group(&state.db, group_id).filter(|g| !g.disbanded) else {
            return;
        };
        let Some(secret) = groups::group_secret(&state.db, group_id) else {
            return;
        };
        if secret.len() != 32 {
            return;
        }
        let mut s = [0u8; 32];
        s.copy_from_slice(&secret);
        let (_msg_key, op_key) = groups::derive_keys(&s);
        let ops = groups::all_ops(&state.db, group_id);
        if ops.is_empty() {
            return;
        }
        messaging::publish_group_ops_json(state, &group.topic, &op_key, &ops);
    }

    /// Initial bootstrap endpoint ids for a gossip topic.
    fn bootstrap_for(&self, topic: &str) -> Vec<EndpointId> {
        let mut ids: HashSet<EndpointId> = HashSet::new();
        for peer in self.conns.lock().expect("conns mutex").keys() {
            if let Some(id) = node_id_from_str(peer) {
                ids.insert(id);
            }
        }
        for f in friends::get_friends(&self.state.db) {
            if f.is_accepted {
                if let Some(id) = canonical_hex(&f.peer_id).and_then(|h| node_id_from_str(&h)) {
                    ids.insert(id);
                }
            }
        }
        if let Some(gid) = groups::group_id_by_topic(&self.state.db, topic) {
            for m in groups::get_members(&self.state.db, gid) {
                if let Some(id) = canonical_hex(&m.peer_id).and_then(|h| node_id_from_str(&h)) {
                    ids.insert(id);
                }
            }
        }
        // Invite-code rendezvous topics are not tied to a known group yet, so a
        // prospective joiner has no roster to bootstrap from. Fall back to every
        // peer we have ever saved an address for (e.g. a contact who connected
        // before but is not a friend), which lets the handshake form even when
        // the two sides have not been friends.
        if topic.starts_with("cchat-g2-join-") {
            for (peer_str, _addr) in self.state.db.load_all_known_addresses() {
                if let Some(id) = canonical_hex(&peer_str).and_then(|h| node_id_from_str(&h)) {
                    ids.insert(id);
                }
            }
        }
        // A group's roster always includes us; gossip cannot dial ourselves.
        if let Some(own) = node_id_from_str(&self.state.peer_id_str) {
            ids.remove(&own);
        }
        ids.into_iter().collect()
    }

    /// Marks an encrypted chat message as sent. Returns the message UUID
    /// when the frame was a queued chat message (used for telemetry).
    fn mark_chat_sent_if_encrypted(&self, req: &WireRequest) -> Option<String> {
        if let WireRequest::Encrypted { ciphertext } = req {
            if let Some((row_id, msg_uuid)) = queued_chat_msg_id(&self.state, ciphertext) {
                let _ = self.state.db.execute(
                    "UPDATE messages SET is_sent = 1, delivery_state = 'sent' WHERE id = ?1",
                    &[&row_id],
                );
                events::emit_event(
                    &self.app,
                    events::MESSAGE_STATUS,
                    &events::MessageStatus {
                        id: row_id,
                        is_sent: true,
                        delivery_state: Some("sent".into()),
                    },
                );
                return Some(msg_uuid);
            }
        }
        None
    }
}

/// Incoming cchat-protocol connections. One bidir stream per request/response.
struct CchatProtocol<R: Runtime> {
    hub: Arc<Hub<R>>,
}

impl<R: Runtime> std::fmt::Debug for CchatProtocol<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CchatProtocol").finish_non_exhaustive()
    }
}

impl<R: Runtime> ProtocolHandler for CchatProtocol<R> {
    async fn accept(&self, connection: Connection) -> Result<(), iroh::protocol::AcceptError> {
        // Defense in depth: the pre-handshake filter already refuses relayed
        // connections, but a connection may still expose a forbidden relay path
        // by the time the handshake completes. Close it with an application
        // error code so the dialer can show a precise privacy explanation.
        if let Some(relay) = self.hub.privacy_guard.disallowed_relay_path(&connection) {
            warn!(
                peer = %connection.remote_id(),
                relay = %relay,
                "Rejected relayed connection due to privacy mode (post-handshake guard)"
            );
            connection.close(
                VarInt::from_u32(PRIVACY_REJECT_CODE),
                PRIVACY_REJECT_REASON,
            );
            return Ok(());
        }
        let hub = self.hub.clone();
        let peer = connection.remote_id().to_string();
        hub.attach_connection(&peer, connection).await;
        Ok(())
    }

    async fn shutdown(&self) {}
}

async fn handle_command<R: Runtime>(hub: Arc<Hub<R>>, cmd: NetCommand) {
    match cmd {
        NetCommand::SendRequest { peer, req, reply } => {
            let Some(node) = canonical_hex(&peer) else {
                if let Some(tx) = reply {
                    let _ = tx.send(Err(anyhow::anyhow!("invalid peer id")));
                }
                return;
            };
            let h = hub.clone();
            tokio::spawn(async move {
                h.send_req(node, req, reply).await;
            });
        }
        NetCommand::DialPeer { peer } => {
            let Some(node) = canonical_hex(&peer) else { return };
            let h = hub.clone();
            tokio::spawn(async move {
                let _ = h.ensure_connection(&node).await;
            });
        }
        NetCommand::DeliverOnConnect { peer, req } => {
            let Some(node) = canonical_hex(&peer) else { return };
            if hub.conns.lock().expect("conns mutex").contains_key(&node) {
                let h = hub.clone();
                tokio::spawn(async move {
                    h.send_req(node, req, None).await;
                });
            } else {
                hub.queue_and_dial(node, req);
            }
        }
        NetCommand::CancelQueuedChat { peer, msg_row_id, reply } => {
            let Some(node) = canonical_hex(&peer) else {
                let _ = reply.send(false);
                return;
            };
            let removed = hub.cancel_queued_chat(&node, msg_row_id);
            let _ = reply.send(removed);
        }
        NetCommand::Publish { topic, data, reply } => {
            let h = hub.clone();
            tokio::spawn(async move {
                let mut sender = {
                    h.topics.lock().expect("topics mutex").get(&topic).cloned()
                };
                if sender.is_none() {
                    // The topic is not subscribed yet (e.g. raced with Subscribe):
                    // subscribe first, then publish.
                    h.subscribe_topic(&topic).await;
                    sender = h.topics.lock().expect("topics mutex").get(&topic).cloned();
                }
                let result = match sender {
                    Some(sender) => sender
                        .broadcast(Bytes::from(data))
                        .await
                        .map_err(|e| e.to_string()),
                    None => Err("topic unavailable".to_string()),
                };
                if let Err(e) = &result {
                    warn!(topic, error = %e, "gossip publish failed");
                }
                if let Some(tx) = reply {
                    let _ = tx.send(result);
                }
            });
        }
        NetCommand::Subscribe { topic } => {
            let h = hub.clone();
            tokio::spawn(async move {
                h.subscribe_topic(&topic).await;
            });
        }
        NetCommand::Unsubscribe { topic } => {
            hub.unsubscribe_topic(&topic);
        }
        NetCommand::BroadcastHello => {
            let peers: Vec<String> = hub.conns.lock().expect("conns mutex").keys().cloned().collect();
            if let Some(profile) = hub.state.own_profile() {
                for peer in peers {
                    hub.spawn_send(peer, WireRequest::Hello(profile.clone()));
                }
            }
        }
        // Shutdown never reaches `handle_command`: the main loop intercepts
        // it to exit. Keep a defensive no-op arm for exhaustiveness.
        NetCommand::Shutdown { .. } => {}
    }
}

/// Extract the local message id from a queued encrypted chat request so its
/// delivery status can be updated once the queue is flushed.
fn queued_chat_msg_id(state: &Arc<AppState>, ciphertext: &str) -> Option<(i64, String)> {
    let bytes = B64.decode(ciphertext.as_bytes()).ok()?;
    // Try every live session; the one used at queue time is among them.
    let mut plain: Option<Vec<u8>> = None;
    {
        let sessions = state.sessions.lock().ok()?;
        for session in sessions.values() {
            if let Ok(p) = session.decrypt(&bytes) {
                plain = Some(p);
                break;
            }
        }
    }
    let plain = plain?;
    let inner: InnerRequest = serde_json::from_slice(&plain).ok()?;
    let InnerRequest::Chat { msg } = inner else {
        return None;
    };
    let row_id = state
        .db
        .query_row(
            "SELECT id FROM messages
             WHERE chat_id = ?1 AND sender_peer_id = ?2 AND timestamp = ?3 AND is_sent = 0
             ORDER BY id DESC LIMIT 1",
            &[&msg.chat_id, &msg.sender_peer_id, &msg.timestamp],
            |r| r.get(0),
        )
        .ok()?;
    // (row id, stable message UUID) — the UUID keys the telemetry cache.
    Some((row_id, msg.msg_id))
}

/// One-shot notice surfaced to the GUI when a user-configured custom relay
/// could not be used. `reason` is one of `"empty"` | `"invalid"` |
/// `"unreachable"` | `"privacy-invalid"` | `"privacy-unreachable"`.
///
/// The `privacy-*` reasons are special: privacy mode forbids the N0 fallback,
/// so an invalid address disables relays and an unreachable relay simply
/// leaves the endpoint without relay connectivity.
#[derive(Clone, Debug, Serialize)]
pub struct RelayFallbackNotice {
    pub reason: String,
}

/// Persisted privacy-mode flag. Only the literal `"1"` enables it, so a
/// missing setting (fresh install) or any legacy value keeps normal mode.
fn privacy_mode_enabled(db: &crate::db::Database) -> bool {
    crate::user::get_setting(db, "privacy_mode").as_deref() == Some("1")
}

/// Startup snapshot of the inbound relay policy.
///
/// Privacy mode allows direct P2P paths and, at most, the single private relay
/// configured via `relay_addr`. Every inbound relay path that is not that relay
/// (including all N0 relays) is refused before the TLS/ALPN handshake. Normal
/// mode accepts every transport.
#[derive(Clone, Debug)]
struct PrivacyGuard {
    enabled: bool,
    allowed_relay: Option<RelayUrl>,
}

impl PrivacyGuard {
    fn from_db(db: &crate::db::Database) -> Self {
        if !privacy_mode_enabled(db) {
            return Self {
                enabled: false,
                allowed_relay: None,
            };
        }
        Self {
            enabled: true,
            allowed_relay: configured_relay_url(db),
        }
    }

    /// Whether a relay URL may carry inbound traffic for this endpoint.
    fn allows_relay(&self, url: &RelayUrl) -> bool {
        if !self.enabled {
            return true;
        }
        self.allowed_relay
            .as_ref()
            .is_some_and(|allowed| relay_url_matches(allowed, url))
    }

    /// Pre-handshake verdict used by `RouterBuilder::incoming_filter`.
    fn filter_incoming(&self, incoming: &Incoming) -> IncomingFilterOutcome {
        self.verdict(&incoming.remote_addr())
    }

    fn verdict(&self, addr: &IncomingAddr) -> IncomingFilterOutcome {
        if !self.enabled {
            return IncomingFilterOutcome::Accept;
        }
        match addr {
            IncomingAddr::Relay { url, endpoint_id } => {
                if self.allows_relay(url) {
                    debug!(
                        relay = %url,
                        peer = %endpoint_id,
                        "Accepted relayed connection through the configured private relay"
                    );
                    IncomingFilterOutcome::Accept
                } else {
                    warn!(
                        relay = %url,
                        peer = %endpoint_id,
                        allowed_relay = ?self.allowed_relay,
                        "Rejected relayed connection due to privacy mode"
                    );
                    IncomingFilterOutcome::Reject
                }
            }
            // Direct IP paths (LAN or hole-punched P2P) are always allowed.
            _ => IncomingFilterOutcome::Accept,
        }
    }

    /// Defense in depth for connections that still completed a handshake:
    /// return the first relay path that privacy mode forbids.
    fn disallowed_relay_path(&self, conn: &Connection) -> Option<RelayUrl> {
        if !self.enabled {
            return None;
        }
        conn.paths()
            .iter()
            .find_map(|path| self.disallowed_relay_addr(path.remote_addr()).cloned())
    }

    fn disallowed_relay_addr<'a>(&self, addr: &'a TransportAddr) -> Option<&'a RelayUrl> {
        if !self.enabled {
            return None;
        }
        match addr {
            TransportAddr::Relay(url) if !self.allows_relay(url) => Some(url),
            _ => None,
        }
    }
}

/// How a peer is reachable, as the friend list shows it.
///
/// Three states, because that is all the transport can honestly tell us: a
/// connection either has a direct path (hole punch worked), only a relayed one
/// (punch failed, traffic goes through the relay), or it does not exist and the
/// last attempt failed while we know the peer used to be reachable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    Direct,
    Relay,
    Failed,
}

impl LinkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            LinkKind::Direct => "direct",
            LinkKind::Relay => "relay",
            LinkKind::Failed => "failed",
        }
    }
}

/// Path type → verdict. Pure, so the rule is testable without a network.
///
/// Only one question is asked: is there a direct (IP) path right now? A
/// connection that has a direct path is punching through — iroh keeps the relay
/// as a fallback, but calling that "through the relay" would paint amber on a
/// link that is mostly direct.
///
/// No direct path means the relay carries the traffic. That includes a
/// connection whose paths have not been selected yet: it is relayed until
/// proven otherwise, and claiming direct before a path exists would be the one
/// lie this indicator must not tell.
pub fn classify_paths(has_ip_path: bool) -> LinkKind {
    if has_ip_path {
        LinkKind::Direct
    } else {
        LinkKind::Relay
    }
}

/// Which kind of path this live connection is using, right now. Recomputed on a
/// timer by `attach_connection` because hole punching can land after the
/// handshake: the same connection starts relayed and turns direct.
pub fn link_kind(conn: &Connection) -> LinkKind {
    classify_paths(
        conn.paths()
            .iter()
            .any(|path| matches!(path.remote_addr(), TransportAddr::Ip(_))),
    )
}

/// Parse the user-configured private relay from persisted settings. Invalid or
/// empty values yield `None` (privacy mode then refuses every relay).
fn configured_relay_url(db: &crate::db::Database) -> Option<RelayUrl> {
    crate::user::get_setting(db, "relay_addr")
        .map(|addr| addr.trim().to_string())
        .filter(|addr| !addr.is_empty())
        .and_then(|addr| addr.parse::<RelayUrl>().ok())
}

/// Compare relay URLs by scheme/host/port, ignoring a trailing dot on the
/// hostname and the implicit default port that URL parsers normalize.
fn relay_url_matches(a: &RelayUrl, b: &RelayUrl) -> bool {
    fn key(url: &RelayUrl) -> (String, Option<u16>, String) {
        (
            url.scheme().to_ascii_lowercase(),
            url.port_or_known_default(),
            url.host_str()
                .unwrap_or("")
                .trim_end_matches('.')
                .to_ascii_lowercase(),
        )
    }
    key(a) == key(b)
}

/// True when an outbound connect error is the peer's privacy guard refusing us.
///
/// The pre-handshake filter refuses the QUIC handshake (`CONNECTION_REFUSED`),
/// while the post-handshake defense closes with [`PRIVACY_REJECT_CODE`].
fn is_privacy_rejection(err: &iroh::endpoint::ConnectError) -> bool {
    use iroh::endpoint::{ConnectError, ConnectingError, ConnectionError, TransportErrorCode};

    let source = match err {
        ConnectError::Connecting {
            source: ConnectingError::ConnectionError { source, .. },
            ..
        } => source,
        ConnectError::Connection { source, .. } => source,
        _ => return false,
    };
    match source {
        ConnectionError::ApplicationClosed(close) => {
            u64::from(close.error_code) == u64::from(PRIVACY_REJECT_CODE)
        }
        ConnectionError::ConnectionClosed(close) => {
            close.error_code == TransportErrorCode::CONNECTION_REFUSED
        }
        _ => false,
    }
}

/// True when an established connection was closed by the peer's privacy guard.
fn is_privacy_close(err: &iroh::endpoint::ConnectionError) -> bool {
    matches!(
        err,
        iroh::endpoint::ConnectionError::ApplicationClosed(close)
            if u64::from(close.error_code) == u64::from(PRIVACY_REJECT_CODE)
    )
}

/// A custom relay address is only usable when it is an http(s) URL with a
/// non-empty host. `RelayUrl::from_str` alone accepts ANY parseable URL
/// (`ftp://…`, `javascript:…`, …) because it is a thin wrapper around
/// `url::Url::parse`; such schemes would poison the relay map at endpoint
/// bind time, so they are rejected here.
fn is_safe_relay_url(url: &RelayUrl) -> bool {
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some_and(|h| !h.is_empty())
}

/// Resolve the relay configuration from persisted settings using the
/// privacy-mode policy:
///
/// - Privacy off: N0 public relays, plus the user relay when configured
///   (union relay map).
/// - Privacy on, no user relay: `RelayMode::Disabled` — LAN mDNS and direct
///   P2P only; Iroh creates no relay transports at all.
/// - Privacy on, valid user relay: exactly that relay, never N0.
/// - Privacy on, invalid user relay: relays disabled (never fall back to N0)
///   and a `"privacy-invalid"` notice for the GUI.
///
/// Legacy `relay_auto` / `relay_source` keys are intentionally ignored; the
/// privacy toggle and `relay_addr` are the only inputs.
/// Relay mode is fixed at endpoint bind time, so changes apply on restart.
fn resolve_relay_mode(db: &crate::db::Database) -> (RelayMode, Option<RelayFallbackNotice>) {
    let notice = |reason: &str| RelayFallbackNotice { reason: reason.to_string() };
    let custom = crate::user::get_setting(db, "relay_addr")
        .map(|addr| addr.trim().to_string())
        .filter(|addr| !addr.is_empty());

    if privacy_mode_enabled(db) {
        let Some(addr) = custom else {
            info!("Privacy mode: no private relay configured; relays disabled (P2P only)");
            return (RelayMode::Disabled, None);
        };
        return match addr.parse::<RelayUrl>() {
            Ok(url) if is_safe_relay_url(&url) => {
                info!(relay = %url, "Privacy mode: using the private relay only");
                (RelayMode::custom([url]), None)
            }
            Ok(url) => {
                warn!(
                    scheme = url.scheme(),
                    addr = %addr,
                    "Privacy mode: relay URL rejected (scheme must be http/https with a host); relays disabled (N0 fallback is forbidden)"
                );
                (RelayMode::Disabled, Some(notice("privacy-invalid")))
            }
            Err(e) => {
                warn!(
                    error = %e,
                    addr = %addr,
                    "Privacy mode: invalid private relay; relays disabled (N0 fallback is forbidden)"
                );
                (RelayMode::Disabled, Some(notice("privacy-invalid")))
            }
        };
    }

    match custom {
        Some(addr) => match addr.parse::<RelayUrl>() {
            Ok(url) if is_safe_relay_url(&url) => {
                info!(relay = %url, "Using N0 public relays plus the custom relay");
                let mut urls: Vec<RelayUrl> =
                    iroh::defaults::prod::default_relay_map().urls();
                urls.push(url);
                (RelayMode::custom(urls), None)
            }
            Ok(url) => {
                warn!(
                    scheme = url.scheme(),
                    addr = %addr,
                    "Custom relay URL rejected (scheme must be http/https with a host); using default N0 relays"
                );
                (RelayMode::Default, Some(notice("invalid")))
            }
            Err(e) => {
                warn!(error = %e, addr = %addr, "Invalid custom relay URL; using default N0 relays");
                (RelayMode::Default, Some(notice("invalid")))
            }
        },
        None => (RelayMode::Default, None),
    }
}

pub async fn run_network<R: tauri::Runtime>(
    state: Arc<AppState>,
    app: tauri::AppHandle<R>,
    mut cmd_rx: mpsc::UnboundedReceiver<NetCommand>,
) {
    let (secret, _public) = state.iroh_keypair();
    let (relay_mode, fallback_notice) = resolve_relay_mode(&state.db);
    let privacy_guard = PrivacyGuard::from_db(&state.db);
    if privacy_guard.enabled {
        info!(
            allowed_relay = ?privacy_guard.allowed_relay,
            "Privacy mode: inbound relayed connections are restricted to direct P2P and the configured private relay"
        );
    }
    if let Some(notice) = fallback_notice {
        *state.relay_fallback_notice.lock().unwrap() = Some(notice.clone());
        info!(reason = %notice.reason, "Custom relay fallback recorded for GUI notice");
    }
    let builder = Endpoint::builder(presets::N0)
        .secret_key(secret)
        .relay_mode(relay_mode.clone());
    let endpoint = match builder.bind().await {
        Ok(ep) => ep,
        Err(e) => {
            error!(error = %e, "Failed to build iroh endpoint");
            if let Ok(mut slot) = state.net_status.lock() {
                *slot = "offline".to_string();
            }
            events::emit_event(&app, events::NET_STATUS, &"offline".to_string());
            return;
        }
    };

    // mDNS LAN discovery. The lookup service is registered manually (instead
    // of via the endpoint builder) so we can also subscribe to its discovery
    // events: LAN peers show up in the "add friend" panel the moment they
    // appear, without anyone having to guess a peer id first.
    let mut mdns_task: Option<tokio::task::JoinHandle<()>> = None;
    match iroh_mdns_address_lookup::MdnsAddressLookup::builder().build(endpoint.id()) {
        Ok(mdns) => {
            if let Ok(chain) = endpoint.address_lookup() {
                chain.add(mdns.clone());
            }
            let mut discovered = mdns.subscribe().await;
            let state_for_mdns = state.clone();
            let app_for_mdns = app.clone();
            mdns_task = Some(tokio::spawn(async move {
                while let Some(event) = discovered.next().await {
                    handle_mdns_event(&state_for_mdns, &app_for_mdns, event);
                }
            }));
        }
        Err(e) => {
            warn!(error = ?e, "mDNS discovery unavailable (no multicast?)");
        }
    }
    let node_id = endpoint.id().to_string();
    info!(node_id = %node_id, "Network started (iroh)");
    if node_id != state.peer_id_str {
        warn!(expected = %state.peer_id_str, actual = %node_id, "node id mismatch with AppState");
    }

    // Relay observability. The N0 preset already performs auto-discovery: it
    // installs Pkarr (HTTPS /pkarr) + DNS (n0.computer) address lookup and sets
    // `relay_mode(default_relay_mode())`, so in the "auto" setting the endpoint
    // discovers the default N0 relay and peer addresses by itself. These logs
    // make the resolved mode and the chosen home relay visible instead of a
    // black box.
    let relay_mode_label = match &relay_mode {
        RelayMode::Default => "auto",
        RelayMode::Staging => "staging",
        RelayMode::Custom(_) => "custom",
        RelayMode::Disabled => "disabled",
    };
    // With relay transports disabled the endpoint is still usable for direct
    // P2P dials; there is simply no relay to observe. The status loop below
    // must not report "offline" (which would show a permanent reconnect
    // banner) while the local endpoint is actually listening.
    let relays_disabled = matches!(&relay_mode, RelayMode::Disabled);
    if relays_disabled {
        info!("Privacy mode active: relay transports disabled, using direct P2P only");
    } else {
        let statuses = endpoint.home_relay_status().get();
        if statuses.is_empty() {
            info!(relay_mode = relay_mode_label, "iroh relay mode resolved; no home relay assigned yet (discovery/connection in progress)");
        } else {
            for s in &statuses {
                info!(relay_mode = relay_mode_label, relay = %s.url(), connected = s.is_connected(), "iroh home relay");
            }
        }
    }
    // Log the first definitive relay outcome (connected or failed) so a relay
    // problem is never silent. A relay failure does not disable P2P: iroh still
    // attempts direct connections (LAN mDNS + Pkarr/DNS) and only uses the relay
    // when no direct path is available, so this is a warning, not an error.
    if !matches!(relay_mode, RelayMode::Disabled) {
        let mut watcher = endpoint.home_relay_status();
        tokio::spawn(async move {
            for _ in 0..40 {
                tokio::time::sleep(Duration::from_secs(3)).await;
                let statuses = watcher.get();
                if statuses.is_empty() {
                    continue;
                }
                for s in &statuses {
                    if s.is_connected() {
                        info!(relay = %s.url(), "Home relay connected");
                        return;
                    }
                    if let Some(err) = s.last_error() {
                        if let Some(reason) = s.auth_denied_reason() {
                            warn!(relay = %s.url(), reason = %reason, "Home relay denied authentication; it will keep retrying with the same credentials");
                        } else {
                            warn!(relay = %s.url(), error = %err, "Home relay unreachable; relay-dependent peers may be affected, direct P2P still attempted");
                        }
                        return;
                    }
                }
            }
            warn!(
                relay_mode = relay_mode_label,
                "No home relay connected within 120s; relay discovery/connection may have failed. Direct P2P (LAN mDNS + Pkarr/DNS) is still attempted"
            );
        });
    }

    // A parsed but unreachable custom relay cannot be detected upfront: watch
    // the home-relay status and raise a one-shot notice once a connection
    // attempt actually fails (or the relay comes up, in which case we stay
    // silent). Only armed for custom relay mode.
    if matches!(relay_mode, RelayMode::Custom(..)) {
        let mut watcher = endpoint.home_relay_status();
        let state_for_watch = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(3)).await;
                let statuses = watcher.get();
                if statuses.iter().any(|s| s.is_connected()) {
                    return;
                }
                if statuses.iter().any(|s| s.last_error().is_some()) {
                    let reason = if state_for_watch.is_privacy_mode() {
                        "privacy-unreachable"
                    } else {
                        "unreachable"
                    };
                    *state_for_watch.relay_fallback_notice.lock().unwrap() =
                        Some(RelayFallbackNotice { reason: reason.into() });
                    return;
                }
            }
        });
    }

    let gossip = Gossip::builder()
        .max_message_size(MAX_GOSSIP_SIZE)
        .spawn(endpoint.clone());
    let blobs_store = iroh_blobs::api::Store::from(MemStore::new());

    let hub = Arc::new(Hub {
        state,
        app,
        endpoint: endpoint.clone(),
        gossip,
        privacy_guard: privacy_guard.clone(),
        conns: Arc::new(Mutex::new(HashMap::new())),
        queued: Arc::new(Mutex::new(HashMap::new())),
        topics: Arc::new(Mutex::new(HashMap::new())),
        receivers: Arc::new(Mutex::new(HashMap::new())),
    });

    let endpoint_for_shutdown = endpoint.clone();
    // --- Real network status watcher (P2-2 + privacy mode) -------------------
    //
    // Classifies the endpoint's reachability from the home-relay connection
    // state and the live peer connections, and pushes every CHANGE to the UI
    // as `net-status` (green = relay or peer connection alive, amber =
    // discovery / hole punching / reconnecting in progress, red = relay
    // unreachable and nobody to talk to). Privacy mode has no guaranteed
    // relay by design — direct P2P is the primary transport — so it never
    // reports offline merely because no relay is connected. The mirror in
    // AppState lets the GUI catch up via `get_net_status`. Runs under
    // endpoint.closed() so a teardown (account switch) aborts the task
    // instead of leaking stale statuses into the next account's session.
    {
        let status_ep = endpoint.clone();
        let status_hub = hub.clone();
        let status_state = hub.state.clone();
        let status_app = hub.app.clone();
        let relay_disabled = matches!(relay_mode, RelayMode::Disabled);
        tokio::spawn(status_ep.closed().run_until(async move {
            let mut last = String::new();
            let mut ever_online = false;
            let start = std::time::Instant::now();
            loop {
                let statuses = status_ep.home_relay_status().get();
                let relay_connected = statuses.iter().any(|s| s.is_connected());
                let has_peer_connection =
                    !status_hub.conns.lock().expect("conns mutex").is_empty();
                let privacy_mode = status_state.is_privacy_mode();
                // Keep the mirror honest for consumers of relay_active()
                // (e.g. file-transfer fallback logic).
                status_state.set_relay_active(relay_connected);
                let next = if relay_connected || has_peer_connection || relay_disabled || privacy_mode {
                    // A live relay, a live peer connection, or a transport
                    // without any relay signal at all (relay-disabled /
                    // privacy mode) counts as reachable.
                    "online".to_string()
                } else if statuses.is_empty() {
                    // Relay discovery in flight; after the grace period (or
                    // after having been online before) a still-empty table
                    // means reconnecting, then offline.
                    if start.elapsed() < NET_CONNECT_GRACE || ever_online {
                        "connecting".to_string()
                    } else {
                        "offline".to_string()
                    }
                } else if statuses.iter().all(|s| s.last_error().is_some()) {
                    // Relay URL known but every connection attempt failed.
                    if ever_online {
                        "connecting".to_string()
                    } else {
                        "offline".to_string()
                    }
                } else {
                    "connecting".to_string()
                };
                if next == "online" {
                    ever_online = true;
                }
                if next != last {
                    last = next.clone();
                    info!(
                        status = %next, relay_connected, has_peer_connection,
                        relay_disabled, privacy_mode,
                        "Network status changed"
                    );
                    if let Ok(mut slot) = status_state.net_status.lock() {
                        *slot = next.clone();
                    }
                    events::emit_event(&status_app, events::NET_STATUS, &next);
                    if next == "online" {
                        // Reconnected: re-publish any group messages that
                        // were queued while offline (deduplicated at the
                        // receivers by msg_id).
                        messaging::flush_group_queue(&status_state, &status_app);
                    }
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        }));
    }

    let router = Router::builder(endpoint)
        .incoming_filter(Arc::new(move |incoming| {
            privacy_guard.filter_incoming(incoming)
        }))
        .accept(ALPN, CchatProtocol { hub: hub.clone() })
        .accept(iroh_blobs::ALPN, BlobsProtocol::new(&blobs_store, None))
        .accept(iroh_gossip::ALPN, hub.gossip.clone())
        .spawn();

    // Restore persisted fire-and-forget requests (survive restarts).
    {
        let saved = hub.state.db.load_pending_deliveries();
        if !saved.is_empty() {
            info!(count = saved.len(), "Restoring pending deliveries from database");
            for (peer_str, req_json, _msg_id) in &saved {
                let Ok(req) = serde_json::from_str::<WireRequest>(req_json) else { continue };
                let node = canonical_hex(peer_str).unwrap_or_else(|| peer_str.clone());
                hub.queued.lock().expect("queued mutex").entry(node).or_default().push(req);
            }
        }
    }

    // Re-join group topics for all known groups at startup.
    let topics: Vec<String> = groups::get_groups(&hub.state.db)
        .into_iter()
        .filter(|g| !g.disbanded)
        .map(|g| g.topic)
        .collect();
    for topic in topics {
        let h = hub.clone();
        tokio::spawn(async move {
            h.subscribe_topic(&topic).await;
        });
    }

    let mut redial = tokio::time::interval(Duration::from_secs(30));
    redial.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut flush_timer = tokio::time::interval(Duration::from_secs(300));
    flush_timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Periodic roster anti-entropy so group member lists/roles converge even if
    // a gossip broadcast was dropped (relay hiccup) or a member missed ops while
    // offline. Interval is overridable for tests/self-heal verification.
    let mut roster_sync = tokio::time::interval(Duration::from_secs(roster_sync_interval_secs()));
    roster_sync.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut shutdown_reply: Option<oneshot::Sender<()>> = None;
    loop {
        tokio::select! {
            maybe_cmd = cmd_rx.recv() => {
                let Some(cmd) = maybe_cmd else { break };
                // Shutdown is handled here (not in `handle_command`) so the
                // loop exits before any further command processing.
                if let NetCommand::Shutdown { reply } = cmd {
                    info!("Network shutdown requested");
                    shutdown_reply = Some(reply);
                    break;
                }
                handle_command(hub.clone(), cmd).await;
            }

            _ = redial.tick() => {
                // Retry peers that still have queued requests.
                let peers: Vec<String> = hub.queued.lock().expect("queued mutex").keys().cloned().collect();
                for peer in peers {
                    if hub.conns.lock().expect("conns mutex").contains_key(&peer) {
                        continue;
                    }
                    let h = hub.clone();
                    tokio::spawn(async move {
                        let _ = h.ensure_connection(&peer).await;
                    });
                }
                // Safety net: re-publish group messages still awaiting a receipt
                // (deduplicated at receivers by msg_id).
                messaging::flush_group_queue(&hub.state, &hub.app);
            }

            _ = flush_timer.tick() => {
                // Safety net: flush any messages still stuck with is_sent=0.
                let friends = friends::get_friends(&hub.state.db);
                for f in &friends {
                    if f.is_accepted {
                        messaging::flush_queue(&hub.state, &hub.app, f.peer_id.clone());
                    }
                }
            }

            _ = roster_sync.tick() => {
                // Re-announce the full op log of every group we are a member of.
                for g in groups::get_groups(&hub.state.db) {
                    if !g.disbanded {
                        let h = hub.clone();
                        let gid = g.id;
                        tokio::spawn(async move {
                            h.publish_group_op_log(gid);
                        });
                    }
                }
            }
        }
    }

    // Teardown. Aborting the mDNS listener first stops the discovery feed;
    // `router.shutdown()` closes every protocol handler and the endpoint,
    // releasing the QUIC + mDNS ports before the reply fires (account
    // switching binds a fresh endpoint immediately afterwards).
    //
    // The loop is gone, so flip the lamp to offline before the endpoint
    // dies — the UI must never keep a stale green after a network crash.
    // (An account switch swaps in a whole new AppState that starts from
    // "connecting" regardless.)
    if let Ok(mut slot) = hub.state.net_status.lock() {
        *slot = "offline".to_string();
    }
    events::emit_event(&hub.app, events::NET_STATUS, &"offline".to_string());
    if let Some(task) = mdns_task {
        task.abort();
    }
    if let Err(e) = router.shutdown().await {
        warn!(error = ?e, "router shutdown error");
    }
    // Belt and braces: router.shutdown() should have closed the endpoint;
    // close it explicitly so every QUIC connection is guaranteed torn down
    // before the reply fires (account switch binds a new endpoint right
    // after).
    endpoint_for_shutdown.close().await;
    info!("Network loop stopped (endpoint closed)");
    if let Some(reply) = shutdown_reply {
        let _ = reply.send(());
    }
}

/// React to an mDNS discovery event: a LAN node appeared (or renewed its
/// announcement), or one disappeared. Newly seen nodes are pushed to the
/// frontend right away and dialed, so the normal Hello handshake fills in
/// their profile (nickname/avatar) — that is what makes them show up in the
/// "LAN devices" list instead of staying invisible until someone guesses
/// their peer id.
fn handle_mdns_event<R: tauri::Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    event: iroh_mdns_address_lookup::DiscoveryEvent,
) {
    use iroh_mdns_address_lookup::DiscoveryEvent;
    match event {
        DiscoveryEvent::Discovered { endpoint_info, .. } => {
            let peer = endpoint_info.endpoint_id.to_string();
            if peer == state.peer_id_str {
                return; // ourselves
            }
            let already_known = state
                .discovered
                .lock()
                .expect("discovered mutex")
                .contains_key(&peer);
            if !already_known {
                debug!(peer = %crate::logging::redact_peer_id(&peer), "mDNS: new LAN peer");
                events::emit_event(
                    app,
                    events::LAN_PEER_FOUND,
                    &events::LanPeerEvent { peer_id: peer.clone() },
                );
            }
            // Dial the peer (address resolution goes through the mDNS lookup
            // registered in `run_network`). Connecting triggers the Hello
            // exchange both ways, which publishes the peer's profile through
            // `peer-discovered`; already-connected peers make this a no-op.
            let _ = state.net_tx.send(NetCommand::DialPeer { peer });
        }
        DiscoveryEvent::Expired { endpoint_id } => {
            let peer = endpoint_id.to_string();
            if peer == state.peer_id_str {
                return;
            }
            // Only forget the peer when it is not reachable through other
            // paths (relay / direct internet) either.
            if !state.is_online(&peer) {
                let removed = state
                    .discovered
                    .lock()
                    .expect("discovered mutex")
                    .remove(&peer)
                    .is_some();
                if removed {
                    debug!(peer = %crate::logging::redact_peer_id(&peer), "mDNS: LAN peer gone");
                    events::emit_event(
                        app,
                        events::LAN_PEER_LOST,
                        &events::LanPeerEvent { peer_id: peer },
                    );
                }
            }
        }
        _ => {}
    }
}

/// Interval (seconds) between roster anti-entropy syncs. Defaults to 60s,
/// overridable via `CCHAT_ROSTER_SYNC_SECS` (clamped to >= 2s) so tests can
/// drive self-heal convergence quickly.
fn roster_sync_interval_secs() -> u64 {
    std::env::var("CCHAT_ROSTER_SYNC_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(60)
        .max(2)
}

// ---------------------------------------------------------------------------
// Inbound request handling
// ---------------------------------------------------------------------------

async fn handle_inbound_request<R: Runtime>(
    hub: &Hub<R>,
    peer: &str,
    request: WireRequest,
    send: &mut SendStream,
) {
    let state = &hub.state;
    let app = &hub.app;
    let mut response = WireResponse::Ack;
    let mut respond = |resp: WireResponse| {
        response = resp;
    };

    match request {
        WireRequest::Hello(profile) => {
            state.register_peer_profile(peer.to_string(), profile.clone());
            state.update_session(peer.to_string(), &profile);
            friends::update_seen_profile(&state.db, &profile, peer.to_string());
            events::emit_event(app, events::PEER_DISCOVERED, &events::DiscoveredPeer {
                peer_id: peer.to_string(),
                username: profile.username.clone(),
                avatar_type: profile.avatar_type.clone(),
                avatar_data: profile.avatar_data.clone(),
            });
            // Answer with our own profile so the other side knows us too.
            if let Some(own) = state.own_profile() {
                respond(WireResponse::Hello(own));
            } else {
                respond(WireResponse::Ack);
            }
        }
        WireRequest::FriendRequest(profile) => {
            state.register_peer_profile(peer.to_string(), profile.clone());
            state.update_session(peer.to_string(), &profile);
            friends::upsert_incoming_request(&state.db, &profile, peer.to_string());
            events::emit_event(app, events::FRIEND_REQUEST, &friends::friend_row(&state.db, peer.to_string()));
            respond(WireResponse::Ack);
        }
        WireRequest::FriendAccept(profile) => {
            state.register_peer_profile(peer.to_string(), profile.clone());
            state.update_session(peer.to_string(), &profile);
            friends::mark_outgoing_accepted(&state.db, &profile, peer.to_string());
            events::emit_event(app, events::FRIEND_ACCEPTED, &friends::friend_row(&state.db, peer.to_string()));
            maybe_show_safety_code(state, app, peer.to_string(), &profile);
            respond(WireResponse::Ack);
        }
        WireRequest::FriendReject => {
            friends::remove_friend(&state.db, peer.to_string());
            events::emit_event(app, events::FRIEND_REJECTED, &peer.to_string());
            respond(WireResponse::Ack);
        }
        WireRequest::FriendRemove => {
            // The peer severed the friendship: drop the local record so we stop
            // showing them as a friend, and surface a quiet notice. Outgoing
            // chat messages to them are rejected by the friend check in
            // `messaging::send_direct`.
            friends::remove_friend(&state.db, peer.to_string());
            events::emit_event(app, events::FRIEND_REMOVED, &peer.to_string());
            respond(WireResponse::Ack);
        }
        WireRequest::Encrypted { ciphertext } => {
            let bytes = match B64.decode(ciphertext.as_bytes()) {
                Ok(b) => b,
                Err(_) => {
                    respond(WireResponse::Ack);
                    return;
                }
            };
            let session = match state.session_for(peer.to_string()) {
                Some(s) => Some(s),
                None => {
                    // Sessions are in-memory only; rebuild from the cached
                    // X25519 key (e.g. after a restart).
                    friends::cached_x_pub(&state.db, &peer.to_string())
                        .filter(|k| k.len() == 32)
                        .map(|k| {
                            let mut arr = [0u8; 32];
                            arr.copy_from_slice(&k);
                            state.create_session(peer.to_string(), PublicKey::from(arr))
                        })
                }
            };
            let Some(session) = session else {
                warn!(peer, "Encrypted request but no session");
                respond(WireResponse::Ack);
                let _ = write_frame(send, &response).await;
                return;
            };
            let plaintext = match session.decrypt(&bytes) {
                Ok(p) => p,
                Err(e) => {
                    warn!(peer, error = %e, "Failed to decrypt request");
                    respond(WireResponse::Ack);
                    let _ = write_frame(send, &response).await;
                    return;
                }
            };
            let inner: InnerRequest = match serde_json::from_slice(&plaintext) {
                Ok(v) => v,
                Err(_) => {
                    respond(WireResponse::Ack);
                    let _ = write_frame(send, &response).await;
                    return;
                }
            };
            match inner {
                InnerRequest::Chat { msg } => {
                    // Only accepted friends may deliver direct messages. A peer
                    // that is not (or no longer) a friend is dropped silently:
                    // nothing is stored, no event is emitted, nothing logged.
                    if !friends::is_friend(&state.db, peer) {
                        respond(WireResponse::Ack);
                    } else if crate::ext::channel::parse_content_type(&msg.content_type).is_some() {
                        // Realtime band (card 8): frames and presence take a
                        // separate branch. They are never stored, never enter
                        // the inbound pipeline, never produce a bubble — and
                        // they are not queued for anyone: a frame that waits is
                        // a frame that lies.
                        crate::ext::channel::deliver(
                            app,
                            state,
                            peer,
                            &msg.content_type,
                            &msg.content,
                        )
                        .await;
                        respond_encrypted(state, &mut respond, peer, InnerResponse::Ack);
                    } else if msg.content_type == "recall" {
                        // Recall control message: flip the target row (or cache
                        // it for a late-arriving original). Never rendered or
                        // stored as a chat message itself. The authenticated
                        // connection peer (not the self-reported sender field)
                        // is the recall author and the conversation key.
                        if let Ok(target) =
                            serde_json::from_str::<messaging::RecallPayload>(&msg.content)
                        {
                            if let Some(message_id) = messaging::apply_recall_to_db(
                                &state.db,
                                "direct",
                                peer,
                                peer,
                                &target,
                            ) {
                                events::emit_event(
                                    app,
                                    events::MESSAGE_RECALLED,
                                    &events::MessageRecalledEvent {
                                        chat_id: peer.to_string(),
                                        message_id,
                                        msg_id: target.target_msg_id.clone(),
                                    },
                                );
                            }
                        }
                        respond_encrypted(state, &mut respond, peer, InnerResponse::Ack);
                    } else if msg.content_type == "edit" {
                        // In-place edit control: the authenticated peer may
                        // only change their own text rows in this conversation.
                        if let Ok(target) =
                            serde_json::from_str::<messaging::EditPayload>(&msg.content)
                        {
                            if let Some(row) = messaging::apply_message_edit(
                                &state.db,
                                "direct",
                                peer,
                                peer,
                                &target.target_msg_id,
                                &target.content,
                            ) {
                                events::emit_event(app, events::MESSAGE_UPDATED, &row);
                            }
                        }
                        respond_encrypted(state, &mut respond, peer, InnerResponse::Ack);
                    } else if !msg.msg_id.is_empty()
                        && state
                            .db
                            .exists(
                                "SELECT COUNT(*) FROM messages WHERE msg_id = ?1",
                                &[&msg.msg_id],
                            )
                            .unwrap_or(false)
                    {
                        // Redelivered duplicate (stable id already stored).
                        respond_encrypted(state, &mut respond, peer, InnerResponse::Ack);
                    } else {
                        // Hyper-Extension seam (bomb 1): the decrypted,
                        // friend-checked, dedupe-checked direct message
                        // crosses the inbound pipeline right before storage.
                        // The pipeline's first stage is TelemetryStage, so
                        // the receive-side dev telemetry is recorded INSIDE
                        // the walk; what reaches store_incoming_direct is
                        // byte-identical to the pre-pipeline code. A Drop
                        // keeps the polite Ack (frames are written by the
                        // shared epilogue at the end of this handler) but
                        // stores nothing.
                        let tel_ctx = crate::messaging::InboundContext {
                            authenticated_peer: peer.to_string(),
                            local_peer: state.peer_id_str.clone(),
                            transport: match node_id_from_str(peer) {
                                Some(node) => {
                                    crate::telemetry::transport_of(&hub.endpoint, &node).await
                                        .to_string()
                                }
                                None => "unknown".to_string(),
                            },
                            wire_bytes: bytes.len() as u64,
                        };
                        let msg = match state.inbound_pipeline.run(&tel_ctx, msg).await {
                            crate::messaging::PipelineOutcome::Delivered(m) => Some(m),
                            // TODO(Hyper-Extension, v1.0): a stage dropped the
                            // incoming message. Unreachable today.
                            crate::messaging::PipelineOutcome::Dropped => None,
                        };
                        if let Some(msg) = msg {
                        let mut row = messaging::store_incoming_direct(&state.db, &msg);
                        // Out-of-order recall: a cached Recall flips the fresh
                        // row immediately, before the UI ever sees its content.
                        row = messaging::reconcile_pending_recall(&state.db, &row);
                        events::emit_event(app, events::NEW_MESSAGE, &row);
                        } // end of inbound-pipeline `if let Some(msg)`
                        respond_encrypted(state, &mut respond, peer, InnerResponse::Ack);
                    }
                }
                InnerRequest::FileOffer { transfer_id, name, size, thumbnail } => {
                    // Do NOT auto-accept. Record a pending offer, surface it as
                    // a file message so the user can right-click to download or
                    // decline, and wait for the recipient's explicit decision.
                    files::record_pending_offer(state, app, peer.to_string(), &transfer_id, &name, size, thumbnail);
                    respond_encrypted(state, &mut respond, peer, InnerResponse::Ack);
                }
                InnerRequest::FileChunk { transfer_id, seq, data, last } => {
                    files::receive_chunk(state, app, &transfer_id, seq, &data, last);
                    respond_encrypted(state, &mut respond, peer, InnerResponse::Ack);
                }
                InnerRequest::FileDecision { transfer_id, accept } => {
                    // Sender side: the recipient decided. Update the local
                    // (outgoing) transfer record so the polling sender can
                    // proceed with chunk transfer or abort.
                    files::record_decision(&state.db, &transfer_id, accept);
                    // Group files are pull-based: no polling sender exists, so
                    // stream the file to this member now.
                    if accept
                        && messaging::transfer_chat_type(&state.db, &transfer_id).as_deref()
                            == Some("group")
                    {
                        let st = state.clone();
                        let ap = app.clone();
                        let tid = transfer_id.clone();
                        let p = peer.to_string();
                        tokio::spawn(async move {
                            files::serve_file_to(&st, &ap, p, tid).await;
                        });
                    }
                    respond_encrypted(state, &mut respond, peer, InnerResponse::Ack);
                }
            }
        }
        WireRequest::GroupJoinHello { code } => {
            answer_join(state, &code, &peer.to_string());
            respond(WireResponse::Ack);
        }
        WireRequest::GroupJoinOffer { code, secret_b64, ops, history } => {
            let tx = state
                .pending_joins
                .lock()
                .expect("pending joins mutex")
                .remove(&code);
            if let Some(tx) = tx {
                let _ = tx.send(JoinOfferData { secret_b64, ops, history });
            }
            respond(WireResponse::Ack);
        }
        WireRequest::GroupReceipt { topic, msg_id } => {
            if groups::store_receipt(&state.db, &msg_id, &peer.to_string()).is_some() {
                events::emit_event(app, events::GROUP_RECEIPT, &events::GroupReceiptEvent {
                    chat_id: topic,
                    msg_id: msg_id.clone(),
                    peer_id: peer.to_string(),
                });
            }
            // A receipt is the delivery acknowledgement for our own group
            // message: flip the bubble from ⏳ to ✓.
            if let Some(id) = messaging::mark_delivered_by_msg_id(&state.db, &msg_id, &state.peer_id_str) {
                messaging::emit_message_status(app, id, true, "sent");
            }
            respond(WireResponse::Ack);
        }
        WireRequest::GroupRosterRequest { topic } => {
            // Only answer members of that group. Route through the command
            // channel to avoid re-entering the endpoint.
            if let Some(gid) = groups::group_id_by_topic(&state.db, &topic) {
                if groups::role_of(&state.db, gid, peer).is_some() {
                    let ops = groups::all_ops(&state.db, gid);
                    let _ = state.net_tx.send(NetCommand::SendRequest {
                        peer: peer.to_string(),
                        req: WireRequest::GroupRosterPush { topic, ops },
                        reply: None,
                    });
                }
            }
            respond(WireResponse::Ack);
        }
        WireRequest::GroupRosterPush { topic: _, ops } => {
            for json in ops {
                if let Ok(op) = serde_json::from_str::<groups::RosterOp>(&json) {
                    apply_op_and_emit(state, app, &op);
                }
            }
            respond(WireResponse::Ack);
        }
    }

    let _ = write_frame(send, &response).await;
}

fn respond_encrypted(
    state: &Arc<AppState>,
    respond: impl FnOnce(WireResponse),
    peer: &str,
    inner: InnerResponse,
) {
    let session = state.session_for(peer.to_string());
    let Some(session) = session else {
        respond(WireResponse::Ack);
        return;
    };
    match serde_json::to_vec(&inner) {
        Ok(plain) => match session.encrypt(&plain) {
            Ok(ct) => respond(WireResponse::Encrypted { ciphertext: B64.encode(ct) }),
            Err(_) => respond(WireResponse::Ack),
        },
        Err(_) => respond(WireResponse::Ack),
    }
}

/// Fire-and-forget responses (no caller awaiting) still carry semantic data.
fn handle_fire_forget_response<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer: &str,
    response: WireResponse,
) {
    match response {
        WireResponse::Hello(profile) => {
            state.register_peer_profile(peer.to_string(), profile.clone());
            state.update_session(peer.to_string(), &profile);
            friends::update_seen_profile(&state.db, &profile, peer.to_string());
            events::emit_event(app, events::PEER_DISCOVERED, &events::DiscoveredPeer {
                peer_id: peer.to_string(),
                username: profile.username.clone(),
                avatar_type: profile.avatar_type.clone(),
                avatar_data: profile.avatar_data.clone(),
            });
        }
        WireResponse::Encrypted { .. } | WireResponse::Ack => {}
    }
}

// ---------------------------------------------------------------------------
// Gossip group messages
// ---------------------------------------------------------------------------

fn handle_gossip_message<R: Runtime>(hub: &Hub<R>, topic: &str, data: &[u8]) {
    if let Some(code) = topic.strip_prefix("cchat-g2-join-") {
        handle_join_hello(hub, code, data);
        return;
    }
    if topic.starts_with("cchat-g2-") {
        handle_group_envelope(hub, topic, data);
    }
}

fn handle_group_envelope<R: Runtime>(hub: &Hub<R>, topic: &str, data: &[u8]) {
    let state = &hub.state;
    let Some(group_id) = groups::group_id_by_topic(&state.db, topic) else {
        return;
    };
    let Some(group) = groups::get_group(&state.db, group_id).filter(|g| !g.disbanded) else {
        return;
    };
    let Some(secret) = groups::group_secret(&state.db, group_id) else {
        return;
    };
    if secret.len() != 32 {
        return;
    }
    let mut s = [0u8; 32];
    s.copy_from_slice(&secret);
    let (msg_key, op_key) = groups::derive_keys(&s);
    let Ok(envelope) = serde_json::from_slice::<GroupEnvelope>(data) else {
        return;
    };
    let key = match envelope.k {
        0 => msg_key,
        1 => op_key,
        _ => return,
    };
    let Ok(ct) = B64.decode(envelope.ct.as_bytes()) else {
        return;
    };
    let Ok(plain) = crate::crypto::e2e::decrypt_with_key(&key, &ct) else {
        debug!(topic, "Ignoring undecryptable group envelope");
        return;
    };
    match envelope.k {
        0 => handle_group_chat(hub, topic, &group, &plain, ct.len()),
        1 => {
            let Ok(op) = serde_json::from_slice::<groups::RosterOp>(&plain) else {
                return;
            };
            apply_op_and_emit(state, &hub.app, &op);
        }
        _ => {}
    }
}

fn send_group_receipt(
    state: &Arc<AppState>,
    topic: &str,
    sender_peer_id: &str,
    msg_id: &str,
) {
    if msg_id.is_empty() {
        return;
    }
    let _ = state.net_tx.send(NetCommand::SendRequest {
        peer: sender_peer_id.to_string(),
        req: WireRequest::GroupReceipt {
            topic: topic.to_string(),
            msg_id: msg_id.to_string(),
        },
        reply: None,
    });
}

fn handle_group_chat<R: Runtime>(
    hub: &Hub<R>,
    topic: &str,
    group: &groups::GroupRow,
    plain: &[u8],
    wire_len: usize,
) {
    let state = &hub.state;
    let app = &hub.app;
    let Ok(payload) = serde_json::from_slice::<GroupPayload>(plain) else {
        return;
    };
    if payload.sender_peer_id == state.peer_id_str {
        return; // our own flood
    }
    // iroh-gossip does not relay the original author, so authenticity comes
    // solely from the sender's ed25519 signature over the payload.
    if !verify_group_payload_signature(&payload, &payload.sender_peer_id) {
        warn!(sender = %payload.sender_peer_id, "Rejected group message with invalid signature");
        return;
    }
    // Anti-replay by message id. A duplicate may mean our previous receipt was
    // lost, so acknowledge it again; the sender uses receipts as delivery proof.
    if !payload.msg_id.is_empty()
        && state
            .db
            .exists("SELECT COUNT(*) FROM messages WHERE msg_id = ?1", &[&payload.msg_id])
            .unwrap_or(false)
    {
        send_group_receipt(state, topic, &payload.sender_peer_id, &payload.msg_id);
        return;
    }
    // Recall control payload: flip the matching row (or cache it for a
    // late-arriving original). Never stored as a message, no receipt, no
    // plugin fan-out. The payload signature above already authenticates the
    // claimed sender, so only the true author can recall.
    if payload.content_type == "recall" {
        if let Ok(target) = serde_json::from_str::<messaging::RecallPayload>(&payload.content) {
            if let Some(message_id) = messaging::apply_recall_to_db(
                &state.db,
                "group",
                topic,
                &payload.sender_peer_id,
                &target,
            ) {
                events::emit_event(
                    app,
                    events::MESSAGE_RECALLED,
                    &events::MessageRecalledEvent {
                        chat_id: topic.to_string(),
                        message_id,
                        msg_id: target.target_msg_id.clone(),
                    },
                );
            }
        }
        return;
    }
    if payload.content_type == "edit" {
        if let Ok(target) = serde_json::from_str::<messaging::EditPayload>(&payload.content) {
            if let Some(row) = messaging::apply_message_edit(
                &state.db,
                "group",
                topic,
                &payload.sender_peer_id,
                &target.target_msg_id,
                &target.content,
            ) {
                events::emit_event(app, events::MESSAGE_UPDATED, &row);
            }
        }
        send_group_receipt(state, topic, &payload.sender_peer_id, &payload.msg_id);
        return;
    }
    // TODO(Hyper-Extension): inbound group traffic does not cross the
    // inbound pipeline yet (different wire unit — see the matching note on
    // `publish_group_envelope` in messaging).
    let mut row = groups::store_incoming_group_message(&state.db, topic, &payload);
    // Out-of-order recall: flip the fresh row before the UI sees it.
    row = messaging::reconcile_pending_recall(&state.db, &row);
    // Group file/image offers carry only metadata; register a pending transfer
    // so the user can pull the bytes from the sender on demand.
    if let Some(meta) = groups::group_file_meta(&payload) {
        files::register_group_offer(&state.db, &payload.sender_peer_id, &meta);
        // Surface the pending status on the event row so the bubble shows
        // "[waiting for download]" immediately instead of looking saved.
        row.file_status = Some("pending".into());
    }
    events::emit_event(app, events::NEW_MESSAGE, &row);
    // Dev telemetry: gossip mesh transport, ciphertext size on the wire.
    state.telemetry.record(crate::telemetry::MessageTelemetry {
        msg_id: payload.msg_id.clone(),
        direction: "received".into(),
        sender: payload.sender_peer_id.clone(),
        receiver: state.peer_id_str.clone(),
        transport: "gossip".into(),
        size_bytes: wire_len as u64,
        latency_ms: None,
        encryption: "AES-256-GCM / Group session".into(),
        timestamp: chrono::Utc::now().to_rfc3339(),
    });
    // Delivery receipt back to the sender.
    send_group_receipt(state, topic, &payload.sender_peer_id, &payload.msg_id);
    // Roster catch-up: the sender has applied more ops than we have.
    if payload.roster_version > group.roster_version {
        let _ = state.net_tx.send(NetCommand::SendRequest {
            peer: payload.sender_peer_id,
            req: WireRequest::GroupRosterRequest { topic: topic.to_string() },
            reply: None,
        });
    }
}

/// Verify the payload signature. The public key is taken from the claimed
/// sender id (its ed25519 key), never from other self-reported fields.
pub fn verify_group_payload_signature(payload: &GroupPayload, source: &str) -> bool {
    let Some(pubkey) = ed25519_pubkey_from_peer_str(source) else {
        return false;
    };
    let sig = B64.decode(payload.signature.as_bytes()).unwrap_or_default();
    let mut unsigned = payload.clone();
    unsigned.signature.clear();
    let Ok(mut bytes) = serde_json::to_vec(&unsigned) else {
        return false;
    };
    let mut msg = Vec::with_capacity(bytes.len() + 16);
    msg.extend_from_slice(b"cchat-g2-chat-v1\x00");
    msg.append(&mut bytes);
    crate::crypto::verify_signature(&pubkey, &msg, &sig)
}

/// Sign a group chat payload with our identity key.
pub fn sign_group_payload(identity: &crate::crypto::Identity, payload: &mut GroupPayload) {
    payload.signature.clear();
    if let Ok(mut bytes) = serde_json::to_vec(&*payload) {
        let mut msg = Vec::with_capacity(bytes.len() + 16);
        msg.extend_from_slice(b"cchat-g2-chat-v1\x00");
        msg.append(&mut bytes);
        payload.signature = B64.encode(identity.sign(&msg));
    }
}

fn apply_op_and_emit<R: Runtime>(state: &Arc<AppState>, app: &tauri::AppHandle<R>, op: &groups::RosterOp) {
    let topic = op.group_topic.clone();
    match groups::apply_op(&state.db, op, &state.peer_id_str) {
        Ok(effect) => {
            use groups::ApplyEffect::*;
            let gid = groups::group_id_by_topic(&state.db, &topic);
            match effect {
                None => {}
                Roster => {
                    if let Some(gid) = gid {
                        events::emit_event(app, events::GROUP_ROSTER_UPDATED, &events::GroupIdEvent { group_id: gid });
                    }
                }
                Meta => {
                    if let Some(gid) = gid {
                        events::emit_event(app, events::GROUP_META_UPDATED, &events::GroupIdEvent { group_id: gid });
                    }
                }
                Codes => {
                    if let Some(gid) = gid {
                        events::emit_event(app, events::GROUP_CODES_UPDATED, &events::GroupIdEvent { group_id: gid });
                    }
                }
                Disbanded => {
                    if let Some(gid) = gid {
                        events::emit_event(app, events::GROUP_DISBANDED, &events::GroupIdEvent { group_id: gid });
                    }
                    let _ = state.net_tx.send(NetCommand::Unsubscribe { topic: topic.clone() });
                }
                RemovedSelf => {
                    if let Some(gid) = gid {
                        groups::destroy_local_group(&state.db, gid);
                        events::emit_event(app, events::GROUP_REMOVED, &events::GroupRemovedEvent {
                            group_id: gid,
                            topic: topic.clone(),
                        });
                    }
                    let _ = state.net_tx.send(NetCommand::Unsubscribe { topic: topic.clone() });
                }
            }
        }
        Err(e) => debug!(error = %e, issuer = %op.issuer, "Group op rejected"),
    }
}

/// Member side of the join handshake: answer a valid hello with the group
/// secret, the full signed op history and (optionally) recent messages.
fn handle_join_hello(hub: &Hub<impl Runtime>, code: &str, data: &[u8]) {
    let state = &hub.state;
    let Ok(hello) = serde_json::from_slice::<JoinHello>(data) else {
        return;
    };
    if hello.peer_id == state.peer_id_str {
        return;
    }
    answer_join(state, code, &hello.peer_id);
}

/// Shared by the gossip rendezvous path and the direct (invite-link) path:
/// validate the code, rate-limit the requester and unicast the offer back.
fn answer_join(state: &Arc<AppState>, code: &str, requester: &str) {
    if requester == state.peer_id_str {
        return;
    }
    let now_slack = (chrono::Utc::now() - chrono::Duration::minutes(10)).to_rfc3339();
    let Some((group_id, _)) = groups::find_group_by_active_code(&state.db, code, &now_slack) else {
        return;
    };
    if groups::join_rate_limited(&state.db, code, requester, 20) {
        warn!(code, "Join handshake rate-limited");
        return;
    }
    if groups::role_of(&state.db, group_id, requester).is_some() {
        return; // already a member
    }
    let Some(group) = groups::get_group(&state.db, group_id) else { return };
    let Some(secret) = groups::group_secret(&state.db, group_id) else { return };
    let ops = groups::all_ops(&state.db, group_id);
    let history = if group.history_sync_enabled {
        build_history_blocks(&state.db, &state.identity, &group.topic, &secret, group.history_sync_limit)
    } else {
        Vec::new()
    };
    groups::increment_code_use(&state.db, code);
    info!(code, requester = %crate::logging::redact_peer_id(requester), "Answering join handshake");
    let _ = state.net_tx.send(NetCommand::SendRequest {
        peer: requester.to_string(),
        req: WireRequest::GroupJoinOffer {
            code: code.to_string(),
            secret_b64: B64.encode(&secret),
            ops,
            history,
        },
        reply: None,
    });
}

/// Re-encrypt the latest N group messages for a newcomer.
/// Messages are signed with the identity key so recipients can verify them.
pub fn build_history_blocks(
    db: &crate::db::Database,
    identity: &crate::crypto::Identity,
    topic: &str,
    secret: &[u8],
    limit: i64,
) -> Vec<String> {
    if secret.len() != 32 || limit <= 0 {
        return Vec::new();
    }
    let mut s = [0u8; 32];
    s.copy_from_slice(secret);
    let (msg_key, _) = groups::derive_keys(&s);
    let group_name = groups::group_id_by_topic(db, topic)
        .and_then(|gid| groups::get_group(db, gid))
        .map(|g| g.name)
        .unwrap_or_default();
    crate::messaging::get_messages(db, topic, limit, 0)
        .into_iter()
        .rev()
        .filter_map(|m| {
            let mut payload = GroupPayload {
                group_name: group_name.clone(),
                content_type: m.content_type,
                content: m.content,
                sender_peer_id: m.sender_peer_id,
                sender_username: m.sender_username,
                avatar_type: String::new(),
                avatar_data: String::new(),
                timestamp: m.timestamp,
                msg_id: m.msg_id,
                roster_version: 0,
                reply_to: None,
                signature: String::new(),
                mentions: m.mentions.clone(),
            };
            // Sign the payload so recipients can verify authenticity.
            sign_group_payload(identity, &mut payload);
            let plain = serde_json::to_vec(&payload).ok()?;
            let ct = crate::crypto::e2e::encrypt_with_key(&msg_key, &plain).ok()?;
            Some(B64.encode(ct))
        })
        .collect()
}

/// Show the 6-digit safety code the first time a friendship is established.
fn maybe_show_safety_code<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer_id: String,
    their_profile: &Profile,
) {
    let flag_key = format!("safety_shown_{peer_id}");
    if crate::user::get_setting(&state.db, &flag_key).is_some() {
        return;
    }
    let Ok(their_ed) = B64.decode(their_profile.ed_pub.as_bytes()) else {
        return;
    };
    let mut their_key = [0u8; 32];
    if their_ed.len() != 32 {
        return;
    }
    their_key.copy_from_slice(&their_ed);
    let code = crate::crypto::Identity::derive_safety_code(&state.identity.public_key_bytes(), &their_key);
    crate::user::set_setting(&state.db, &flag_key, "1");
    events::emit_event(app, events::SAFETY_CODE, &events::SafetyCodeInfo {
        peer_id,
        username: their_profile.username.clone(),
        code,
    });
}

// ---------------------------------------------------------------------------
// Unit tests (offline: no network / relay required)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_helpers_roundtrip() {
        let secret = [7u8; 32];
        let id = peer_id_from_ed_secret(&secret);
        assert_eq!(id.len(), 64, "node ids are 64 lowercase hex chars");
        let key = ed25519_pubkey_from_peer_str(&id).expect("extract from hex");
        assert_eq!(hex::encode(key), id);
        assert_eq!(canonical_hex(&id).as_deref(), Some(id.as_str()));
        assert_eq!(canonical_hex(&id.to_uppercase()).as_deref(), Some(id.as_str()));
        assert_eq!(canonical_hex("not-an-id"), None);
    }

    fn base58_encode(input: &[u8]) -> String {
        const ALPHABET: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
        let mut digits: Vec<u8> = vec![0];
        for &byte in input {
            let mut carry = byte as u32;
            for d in digits.iter_mut() {
                let v = (*d as u32) << 8 | carry;
                *d = (v % 58) as u8;
                carry = v / 58;
            }
            while carry > 0 {
                digits.push((carry % 58) as u8);
                carry /= 58;
            }
        }
        let zeros = input.iter().take_while(|&&b| b == 0).count();
        let mut out = "1".repeat(zeros);
        for d in digits.iter().rev() {
            out.push(ALPHABET[*d as usize] as char);
        }
        out
    }

    #[test]
    fn legacy_libp2p_base58_peer_id_decodes_to_same_key() {
        let secret = [11u8; 32];
        let sk = iroh::SecretKey::from_bytes(&secret);
        let pk = *sk.public().as_bytes();
        // protobuf PublicKey { field1=Type(Ed25519=1), field2=Data(<32 bytes>) }
        let proto = [0x08u8, 0x01, 0x12, 0x20];
        let mut raw = Vec::with_capacity(36);
        raw.push(0x00); // identity multihash code
        raw.push(36); //   length = 2 header + 34 protobuf bytes
        raw.extend_from_slice(&proto);
        raw.extend_from_slice(&pk);
        let b58 = base58_encode(&raw);

        let key = ed25519_pubkey_from_peer_str(&b58).expect("decode legacy peer id");
        assert_eq!(key, pk);
        let hex = sk.public().to_string();
        assert_eq!(canonical_hex(&b58).as_deref(), Some(hex.as_str()));
        // A corrupt base58 id must be rejected.
        assert_eq!(canonical_hex(&b58[..b58.len() - 1]), None);
    }

    #[test]
    fn group_payload_signature_roundtrip() {
        use ed25519_dalek::Signer;
        let secret = [5u8; 32];
        let signing = ed25519_dalek::SigningKey::from_bytes(&secret);
        let sender = peer_id_from_ed_secret(&secret);
        let mut payload = GroupPayload {
            group_name: "t".into(),
            content_type: "text".into(),
            content: "hello".into(),
            sender_peer_id: sender.clone(),
            sender_username: "alice".into(),
            avatar_type: "pixel".into(),
            avatar_data: String::new(),
            timestamp: "2026-08-29T00:00:00Z".into(),
            msg_id: "uuid".into(),
            roster_version: 0,
            reply_to: None,
            signature: String::new(),
            mentions: Vec::new(),
        };
        // Sign exactly the way sign_group_payload does.
        let mut bytes = serde_json::to_vec(&payload).unwrap();
        let mut msg = b"cchat-g2-chat-v1\x00".to_vec();
        msg.append(&mut bytes);
        payload.signature = B64.encode(signing.sign(&msg).to_bytes());

        assert!(verify_group_payload_signature(&payload, &sender), "valid signature passes");
        assert!(!verify_group_payload_signature(&payload, &"deadbeef".repeat(8)), "wrong key rejected");
        payload.content = "tampered".into();
        assert!(!verify_group_payload_signature(&payload, &sender), "tampered content rejected");
    }

    #[tokio::test]
    async fn frame_codec_roundtrips() {
        let (mut a, mut b) = tokio::io::duplex(64 * 1024);
        write_frame(&mut a, &WireRequest::FriendReject).await.unwrap();
        let req: WireRequest = read_frame(&mut b).await.unwrap();
        assert!(matches!(req, WireRequest::FriendReject));
    }

    #[tokio::test]
    async fn frame_codec_rejects_oversized_frames() {
        let (mut a, mut b) = tokio::io::duplex(64 * 1024);
        // Bounds check trips on the length prefix before any allocation.
        a.write_all(&(MAX_FRAME as u32 + 1).to_be_bytes()).await.unwrap();
        a.write_all(&[0u8; 8]).await.unwrap();
        assert!(read_frame::<_, WireRequest>(&mut b).await.is_err());
    }

    fn relay_test_db(tag: &str) -> crate::db::Database {
        let dir = std::env::temp_dir().join(format!("cchat-relay-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::db::Database::new(&dir.join("test.db")).expect("open test db")
    }

    fn relay_urls(mode: &RelayMode) -> Vec<String> {
        mode.relay_map()
            .urls::<Vec<_>>()
            .iter()
            .map(|u| u.to_string())
            .collect()
    }

    fn assert_no_n0_relay(mode: &RelayMode) {
        let urls = relay_urls(mode);
        assert!(
            !urls.iter().any(|u| u.contains("relay.n0.iroh.link")),
            "privacy mode must never use N0 relays, got {urls:?}"
        );
    }

    fn privacy_guard(enabled: bool, allowed: Option<&str>) -> PrivacyGuard {
        PrivacyGuard {
            enabled,
            allowed_relay: allowed.map(|u| u.parse::<RelayUrl>().expect("relay url")),
        }
    }

    #[test]
    fn a_link_is_direct_only_when_a_direct_path_exists() {
        // The dot in the friend list is only allowed to be green on evidence.
        assert_eq!(classify_paths(true), LinkKind::Direct);
        // Relay-only and "no path chosen yet" both read the same: not direct.
        assert_eq!(classify_paths(false), LinkKind::Relay);
        assert_eq!(LinkKind::Direct.as_str(), "direct");
        assert_eq!(LinkKind::Relay.as_str(), "relay");
        assert_eq!(LinkKind::Failed.as_str(), "failed");
    }

    #[test]
    fn privacy_guard_allows_only_private_relay_and_direct_paths() {
        let n0: RelayUrl = "https://relay.n0.iroh.link./".parse().unwrap();
        let private: RelayUrl = "https://relay.example.com./".parse().unwrap();
        let peer = iroh::SecretKey::from_bytes(&[3u8; 32]).public();
        let direct = IncomingAddr::Ip("192.168.1.20:5000".parse().unwrap());

        // Normal mode accepts everything, including N0 relays.
        let normal = privacy_guard(false, None);
        assert!(normal.allows_relay(&n0));
        assert_eq!(
            normal.verdict(&IncomingAddr::Relay {
                url: n0.clone(),
                endpoint_id: peer
            }),
            IncomingFilterOutcome::Accept
        );

        // Privacy mode without a private relay refuses every relay but keeps
        // LAN / hole-punched direct paths.
        let p2p = privacy_guard(true, None);
        assert!(!p2p.allows_relay(&n0));
        assert_eq!(
            p2p.verdict(&IncomingAddr::Relay {
                url: n0.clone(),
                endpoint_id: peer
            }),
            IncomingFilterOutcome::Reject
        );
        assert_eq!(p2p.verdict(&direct), IncomingFilterOutcome::Accept);

        // With a private relay, only that relay is accepted.
        let custom = privacy_guard(true, Some("https://relay.example.com."));
        assert!(custom.allows_relay(&private));
        assert!(!custom.allows_relay(&n0));
        assert_eq!(
            custom.verdict(&IncomingAddr::Relay {
                url: private.clone(),
                endpoint_id: peer
            }),
            IncomingFilterOutcome::Accept
        );

        // An implicit default port and a trailing root dot compare equal.
        let port_form = privacy_guard(true, Some("https://relay.example.com:443"));
        assert!(port_form.allows_relay(&private));

        // Post-handshake defense uses the same policy on path transports.
        let relay_path = TransportAddr::Relay(n0.clone());
        assert_eq!(p2p.disallowed_relay_addr(&relay_path), Some(&n0));
        assert_eq!(p2p.disallowed_relay_addr(&TransportAddr::Ip("10.0.0.2:9000".parse().unwrap())), None);
        assert_eq!(custom.disallowed_relay_addr(&TransportAddr::Relay(private)), None);
    }

    #[test]
    fn privacy_reject_close_code_is_recognized() {
        let close = |code: u32| {
            iroh::endpoint::ConnectionError::ApplicationClosed(
                iroh::endpoint::ApplicationClose {
                    error_code: VarInt::from_u32(code),
                    reason: Bytes::new(),
                },
            )
        };
        assert!(is_privacy_close(&close(PRIVACY_REJECT_CODE)));
        assert!(!is_privacy_close(&close(0)));
    }

    #[test]
    fn privacy_guard_from_db_follows_privacy_setting() {
        let db = relay_test_db("guard-off");
        assert!(!PrivacyGuard::from_db(&db).enabled);

        let db = relay_test_db("guard-on");
        crate::user::set_setting(&db, "privacy_mode", "1");
        let guard = PrivacyGuard::from_db(&db);
        assert!(guard.enabled);
        assert!(guard.allowed_relay.is_none(), "no relay configured");

        crate::user::set_setting(&db, "relay_addr", "https://relay.example.com.");
        let guard = PrivacyGuard::from_db(&db);
        assert_eq!(
            guard.allowed_relay,
            Some("https://relay.example.com./".parse::<RelayUrl>().unwrap())
        );

        // An invalid private relay must fail closed (no relay allowed).
        crate::user::set_setting(&db, "relay_addr", "not a url");
        let guard = PrivacyGuard::from_db(&db);
        assert!(guard.enabled);
        assert!(guard.allowed_relay.is_none());
    }

    #[derive(Debug)]
    struct PrivacyTestProtocol {
        accepted: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl ProtocolHandler for PrivacyTestProtocol {
        async fn accept(
            &self,
            _connection: Connection,
        ) -> Result<(), iroh::protocol::AcceptError> {
            self.accepted
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }

    /// Real-transport check: a peer dialing only our N0 relay address is
    /// refused before the application handler runs, and the dialer receives
    /// the privacy-rejection signal that drives the GUI toast.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_privacy_filter_rejects_relay_inbound() {
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let guard = privacy_guard(true, None);

        let alice = Endpoint::builder(presets::N0)
            .relay_mode(RelayMode::Default)
            .clear_address_lookup()
            .bind()
            .await
            .expect("bind alice");
        let router = Router::builder(alice.clone())
            .incoming_filter(Arc::new(move |incoming| guard.filter_incoming(incoming)))
            .accept(
                ALPN,
                PrivacyTestProtocol {
                    accepted: accepted.clone(),
                },
            )
            .spawn();

        // Wait for a usable N0 home relay so the dial can be forced through it.
        let relay_url = tokio::time::timeout(Duration::from_secs(90), async {
            loop {
                if let Some(status) = alice
                    .home_relay_status()
                    .get()
                    .into_iter()
                    .find(|s| s.is_connected())
                {
                    break status.url().clone();
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
        .await
        .expect("alice did not connect to an N0 relay");

        let bob = Endpoint::builder(presets::N0)
            .relay_mode(RelayMode::Default)
            // No discovery: the only route to alice is the relay address below.
            .clear_address_lookup()
            .bind()
            .await
            .expect("bind bob");
        let addr = EndpointAddr::new(alice.id()).with_relay_url(relay_url);
        let err = tokio::time::timeout(Duration::from_secs(45), bob.connect(addr, ALPN))
            .await
            .expect("relay connect timed out")
            .expect_err("privacy guard must refuse a relayed connection");
        assert!(is_privacy_rejection(&err), "unexpected error: {err:?}");

        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(
            accepted.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "application handler must never run for a rejected relay connection"
        );

        router.shutdown().await.expect("router shutdown");
    }

    #[test]
    fn resolve_relay_mode_paths() {
        // ------------------------------------------------------------------
        // Normal mode (privacy off)
        // ------------------------------------------------------------------

        // Unset settings -> N0 default.
        let db = relay_test_db("unset");
        let (mode, notice) = resolve_relay_mode(&db);
        assert!(matches!(mode, RelayMode::Default) && notice.is_none());

        // Empty relay_addr is treated as "no custom relay" (the UI can clear
        // the field) -> N0 default without a warning.
        let db = relay_test_db("normal-empty");
        crate::user::set_setting(&db, "relay_addr", "  ");
        let (mode, notice) = resolve_relay_mode(&db);
        assert!(matches!(mode, RelayMode::Default) && notice.is_none());

        // Valid address -> N0 relays plus the custom relay.
        let db = relay_test_db("normal-custom-ok");
        crate::user::set_setting(&db, "relay_addr", "https://relay.example.com./");
        let (mode, notice) = resolve_relay_mode(&db);
        let urls = relay_urls(&mode);
        assert!(matches!(mode, RelayMode::Custom(_)), "got {mode:?}");
        assert!(
            urls.iter().any(|u| u.contains("relay.example.com")),
            "got {urls:?}"
        );
        assert!(
            urls.iter().any(|u| u.contains("relay.n0.iroh.link")),
            "normal mode keeps N0 relays, got {urls:?}"
        );
        assert!(notice.is_none());

        // Invalid URL -> N0 default with a warning.
        let db = relay_test_db("normal-custom-bad");
        crate::user::set_setting(&db, "relay_addr", "not a url");
        let (mode, notice) = resolve_relay_mode(&db);
        assert!(matches!(mode, RelayMode::Default));
        assert_eq!(notice.map(|n| n.reason).as_deref(), Some("invalid"));

        // Legacy relay_auto / relay_source are ignored: the address still
        // produces the union map.
        let db = relay_test_db("legacy-ignored");
        crate::user::set_setting(&db, "relay_auto", "1");
        crate::user::set_setting(&db, "relay_source", "n0");
        crate::user::set_setting(&db, "relay_addr", "https://legacy.example.com");
        let (mode, notice) = resolve_relay_mode(&db);
        let urls = relay_urls(&mode);
        assert!(
            urls.iter().any(|u| u.contains("legacy.example.com")),
            "got {urls:?}"
        );
        assert!(notice.is_none());

        // ------------------------------------------------------------------
        // Privacy mode (never N0)
        // ------------------------------------------------------------------

        // Privacy on, no relay -> relays disabled, no warning.
        let db = relay_test_db("privacy-empty");
        crate::user::set_setting(&db, "privacy_mode", "1");
        let (mode, notice) = resolve_relay_mode(&db);
        assert!(matches!(mode, RelayMode::Disabled));
        assert!(relay_urls(&mode).is_empty());
        assert!(notice.is_none());

        // Whitespace-only relay behaves like no relay.
        let db = relay_test_db("privacy-blank");
        crate::user::set_setting(&db, "privacy_mode", "1");
        crate::user::set_setting(&db, "relay_addr", "   ");
        let (mode, notice) = resolve_relay_mode(&db);
        assert!(matches!(mode, RelayMode::Disabled));
        assert_no_n0_relay(&mode);
        assert!(notice.is_none());

        // Privacy on + valid relay -> exactly that relay.
        let db = relay_test_db("privacy-custom-ok");
        crate::user::set_setting(&db, "privacy_mode", "1");
        crate::user::set_setting(&db, "relay_addr", "https://private.example.com");
        let (mode, notice) = resolve_relay_mode(&db);
        let urls = relay_urls(&mode);
        assert!(matches!(mode, RelayMode::Custom(_)), "got {mode:?}");
        assert_eq!(urls.len(), 1, "got {urls:?}");
        assert!(
            urls[0].contains("private.example.com"),
            "got {urls:?}"
        );
        assert_no_n0_relay(&mode);
        assert!(notice.is_none());

        // Privacy on + invalid relay -> relays disabled, never N0.
        let db = relay_test_db("privacy-custom-bad");
        crate::user::set_setting(&db, "privacy_mode", "1");
        crate::user::set_setting(&db, "relay_addr", "not a url");
        let (mode, notice) = resolve_relay_mode(&db);
        assert!(matches!(mode, RelayMode::Disabled));
        assert_no_n0_relay(&mode);
        assert_eq!(
            notice.map(|n| n.reason).as_deref(),
            Some("privacy-invalid")
        );

        // Privacy on ignores legacy keys even when they point at N0.
        let db = relay_test_db("privacy-legacy");
        crate::user::set_setting(&db, "privacy_mode", "1");
        crate::user::set_setting(&db, "relay_auto", "1");
        crate::user::set_setting(&db, "relay_source", "n0");
        let (mode, notice) = resolve_relay_mode(&db);
        assert!(matches!(mode, RelayMode::Disabled));
        assert_no_n0_relay(&mode);
        assert!(notice.is_none());
    }

    #[tokio::test]
    async fn disabled_relay_mode_never_assigns_a_home_relay() {
        // `RelayMode::Disabled` must remove every relay transport: an endpoint
        // bound with it can never acquire (or silently dial) an N0 relay.
        let endpoint = Endpoint::builder(presets::N0)
            .relay_mode(RelayMode::Disabled)
            .bind()
            .await
            .expect("bind privacy endpoint");
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(
            endpoint.home_relay_status().get().len(),
            0,
            "disabled relay mode must not assign a home relay"
        );
        endpoint.close().await;
    }

    // --- Dangerous-scheme hardening (settings-driven startup safety) ---------
    //
    // `RelayUrl::from_str` accepts ANY parseable URL (`ftp://…`,
    // `javascript:…`, `file://…`); such schemes would poison the relay map at
    // endpoint bind time, so they are rejected in both normal and privacy
    // mode (and never silently fall back to N0 while privacy mode is on).

    fn relay_mode_db(name: &str, addr: &str, privacy: bool) -> crate::db::Database {
        let db = relay_test_db(name);
        if privacy {
            crate::user::set_setting(&db, "privacy_mode", "1");
        }
        crate::user::set_setting(&db, "relay_addr", addr);
        db
    }

    #[test]
    fn normal_mode_rejects_dangerous_schemes() {
        let cases = ["ftp://relay.example.com", "javascript:alert(1)", "file:///etc/passwd"];
        for (i, addr) in cases.iter().enumerate() {
            let db = relay_mode_db(&format!("normal-danger-{i}"), addr, false);
            let (mode, notice) = resolve_relay_mode(&db);
            assert!(
                matches!(mode, RelayMode::Default),
                "{addr} must fall back to N0, got {mode:?}"
            );
            assert_eq!(notice.map(|n| n.reason).as_deref(), Some("invalid"));
        }
    }

    #[test]
    fn privacy_mode_rejects_dangerous_schemes() {
        let cases = ["ftp://relay.example.com", "javascript:alert(1)"];
        for (i, addr) in cases.iter().enumerate() {
            let db = relay_mode_db(&format!("privacy-danger-{i}"), addr, true);
            let (mode, notice) = resolve_relay_mode(&db);
            assert!(
                matches!(mode, RelayMode::Disabled),
                "{addr} must disable relays, got {mode:?}"
            );
            assert_eq!(
                notice.map(|n| n.reason).as_deref(),
                Some("privacy-invalid")
            );
        }
    }

    #[test]
    fn is_safe_relay_url_policy() {
        let check = |s: &str| s.parse::<RelayUrl>().map(|u| is_safe_relay_url(&u));
        assert!(check("https://relay.example.com").unwrap());
        assert!(check("http://relay.example.com").unwrap());
        assert!(!check("ftp://relay.example.com").unwrap());
        assert!(!check("javascript:alert(1)").unwrap());
        assert!(!check("file:///etc/passwd").unwrap());
    }

    #[tokio::test]
    async fn unreachable_private_relay_does_not_crash_endpoint() {
        // A syntactically valid but dead private relay must never panic the
        // endpoint: privacy mode keeps it as the only relay (never N0) and the
        // endpoint simply stays without relay connectivity.
        let db = relay_test_db("privacy-unreachable");
        crate::user::set_setting(&db, "privacy_mode", "1");
        crate::user::set_setting(&db, "relay_addr", "https://192.0.2.1:3340");
        let (mode, notice) = resolve_relay_mode(&db);
        assert!(matches!(mode, RelayMode::Custom(_)));
        assert!(notice.is_none());
        let endpoint = Endpoint::builder(presets::N0)
            .relay_mode(mode)
            .bind()
            .await
            .expect("bind with unreachable private relay");
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(
            !endpoint
                .home_relay_status()
                .get()
                .iter()
                .any(|s| s.is_connected()),
            "dead relay must simply stay unconnected"
        );
        endpoint.close().await;
    }
}
