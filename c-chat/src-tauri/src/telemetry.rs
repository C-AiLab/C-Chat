//! Dev-mode message telemetry.
//!
//! Transport metadata recorded while messages flow through the send/receive
//! pipelines, served to the GUI's dev telemetry panel via the
//! `get_message_telemetry` command. A bounded in-memory cache (FIFO, 1000
//! entries) keyed by the message UUID — nothing is persisted, this is a
//! debugging aid, not chat data.
//!
//! The receive-side capture rides INSIDE the inbound pipeline as
//! [`TelemetryStage`] (bomb 1's first real stage): the network layer resolves
//! the per-arrival transport context and the stage records it during the
//! walk. The send-side capture stays at the pipeline's exit by necessity —
//! its `size_bytes` is the ciphertext length, which only exists after
//! `encrypt_chat` (downstream of the outbound walk).

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use iroh::endpoint::TransportAddrUsage;
use iroh::TransportAddr;
use serde::Serialize;

use crate::messaging::pipeline::{InboundContext, InboundMessage, InboundStage, StageFuture, StageResult};

/// Upper bound on cached entries; oldest are evicted (FIFO).
pub const TELEMETRY_CAP: usize = 1000;

/// Wire-level metadata for one chat message, as shown in the dev panel.
#[derive(Serialize, Clone, Debug)]
pub struct MessageTelemetry {
    pub msg_id: String,
    /// "sent" | "received"
    pub direction: String,
    /// Full peer ids (the GUI truncates for display).
    pub sender: String,
    pub receiver: String,
    /// "lan" | "direct" | "relay" | "gossip" | "queued" | "unknown"
    pub transport: String,
    /// Ciphertext bytes written to / read from the wire.
    pub size_bytes: u64,
    /// Write → ack round trip in ms (send side only; receivers have no
    /// synchronized clock to measure with).
    pub latency_ms: Option<u64>,
    /// e.g. "AES-256-GCM / Verified"
    pub encryption: String,
    /// RFC3339 of when this record was taken.
    pub timestamp: String,
}

#[derive(Default)]
struct CacheInner {
    /// Insertion order for FIFO eviction.
    order: VecDeque<String>,
    map: HashMap<String, MessageTelemetry>,
}

/// Bounded telemetry cache. Lock-guarded; every operation is O(1).
#[derive(Default)]
pub struct TelemetryCache {
    inner: Mutex<CacheInner>,
}

impl TelemetryCache {
    /// Insert or overwrite an entry; evicts the oldest once the cap is hit.
    pub fn record(&self, entry: MessageTelemetry) {
        if entry.msg_id.is_empty() {
            return;
        }
        let mut g = self.inner.lock().expect("telemetry mutex");
        let key = entry.msg_id.clone();
        if g.map.insert(key.clone(), entry).is_none() {
            g.order.push_back(key);
        }
        while g.order.len() > TELEMETRY_CAP {
            if let Some(old) = g.order.pop_front() {
                g.map.remove(&old);
            }
        }
    }

    /// Patch the transport of an already recorded entry (the network layer
    /// refines "queued" → lan/direct/relay once the frame is on the wire).
    pub fn set_transport(&self, msg_id: &str, transport: &str) {
        if let Some(e) = self
            .inner
            .lock()
            .expect("telemetry mutex")
            .map
            .get_mut(msg_id)
        {
            e.transport = transport.to_string();
        }
    }

    /// Patch the measured write→ack latency (send side).
    pub fn set_latency(&self, msg_id: &str, ms: u64) {
        if let Some(e) = self
            .inner
            .lock()
            .expect("telemetry mutex")
            .map
            .get_mut(msg_id)
        {
            e.latency_ms = Some(ms);
        }
    }

    pub fn get(&self, msg_id: &str) -> Option<MessageTelemetry> {
        self.inner
            .lock()
            .expect("telemetry mutex")
            .map
            .get(msg_id)
            .cloned()
    }
}

/// Best-effort transport classification for a live connection to `peer`:
/// iroh's active transport address decides. An active IP address in a private
/// range is a LAN hop, an active public IP is direct P2P, and a relay
/// address means the N0 relay tunnel is carrying the traffic.
pub async fn transport_of(endpoint: &iroh::Endpoint, peer: &iroh::EndpointId) -> &'static str {
    let Some(info) = endpoint.remote_info(*peer).await else {
        return "unknown";
    };
    let mut best = "unknown";
    for addr in info.addrs() {
        if !matches!(addr.usage(), TransportAddrUsage::Active) {
            continue;
        }
        match addr.addr() {
            TransportAddr::Ip(ip) => {
                // An active direct IP beats the relay — return immediately.
                return if is_lan(ip.ip()) { "lan" } else { "direct" };
            }
            TransportAddr::Relay(_) => best = "relay",
            _ => {}
        }
    }
    best
}

/// Private/loopback/link-local ranges count as LAN (same local network).
fn is_lan(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_loopback() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            v6.is_loopback() || (s[0] & 0xfe80) == 0xfe80
        }
    }
}

// ---------------------------------------------------------------------------
// TelemetryStage — the inbound pipeline's first real stage (bomb 1)
// ---------------------------------------------------------------------------

/// The inbound pipeline's first real stage. Records the arrival into the
/// dev telemetry cache using the transport context the network layer
/// resolved before the walk, then passes the message on untouched. This is
/// the exact capture that used to be a direct `TelemetryCache::record` call
/// after the pipeline — same fields, same values, now inside the walk so
/// the pipeline observes real traffic instead of forwarding into the void.
pub struct TelemetryStage {
    pub cache: Arc<TelemetryCache>,
}

impl InboundStage for TelemetryStage {
    fn process(&self, ctx: &InboundContext, msg: InboundMessage) -> StageFuture<InboundMessage> {
        self.cache.record(MessageTelemetry {
            msg_id: msg.msg_id.clone(),
            direction: "received".into(),
            sender: ctx.authenticated_peer.clone(),
            receiver: ctx.local_peer.clone(),
            transport: ctx.transport.clone(),
            size_bytes: ctx.wire_bytes,
            latency_ms: None,
            encryption: "AES-256-GCM / Verified".into(),
            timestamp: chrono::Utc::now().to_rfc3339(),
        });
        Box::pin(async move { StageResult::Pass(msg) })
    }
}
