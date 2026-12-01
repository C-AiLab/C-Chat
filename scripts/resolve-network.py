#!/usr/bin/env python3
"""Resolve the 14 conflict blocks in /home/z/my-project/mwt/src-tauri/src/network/mod.rs.

Merge policy (base = v0.9.0, ours = master privacy/hardening line, theirs =
sandbox multi-account/P1/P2 line):
  - Privacy guard, privacy close codes, new relay model (privacy + union):
    port MASTER's implementation wholesale.
  - Relay model keeps the sandbox hardening (is_safe_relay_url scheme guard)
    applied to both parse sites of master's resolve_relay_mode.
  - NetCommand: sandbox CancelQueuedChat + master Publish-with-reply.
  - Shutdown variant: sandbox signature (oneshot, used by account switch).
  - Status watcher: sandbox run_until watcher, enhanced with master's
    criteria (peer connections, privacy mode, ever_online, flush_group_queue,
    per-tick relay_active). Master's duplicate ever_online monitor is removed.
  - Teardown: sandbox version + master's explicit endpoint close.
  - Tests: master's new-model relay/privacy tests replace the sandbox
    old-model (relay_auto/relay_source) tests; dangerous-scheme tests are
    re-added against the new model.
"""
import re
import sys

PATH = "/home/z/my-project/mwt/src-tauri/src/network/mod.rs"
src = open(PATH).read()

# ---- parse conflict blocks -------------------------------------------------
lines = src.split("\n")
blocks = []  # (start_idx, end_idx, ours_lines, theirs_lines)
i = 0
while i < len(lines):
    if lines[i].startswith("<<<<<<<"):
        ours, theirs = [], []
        j = i + 1
        while not lines[j].startswith("======="):
            ours.append(lines[j])
            j += 1
        j += 1
        while not lines[j].startswith(">>>>>>>"):
            theirs.append(lines[j])
            j += 1
        blocks.append((i, j, ours, theirs))
        i = j + 1
    else:
        i += 1

print(f"conflict blocks found: {len(blocks)}")
if len(blocks) != 14:
    sys.exit("expected 14 blocks")

R = {}  # resolved text per block index

R[1] = """/// QUIC application close code sent when privacy mode refuses a relayed
/// inbound connection (0x43505256 is ASCII "CPRV").
const PRIVACY_REJECT_CODE: u32 = 0x4350_5256;
/// Human-readable reason that accompanies [`PRIVACY_REJECT_CODE`].
const PRIVACY_REJECT_REASON: &[u8] = b"privacy mode: relayed connection refused";
/// Sentinel returned to callers when a peer's privacy guard refused our
/// relayed connection. The frontend maps it to a dedicated explanation.
pub const PRIVACY_REJECTED: &str = "privacy_rejected";

/// P2-2: how long the status watcher stays amber ("connecting") after the
/// endpoint binds before an un-discovered relay flips the lamp to offline.
const NET_CONNECT_GRACE: Duration = Duration::from_secs(20);"""

R[2] = """    /// Recall interception: physically drop a STILL-QUEUED encrypted chat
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
    Publish { topic: String, data: Vec<u8>, reply: Option<oneshot::Sender<Result<(), String>>> },"""

R[3] = """    /// Stop the network loop and fully release its endpoints (ports). The
    /// reply fires only after the router/endpoint teardown completed, so a
    /// new endpoint can safely bind right after. Used by account switching.
    Shutdown { reply: oneshot::Sender<()> },"""

R[4] = """                    "UPDATE messages SET is_sent = 1, delivery_state = 'sent' WHERE id = ?1",
                    &[&row_id],"""

R[5] = """                    &events::MessageStatus {
                        id: row_id,
                        is_sent: true,
                        delivery_state: Some("sent".into()),
                    },"""

R[6] = """        NetCommand::CancelQueuedChat { peer, msg_row_id, reply } => {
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
        }"""

R[7] = """        // Shutdown never reaches `handle_command`: the main loop intercepts
        // it to exit. Keep a defensive no-op arm for exhaustiveness.
        NetCommand::Shutdown { .. } => {}"""

R[8] = """/// Persisted privacy-mode flag. Only the literal `"1"` enables it, so a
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
}"""

R[9] = """    let endpoint_for_shutdown = endpoint.clone();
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
"""

R[10] = """                let Some(cmd) = maybe_cmd else { break };
                // Shutdown is handled here (not in `handle_command`) so the
                // loop exits before any further command processing.
                if let NetCommand::Shutdown { reply } = cmd {
                    info!("Network shutdown requested");
                    shutdown_reply = Some(reply);
                    break;
                }
                handle_command(hub.clone(), cmd).await;"""

R[12] = """fn send_group_receipt(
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
) {"""

R[13] = """    // Recall control payload: flip the matching row (or cache it for a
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
    let mut row = groups::store_incoming_group_message(&state.db, topic, &payload);
    // Out-of-order recall: flip the fresh row before the UI sees it.
    row = messaging::reconcile_pending_recall(&state.db, &row);"""

R[14] = """    #[tokio::test]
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
    }"""

# Block 11: theirs + explicit endpoint close insert.
ours11, theirs11 = blocks[10][2], blocks[10][3]
theirs_txt = "\n".join(theirs11)
marker = """    if let Err(e) = router.shutdown().await {
        warn!(error = ?e, "router shutdown error");
    }
"""
insert = """    if let Err(e) = router.shutdown().await {
        warn!(error = ?e, "router shutdown error");
    }
    // Belt and braces: router.shutdown() should have closed the endpoint;
    // close it explicitly so every QUIC connection is guaranteed torn down
    // before the reply fires (account switch binds a new endpoint right
    // after).
    endpoint_for_shutdown.close().await;
"""
if marker not in theirs_txt:
    sys.exit("block 11: router.shutdown marker not found in theirs side")
R[11] = theirs_txt.replace(marker, insert)

# ---- apply -----------------------------------------------------------------
out = []
pos = 0
for idx, (start, end, ours, theirs) in enumerate(blocks):
    bno = idx + 1
    out.extend(lines[pos:start])
    if bno in R:
        out.extend(R[bno].split("\n"))
    else:
        sys.exit(f"no resolution for block {bno}")
    pos = end + 1
out.extend(lines[pos:])
resolved = "\n".join(out)

# ---- post-processing -------------------------------------------------------
# 1. Remove master's duplicate ever_online monitor (my enhanced watcher in
#    block 9 covers everything it did).
mon_start = "    // Real connectivity monitor."
mon_end = "    // Restore persisted fire-and-forget requests (survive restarts)."
i = resolved.find(mon_start)
j = resolved.find(mon_end)
if i == -1 or j == -1 or j < i:
    sys.exit("monitor block markers not found")
resolved = resolved[:i] + resolved[j:]

# 2. Endpoint-build-failure path: master's NetworkStatus calls -> string model.
old = """            state.set_network_status(NetworkStatus::Offline);
            events::emit_event(&app, events::NETWORK_STATUS, &NetworkStatus::Offline.as_str());
            return;"""
new = """            if let Ok(mut slot) = state.net_status.lock() {
                *slot = "offline".to_string();
            }
            events::emit_event(&app, events::NET_STATUS, &"offline".to_string());
            return;"""
if old not in resolved:
    sys.exit("endpoint-build-failure markers not found")
resolved = resolved.replace(old, new)

# 3. The stale set_relay_active(true) comment block that belonged to the
#    removed v0.9.0 line (if the auto-merge left the comment orphaned).
resolved = resolved.replace(
    """    // The N0 preset always configures n0 relay(s), so the transport is
    // unconditionally routable. Mirrored for consumers of relay_active().
    hub.state.set_relay_active(true);
""",
    "")

open(PATH, "w").write(resolved)

# ---- verify ----------------------------------------------------------------
bad = [l for l in resolved.split("\n") if l.startswith(("<<<<<<<", "=======", ">>>>>>>"))]
print("conflict markers left:", len(bad))
for probe in ["NetworkStatus", "NETWORK_STATUS", "set_network_status"]:
    hits = [n + 1 for n, l in enumerate(resolved.split("\n")) if probe in l]
    print(f"{probe}: {hits if hits else 'none'}")
for must in [
    "PRIVACY_REJECT_CODE", "PrivacyGuard", "is_privacy_rejection",
    "incoming_filter", "flush_group_queue", "CancelQueuedChat",
    "reply: Option<oneshot::Sender<Result<(), String>>>",
    "endpoint_for_shutdown.close().await", "NET_CONNECT_GRACE",
    "send_group_receipt", "answer_join", "is_safe_relay_url",
    "delivery_state", "ever_online", "GroupJoinHello",
]:
    if must not in resolved:
        sys.exit(f"MISSING after resolve: {must}")
print("key markers: all present")
print("lines:", len(resolved.split("\n")))
