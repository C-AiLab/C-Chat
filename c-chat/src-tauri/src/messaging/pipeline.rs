// Message pipeline — the v1.0 Hyper-Extension interception seam (bomb 1).
//
// The direct-message send/receive paths used to go straight from "payload
// assembled" to "hand to iroh". This module makes that hop an explicit
// pipeline of stages. The outbound pipeline holds exactly one
// `PassthroughStage` today; the inbound pipeline's first (and so far only)
// real stage is `TelemetryStage` — the dev-mode telemetry capture that used
// to sit as a direct call beside the pipeline now rides inside it, so the
// walk is a live data path, not a skeleton.
//
// Semantics (modeled after Minecraft-Fabric's PASS / FAIL / SUCCESS):
//   Pass(msg)    — hand `msg` to the next stage (identity by default).
//   Drop         — terminate the walk; the message is NOT delivered. On the
//                  outbound side the local DB row survives (already stored);
//                  on the inbound side nothing is stored.
//   Replace(msg) — terminate the walk; `msg` (a rewritten copy) continues
//                  to the transport / storage instead of the original.
//
// Group traffic (`GroupPayload` over the signed group envelope) is a
// different wire unit and deliberately NOT piped yet — see the
// TODO(Hyper-Extension) notes at `publish_group_envelope` and
// `store_incoming_group_message`.

use std::sync::{Arc, RwLock};

use futures::future::BoxFuture;

use crate::network::ChatPayload;

/// The message unit of the outbound walk: the fully assembled, still
/// plaintext payload that is about to be E2E-encrypted and handed to iroh.
pub type OutboundMessage = ChatPayload;

/// The message unit of the inbound walk: a decrypted, dedup-checked direct
/// message right before it is stored and surfaced to the UI.
pub type InboundMessage = ChatPayload;

/// Per-message transport context, resolved by the network layer BEFORE the
/// inbound walk starts and handed to every stage read-only. Stages observe
/// where the message came from (the authenticated connection peer, the live
/// transport classification, the wire size) without ever touching the
/// endpoint, the database or any other ambient state.
#[derive(Debug, Clone)]
pub struct InboundContext {
    /// The authenticated iroh peer the frame arrived on — NOT the
    /// self-reported `sender_peer_id` field of the payload (a lying sender
    /// must not be able to spoof telemetry or extension stages).
    pub authenticated_peer: String,
    /// This host's own peer id (the message's receiver).
    pub local_peer: String,
    /// Transport classification of the connection ("lan" | "direct" |
    /// "relay" | ...), resolved via `telemetry::transport_of` before the walk.
    pub transport: String,
    /// Ciphertext bytes read from the wire for this frame.
    pub wire_bytes: u64,
}

/// Alias for the boxed future every stage returns (async fn in trait objects
/// without pulling in the `async-trait` macro crate).
pub type StageFuture<T> = BoxFuture<'static, StageResult<T>>;

/// What a stage decided about the message flowing through it.
pub enum StageResult<T> {
    /// Continue the walk with this (possibly the same) message.
    Pass(T),
    /// Stop the walk; the message is silently not delivered/stored.
    Drop,
    /// Stop the walk; this rewritten message continues in place of the
    /// original (short-circuit: later stages do not run).
    Replace(T),
}

/// Final verdict of a full pipeline walk, as consumed by the call site.
pub enum PipelineOutcome<T> {
    /// The message (possibly rewritten by a `Replace`) continues downstream.
    Delivered(T),
    /// Some stage dropped it; downstream must not see it.
    Dropped,
}

/// One outbound interception stage. Implemented by the built-in
/// `PassthroughStage` today; Hyper-Extensions will implement this trait in
/// v1.0 to observe/rewrite outgoing direct messages before encryption.
pub trait MessageStage: Send + Sync {
    fn process(&self, msg: OutboundMessage) -> StageFuture<OutboundMessage>;
}

/// One inbound interception stage: runs on decrypted, friend-checked,
/// dedupe-checked direct messages just before they are stored. The context
/// carries the transport-layer facts of this arrival; the stage gets the
/// message by value and answers Pass/Drop/Replace as usual.
pub trait InboundStage: Send + Sync {
    fn process(&self, ctx: &InboundContext, msg: InboundMessage) -> StageFuture<InboundMessage>;
}

/// The no-op stage every pipeline is born with. Returning the message
/// unchanged keeps today's behavior exactly as it was before the pipeline
/// existed.
pub struct PassthroughStage;

impl MessageStage for PassthroughStage {
    fn process(&self, msg: OutboundMessage) -> StageFuture<OutboundMessage> {
        Box::pin(async move { StageResult::Pass(msg) })
    }
}

/// Inbound passthrough twin was retired when TelemetryStage became the
/// inbound pipeline's default first stage — an empty stage list (`Default`)
/// already covers the "nothing registered" passthrough semantics.

/// Walks outbound direct-message payloads through the registered stages.
/// An empty stage list is equivalent to a single passthrough stage.
#[derive(Default)]
pub struct MessagePipeline {
    stages: RwLock<Vec<Arc<dyn MessageStage>>>,
}

/// Walks inbound direct-message payloads through the registered stages.
#[derive(Default)]
pub struct InboundPipeline {
    stages: RwLock<Vec<Arc<dyn InboundStage>>>,
}

impl MessagePipeline {
    /// The pipeline used by the real app: exactly one passthrough stage,
    /// i.e. behavior identical to having no pipeline at all.
    pub fn new() -> Self {
        Self {
            stages: RwLock::new(vec![Arc::new(PassthroughStage)]),
        }
    }

    /// Run `msg` through every stage in order. `Pass` chains to the next
    /// stage; `Drop` and `Replace` short-circuit the walk (Fabric's
    /// FAIL/SUCCESS split — a rewrite is final, later stages cannot veto
    /// or re-observe it).
    pub async fn run(&self, msg: OutboundMessage) -> PipelineOutcome<OutboundMessage> {
        // Clone the stage list out of the lock so no guard is ever held
        // across an await point.
        let stages: Vec<Arc<dyn MessageStage>> =
            self.stages.read().expect("pipeline lock").clone();
        let mut msg = msg;
        for stage in stages {
            match stage.process(msg).await {
                StageResult::Pass(m) => msg = m,
                StageResult::Drop => return PipelineOutcome::Dropped,
                StageResult::Replace(m) => return PipelineOutcome::Delivered(m),
            }
        }
        PipelineOutcome::Delivered(msg)
    }

    // TODO(Hyper-Extension): expose stage registration to the L4 extension
    // loader (v1.0). Registration will be gated on a HYPER-level manifest
    // declaring `pipelines.interceptOutbound` plus explicit user consent.
    #[allow(dead_code)]
    pub fn register_stage(&self, stage: Arc<dyn MessageStage>) {
        self.stages.write().expect("pipeline lock").push(stage);
    }
}

impl InboundPipeline {
    /// The pipeline the real app runs: `TelemetryStage` is the first (and so
    /// far only) real stage — the receive-side telemetry capture that used to
    /// be a direct `TelemetryCache::record` call after the walk now happens
    /// inside it, so the inbound walk is a live data path from day one.
    pub fn new(telemetry: std::sync::Arc<crate::telemetry::TelemetryCache>) -> Self {
        Self {
            stages: RwLock::new(vec![Arc::new(crate::telemetry::TelemetryStage {
                cache: telemetry,
            })]),
        }
    }

    /// Inbound twin of `MessagePipeline::run`, with the per-arrival transport
    /// context resolved up front by the caller.
    pub async fn run(&self, ctx: &InboundContext, msg: InboundMessage) -> PipelineOutcome<InboundMessage> {
        let stages: Vec<Arc<dyn InboundStage>> =
            self.stages.read().expect("pipeline lock").clone();
        let mut msg = msg;
        for stage in stages {
            match stage.process(ctx, msg).await {
                StageResult::Pass(m) => msg = m,
                StageResult::Drop => return PipelineOutcome::Dropped,
                StageResult::Replace(m) => return PipelineOutcome::Delivered(m),
            }
        }
        PipelineOutcome::Delivered(msg)
    }

    // TODO(Hyper-Extension): expose stage registration to the L4 extension
    // loader (v1.0), gated on `pipelines.interceptInbound` + user consent.
    #[allow(dead_code)]
    pub fn register_stage(&self, stage: Arc<dyn InboundStage>) {
        self.stages.write().expect("pipeline lock").push(stage);
    }
}

// ---------------------------------------------------------------------------
// Tests — the invariant this whole refactor stands on: with only the
// default stage(s) registered, a message exits the pipeline byte-identical.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(msg_id: &str) -> ChatPayload {
        ChatPayload {
            chat_id: "peer-abc".into(),
            chat_type: "direct".into(),
            content_type: "text".into(),
            content: "hello pipeline".into(),
            file_name: None,
            file_size: None,
            thumbnail: None,
            sender_peer_id: "peer-me".into(),
            sender_username: "me".into(),
            timestamp: "2026-11-16T00:00:00Z".into(),
            msg_id: msg_id.into(),
            mentions: Vec::new(),
            via: None,
            reply_to: None,
        }
    }

    fn json_of(p: &ChatPayload) -> String {
        serde_json::to_string(p).expect("serialize payload")
    }

    fn inbound_ctx() -> InboundContext {
        InboundContext {
            authenticated_peer: "peer-abc".into(),
            local_peer: "peer-me".into(),
            transport: "lan".into(),
            wire_bytes: 512,
        }
    }

    /// A pipeline with zero stages must behave like a passthrough — the
    /// "nothing registered" degenerate case.
    #[tokio::test]
    async fn empty_pipeline_is_passthrough() {
        let out = MessagePipeline::default().run(sample("m1")).await;
        let PipelineOutcome::Delivered(m) = out else {
            panic!("empty pipeline must deliver");
        };
        assert_eq!(json_of(&m), json_of(&sample("m1")));

        let out = InboundPipeline::default().run(&inbound_ctx(), sample("m2")).await;
        let PipelineOutcome::Delivered(m) = out else {
            panic!("empty pipeline must deliver");
        };
        assert_eq!(json_of(&m), json_of(&sample("m2")));
    }

    /// The default constructions are the app's state today: the outbound
    /// pipeline holds one PassthroughStage, the inbound pipeline holds one
    /// TelemetryStage — either way the message comes out byte-identical and
    /// (inbound) a telemetry entry lands in the cache.
    #[tokio::test]
    async fn default_pipeline_is_identity() {
        let out = MessagePipeline::new().run(sample("m3")).await;
        let PipelineOutcome::Delivered(m) = out else {
            panic!("default pipeline must deliver");
        };
        assert_eq!(json_of(&m), json_of(&sample("m3")));

        let cache = std::sync::Arc::new(crate::telemetry::TelemetryCache::default());
        let out = InboundPipeline::new(cache.clone()).run(&inbound_ctx(), sample("m4")).await;
        let PipelineOutcome::Delivered(m) = out else {
            panic!("default pipeline must deliver");
        };
        assert_eq!(json_of(&m), json_of(&sample("m4")));
        // TelemetryStage recorded the arrival with the transport context.
        let t = cache.get("m4").expect("telemetry recorded by the stage");
        assert_eq!(t.direction, "received");
        assert_eq!(t.sender, "peer-abc");
        assert_eq!(t.receiver, "peer-me");
        assert_eq!(t.transport, "lan");
        assert_eq!(t.size_bytes, 512);
        assert_eq!(t.encryption, "AES-256-GCM / Verified");
    }

    struct DropStage;
    impl MessageStage for DropStage {
        fn process(&self, _msg: OutboundMessage) -> StageFuture<OutboundMessage> {
            Box::pin(async { StageResult::Drop })
        }
    }

    struct RewriteStage;
    impl MessageStage for RewriteStage {
        fn process(&self, mut msg: OutboundMessage) -> StageFuture<OutboundMessage> {
            Box::pin(async move {
                msg.content = format!("[rewritten] {}", msg.content);
                StageResult::Replace(msg)
            })
        }
    }

    struct MarkerStage;
    impl MessageStage for MarkerStage {
        fn process(&self, msg: OutboundMessage) -> StageFuture<OutboundMessage> {
            Box::pin(async move { StageResult::Pass(msg) })
        }
    }

    /// Drop short-circuits: a Drop stage ahead of anything else wins and
    /// the message never leaves the pipeline.
    #[tokio::test]
    async fn drop_short_circuits() {
        let p = MessagePipeline::default();
        p.register_stage(Arc::new(DropStage));
        match p.run(sample("m5")).await {
            PipelineOutcome::Dropped => {}
            PipelineOutcome::Delivered(_) => panic!("must be dropped"),
        }
    }

    /// Replace short-circuits: stages registered after the rewriting one
    /// never see the message, and the rewritten copy is what comes out.
    #[tokio::test]
    async fn replace_short_circuits_and_wins() {
        let p = MessagePipeline::default();
        p.register_stage(Arc::new(RewriteStage));
        // Registered later; a correct short-circuit means its Pass result
        // can never influence the outcome.
        p.register_stage(Arc::new(MarkerStage));
        let out = p.run(sample("m6")).await;
        let PipelineOutcome::Delivered(m) = out else {
            panic!("replace must deliver");
        };
        assert_eq!(m.content, "[rewritten] hello pipeline");
    }

    /// Several Pass stages chain in registration order.
    #[tokio::test]
    async fn pass_stages_chain_in_order() {
        let p = MessagePipeline::default();
        p.register_stage(Arc::new(MarkerStage));
        p.register_stage(Arc::new(MarkerStage));
        let out = p.run(sample("m7")).await;
        let PipelineOutcome::Delivered(m) = out else {
            panic!("chained passes must deliver");
        };
        assert_eq!(json_of(&m), json_of(&sample("m7")));
    }
}
