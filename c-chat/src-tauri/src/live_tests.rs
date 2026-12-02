#![cfg(test)]

//! Live real-machine E2E verification against real iroh transport.
//!
//! Two isolated peers (separate AppState / identity / DB / iroh endpoint) run
//! in one process, each with its own `network::run_network` loop over a real
//! (non-loopback) iroh stack: N0 relay + mDNS + hole punching. The flows below
//! exercise the exact functions the GUI calls, minus the thin `#[tauri::command]`
//! wrappers (which are non-generic over the runtime and are covered by
//! compile-time + protocol-level tests).
//!
//! Requirements: network access (n0 relay + DNS discovery). Run with:
//!   cargo test --release -- --test-threads=1 --nocapture live_

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use tokio::sync::mpsc;
use x25519_dalek::StaticSecret;

use crate::files;
use crate::friends;
use crate::groups;
use crate::messaging;
use crate::network::{self, NetCommand, WireRequest};
use crate::AppState;

/// Peer under test: its state plus the network-loop task handle.
struct Peer {
    state: Arc<AppState>,
    task: tokio::task::JoinHandle<()>,
    dir: PathBuf,
}

impl Peer {
    fn id(&self) -> String {
        self.state.peer_id_str.clone()
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Deterministic pseudo-random bytes so a 256 KB file is reproducible.
fn seeded_bytes(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed ^ 0x9E3779B97F4A7C15;
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        out.push((state & 0xFF) as u8);
    }
    out
}

/// Encode a canonical hex peer id as the legacy libp2p base58 identity: the
/// ed25519 key wrapped in a protobuf PublicKey inside an identity multihash, as
/// old C-Chat versions displayed/stored it.
fn legacy_base58(hex_id: &str) -> String {
    fn encode(input: &[u8]) -> String {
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
    let mut raw = Vec::with_capacity(36);
    raw.push(0x00); // identity multihash
    raw.push(36); //   2 header + 34 protobuf bytes
    raw.extend_from_slice(&[0x08u8, 0x01, 0x12, 0x20]); // PublicKey{ed25519}
    raw.extend_from_slice(&hex::decode(hex_id).expect("hex id"));
    encode(&raw)
}

/// Local data dir for a peer (unique per process to survive repeated runs).
fn peer_dir(tag: &str) -> PathBuf {
    let mut dir = std::env::temp_dir().join(format!("cchat-live-{tag}"));
    dir.push(std::process::id().to_string());
    dir
}

/// Build an isolated peer (db, identity, x25519, iroh keypair) and start its
/// real network loop against a mock Tauri app handle.
async fn launch_peer(
    tag: &str,
    seed: u8,
    app_handle: &tauri::AppHandle<tauri::test::MockRuntime>,
) -> Peer {
    let dir = peer_dir(tag);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create peer dir");

    let seed_bytes = [seed; 32];
    let database = crate::db::Database::init(&dir.join("data.db")).expect("open db");
    // The on-disk ed25519 identity must match the iroh keypair seed so group
    // op signatures (identity.public_key_bytes) verify against peer_id_str.
    std::fs::write(dir.join("identity.key"), seed_bytes).unwrap();
    let identity = crate::crypto::Identity::load_or_generate(&dir.join("identity.key"))
        .expect("identity key");
    let (iroh_secret, iroh_public) = {
        let s = iroh::SecretKey::from_bytes(&seed_bytes);
        (s.clone(), s.public())
    };
    let peer_id_str = iroh_public.to_string();

    let x_secret = StaticSecret::from([seed.wrapping_mul(37); 32]);
    let x_pub = x25519_dalek::PublicKey::from(&x_secret);

    let (net_tx, net_rx) = mpsc::unbounded_channel();

    let telemetry = std::sync::Arc::new(crate::telemetry::TelemetryCache::default());
    let state = Arc::new(AppState {
        db: database,
        identity,
        iroh_secret,
        iroh_public,
        x_secret,
        x_pub,
        peer_id_str: peer_id_str.clone(),
        net_tx,
        // Bomb 1: outbound passthrough-only; inbound walks through
        // TelemetryStage first — receive-side telemetry rides the pipeline.
        outbound_pipeline: crate::messaging::MessagePipeline::new(),
        inbound_pipeline: crate::messaging::InboundPipeline::new(telemetry.clone()),
        account_id: tag.to_string(),
        data_dir: dir.clone(),
        username: Mutex::new(Some(tag.to_string())),
        avatar: Mutex::new(("pixel".to_string(), String::new())),
        sessions: Mutex::new(HashMap::new()),
        discovered: Mutex::new(HashMap::new()),
        online: Mutex::new(HashSet::new()),
        links: Mutex::new(HashMap::new()),
        live_ever: Mutex::new(HashSet::new()),
        transfers: files::TransferRegistry::new(),
        pending_joins: Mutex::new(HashMap::new()),
        logged_in: AtomicBool::new(false),
        relay_active: AtomicBool::new(false),
        shutting_down: AtomicBool::new(false),
        relay_fallback_notice: Mutex::new(None),
        privacy_mode_active: AtomicBool::new(false),
        net_status: Mutex::new("connecting".to_string()),
        telemetry,
    });

    let task = tokio::spawn(network::run_network(
        state.clone(),
        app_handle.clone(),
        net_rx,
    ));

    // Let the endpoint bind before returning.
    tokio::time::sleep(Duration::from_millis(1500)).await;

    Peer { state, task, dir }
}

/// Poll `pred` until true or until `timeout` elapses (every 250ms).
async fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if pred() {
            return true;
        }
        if start.elapsed() > timeout {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn friends_of(db: &crate::db::Database) -> Vec<friends::FriendRow> {
    friends::get_friends(db)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn live_dual_peer_full_flow() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_new(
                "warn,cchat=info,network=debug,iroh=info,iroh-gossip=info,iroh-blobs=info,hoist=info",
            )
            .unwrap(),
        )
        .try_init();

    // Fast roster anti-entropy so the self-heal scenarios below converge on a
    // test-friendly timescale (the network loop re-reads this when it starts).
    // Respect an externally-set value (used for the negative control: a huge
    // interval proves no periodic sync => no self-heal).
    if std::env::var_os("CCHAT_ROSTER_SYNC_SECS").is_none() {
        std::env::set_var("CCHAT_ROSTER_SYNC_SECS", "3");
    }

    let app = tauri::test::mock_app();
    let handle = app.handle();

    let alice = launch_peer("alice", 7, &handle).await;
    let bob = launch_peer("bob", 9, &handle).await;

    println!("ALICE node id: {}", alice.id());
    println!("BOB node id:   {}", bob.id());
    assert_ne!(alice.id(), bob.id(), "peers must have distinct identities");

    // ------------------------------------------------------------------
    // 1. Friend request A -> B, B accepts (both directions confirmed).
    // ------------------------------------------------------------------
    let a_own_profile = alice.state.own_profile().expect("alice profile");
    friends::add_outgoing_request(&alice.state.db, bob.id());
    alice
        .state
        .net_tx
        .send(NetCommand::DeliverOnConnect {
            peer: bob.id(),
            req: WireRequest::FriendRequest(a_own_profile),
        })
        .unwrap();

    // B must see an inbound request and answer.
    let ok = wait_until(Duration::from_secs(90), || {
        friends_of(&bob.state.db)
            .iter()
            .any(|f| f.peer_id == alice.id() && !f.is_accepted && f.is_incoming)
    })
    .await;
    assert!(ok, "B never received A's friend request (no path between peers?)");

    let incoming = friends_of(&bob.state.db)
        .into_iter()
        .find(|f| f.peer_id == alice.id() && f.is_incoming)
        .unwrap();
    assert_eq!(incoming.username, "alice");

    let b_own_profile = bob.state.own_profile().expect("bob profile");
    assert!(
        friends::accept_incoming(&bob.state.db, alice.id()).is_some(),
        "B was not able to accept the request"
    );
    bob.state
        .net_tx
        .send(NetCommand::DeliverOnConnect {
            peer: alice.id(),
            req: WireRequest::FriendAccept(b_own_profile),
        })
        .unwrap();

    let ok = wait_until(Duration::from_secs(60), || {
        friends_of(&alice.state.db)
            .iter()
            .any(|f| f.peer_id == bob.id() && f.is_accepted)
            && friends_of(&bob.state.db)
                .iter()
                .any(|f| f.peer_id == alice.id() && f.is_accepted)
    })
    .await;
    assert!(ok, "friendship never became mutual on both sides");

    // Both peers should report each other online after the dial completes.
    let ok = wait_until(Duration::from_secs(60), || {
        alice
            .state
            .online
            .lock()
            .unwrap()
            .contains(&bob.id())
            && bob.state.online.lock().unwrap().contains(&alice.id())
    })
    .await;
    assert!(ok, "peers did not report each other online (transport failed)");

    // Connection now established: the peer's addresses (relay + direct) must
    // have been persisted by `attach_connection`.
    let known: Vec<_> = alice.state.db.load_all_known_addresses();
    println!("A knows {} address rows for B", known.len());
    for (p, addr) in &known {
        println!("  A->B known addr: {p} => {addr}");
    }
    assert!(
        known.iter().any(|(p, _)| *p == bob.id()),
        "A did not persist B's addresses after connecting"
    );

    // Legacy interop: a libp2p-style base58 peer id (the format old versions
    // pasted as friend ids) must normalize to the same canonical hex the app
    // now uses everywhere. The app boundary (commands::add_friend) canonicalizes
    // before touching the DB, keeping storage/pairing hex-only.
    assert_eq!(
        network::canonical_hex(&legacy_base58(&bob.id())).as_deref(),
        Some(bob.id().as_str()),
        "legacy base58 id must map onto the iroh canonical hex id"
    );

    // ------------------------------------------------------------------
    // 2. Direct text both directions; exactly-once delivery.
    // ------------------------------------------------------------------
    let msg_ab = "hello from alice, over real iroh";
    messaging::send_direct(&alice.state, &handle, &bob.id(), msg_ab)
        .await
        .expect("alice->bob send");
    let msg_ba = "hi alice, bob here";
    messaging::send_direct(&bob.state, &handle, &alice.id(), msg_ba)
        .await
        .expect("bob->alice send");

    let ok = wait_until(Duration::from_secs(30), || {
        messaging::get_messages(&bob.state.db, &alice.id(), 100, 0)
            .iter()
            .any(|m| m.content == msg_ab)
            && messaging::get_messages(&alice.state.db, &bob.id(), 100, 0)
                .iter()
                .any(|m| m.content == msg_ba)
    })
    .await;
    assert!(ok, "direct messages were not delivered");

    // Exactly one copy of each.
    let b_side: Vec<_> = messaging::get_messages(&bob.state.db, &alice.id(), 100, 0);
    assert_eq!(
        b_side.iter().filter(|m| m.content == msg_ab).count(),
        1,
        "A->B message duplicated on B"
    );
    let a_side: Vec<_> = messaging::get_messages(&alice.state.db, &bob.id(), 100, 0);
    assert_eq!(
        a_side.iter().filter(|m| m.content == msg_ba).count(),
        1,
        "B->A message duplicated on A"
    );

    // Sender-side is_sent flips once the peer acknowledges.
    let ok = wait_until(Duration::from_secs(30), || {
        a_side.iter().any(|m| m.content == msg_ab && m.is_sent)
            && b_side.iter().any(|m| m.content == msg_ba && m.is_sent)
    })
    .await;
    assert!(ok, "sender-side delivery status did not flip to is_sent=1");

    // ------------------------------------------------------------------
    // 3. Burst of 10 rapid messages: no duplicates, no loss, distinct rows.
    // ------------------------------------------------------------------
    for i in 0..10 {
        messaging::send_direct(&alice.state, &handle, &bob.id(), &format!("burst-{i}"))
            .await
            .expect("burst send");
    }
    let ok = wait_until(Duration::from_secs(60), || {
        (0..10).all(|i| {
            messaging::get_messages(&bob.state.db, &alice.id(), 100, 0)
                .iter()
                .any(|m| m.content == format!("burst-{i}"))
        })
    })
    .await;
    assert!(ok, "not all 10 burst messages arrived");

    let b_burst: Vec<_> = messaging::get_messages(&bob.state.db, &alice.id(), 100, 0);
    for i in 0..10 {
        assert_eq!(
            b_burst.iter().filter(|m| m.content == format!("burst-{i}")).count(),
            1,
            "burst-{i} duplicated on B"
        );
    }
    assert_eq!(
        b_burst
            .iter()
            .filter(|m| m.content.starts_with("burst-"))
            .count(),
        10,
        "burst message count mismatch on B"
    );

    // ------------------------------------------------------------------
    // 4. Group: create + invite code + join-by-code + broadcast + history.
    // ------------------------------------------------------------------
    let (group_info, _) = groups::create_group(
        &alice.state.db,
        &alice.state.identity,
        &alice.id(),
        "alice",
        "live-test-group",
    )
    .expect("create group");
    let a_group = groups::get_group(&alice.state.db, group_info.row.id).expect("group row");
    let group_id = a_group.id;
    let topic = a_group.topic.clone();

    // A subscribes to the group topic (gossip) and issues an invite code.
    alice
        .state
        .net_tx
        .send(NetCommand::Subscribe { topic: topic.clone() })
        .unwrap();
    let (code, op) = groups::issue_invite_code(
        &alice.state.db,
        &alice.state.identity,
        &alice.id(),
        group_id,
        24,
        5,
    )
    .expect("issue invite");
    let op_key = messaging::group_op_key(&alice.state, group_id).expect("group op key");
    messaging::publish_group_op(&alice.state, &topic, &op_key, &op);
    alice
        .state
        .net_tx
        .send(NetCommand::Subscribe {
            topic: groups::join_topic(&code.code),
        })
        .unwrap();
    // B joins by code through the same handshake helper the GUI command uses.
    // Do not pre-sleep before saying hello: the retransmission loop is what
    // must make the join converge when the mesh is still forming.
    let join_code = code.code.clone();
    let offer = crate::commands::request_join_offer(&bob.state, &join_code, &bob.id(), "bob")
        .await
        .expect("join handshake failed: no answering member/offer");

    // Import history blocks (mirrors command body).
    let secret = B64.decode(offer.secret_b64.as_bytes()).expect("offer secret");
    let row = groups::complete_join(&bob.state.db, &bob.id(), &secret, &offer.ops)
        .expect("complete join");
    if secret.len() == 32 && !offer.history.is_empty() {
        let mut s = [0u8; 32];
        s.copy_from_slice(&secret);
        let (msg_key, _) = groups::derive_keys(&s);
        for block in &offer.history {
            let Ok(ct) = B64.decode(block.as_bytes()) else { continue };
            let Ok(plain) = crate::crypto::e2e::decrypt_with_key(&msg_key, &ct) else { continue };
            let Ok(payload) = serde_json::from_slice::<network::GroupPayload>(&plain) else { continue };
            if payload.sender_peer_id == bob.id() {
                continue;
            }
            if !network::verify_group_payload_signature(&payload, &payload.sender_peer_id) {
                continue;
            }
            let _ = groups::store_incoming_group_message(&bob.state.db, &row.topic, &payload);
        }
    }

    // 4a. Direct invite link: the newcomer unicasts its hello straight to the
    // peer id embedded in the link, without subscribing to the gossip topic.
    let (direct_info, _) = groups::create_group(
        &alice.state.db,
        &alice.state.identity,
        &alice.id(),
        "alice",
        "direct-link-group",
    )
    .expect("create direct-link group");
    let (direct_code, direct_op) = groups::issue_invite_code(
        &alice.state.db,
        &alice.state.identity,
        &alice.id(),
        direct_info.row.id,
        24,
        1,
    )
    .expect("issue direct invite");
    let direct_op_key =
        messaging::group_op_key(&alice.state, direct_info.row.id).expect("direct group op key");
    messaging::publish_group_op(
        &alice.state,
        &direct_info.row.topic,
        &direct_op_key,
        &direct_op,
    );
    let direct_offer = crate::commands::request_join_offer_direct(
        &bob.state,
        &direct_code.code,
        &alice.id(),
    )
    .await
    .expect("direct invite-link handshake failed");
    let direct_secret = B64
        .decode(direct_offer.secret_b64.as_bytes())
        .expect("direct offer secret");
    let direct_row = groups::complete_join(
        &bob.state.db,
        &bob.id(),
        &direct_secret,
        &direct_offer.ops,
    )
    .expect("complete direct join");
    assert_eq!(direct_row.name, "direct-link-group");

    // B subscribes and announces membership with a signed Join op.
    bob.state
        .net_tx
        .send(NetCommand::Subscribe { topic: row.topic.clone() })
        .unwrap();
    let version = (row.roster_version + 1) as u64;
    let join_op = groups::sign_op(
        &bob.state.identity,
        &bob.id(),
        &row.topic,
        version,
        groups::OpKind::Join { username: "bob".to_string(), founder: false },
    );
    let _ = groups::apply_op(&bob.state.db, &join_op, &bob.id());
    let b_op_key = messaging::group_op_key(&bob.state, row.id).expect("b group op key");

    // A learns B is a member via gossip-transported roster ops. If that single
    // broadcast is dropped (relay hiccup — observed on Windows), the app's
    // periodic anti-entropy re-announces the full op log, so A must converge
    // WITHOUT any test-side re-publish (that is what the sync fix provides).
    messaging::publish_group_op(&bob.state, &row.topic, &b_op_key, &join_op);
    let ok = wait_until(Duration::from_secs(60), || {
        groups::get_members(&alice.state.db, group_id)
            .iter()
            .any(|m| m.peer_id == bob.id())
            && groups::role_of(&alice.state.db, group_id, &bob.id())
                == Some(groups::Role::Member)
    })
    .await;
    assert!(ok, "A never learned B's membership via group gossip");

    // B publishes to the group; A receives the broadcast. Same eventual-consistency
// caveat as above: re-publish (user re-sends) until A sees it, bounded by 60s.
    let group_msg = "group hello to everyone";
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        messaging::send_group(&bob.state, &handle, &row.topic, group_msg).await.expect("group message send");
        let got = wait_until(Duration::from_millis(8000).min(deadline.saturating_duration_since(Instant::now())), || {
            messaging::get_messages(&alice.state.db, &topic, 100, 0)
                .iter()
                .any(|m| m.content == group_msg && m.sender_username == "bob")
        })
        .await;
        if got || Instant::now() >= deadline {
            assert!(got, "group message was not broadcast to A");
            break;
        }
    }

    // ------------------------------------------------------------------
    // 4b. Anti-entropy self-heal: a dropped roster broadcast must NOT leave the
    // member list permanently desync'd (the Phase 2 bug being fixed). Both peers
    // run `CCHAT_ROSTER_SYNC_SECS=3`, and convergence below happens purely from
    // the app's periodic op-log re-announce — no test-side re-publish.

    // Scenario A: A "missed" B's Join op (dropped broadcast / A was offline).
    // Remove B's op and membership from A's store to recreate that state.
    let _ = alice.state.db.execute(
        "DELETE FROM group_ops WHERE group_id = ?1 AND payload LIKE ?2",
        &[&group_id.to_string(), &format!("%{}%", bob.id())],
    );
    let _ = alice.state.db.execute(
        "DELETE FROM group_members WHERE group_id = ?1 AND peer_id = ?2",
        &[&group_id.to_string(), &bob.id()],
    );
    assert!(
        !groups::get_members(&alice.state.db, group_id)
            .iter()
            .any(|m| m.peer_id == bob.id()),
        "sanity: failed to desync A (B should be gone from A's roster)"
    );

    // B's periodic anti-entropy re-delivers its full op log; A must converge
    // back to having B as a Member on its own.
    let ok = wait_until(Duration::from_secs(30), || {
        groups::get_members(&alice.state.db, group_id)
            .iter()
            .any(|m| m.peer_id == bob.id())
            && groups::role_of(&alice.state.db, group_id, &bob.id())
                == Some(groups::Role::Member)
    })
    .await;
    assert!(ok, "A did not self-heal after the dropped Join op (anti-entropy failed)");

    // Scenario B: A applies a meta op locally but never broadcasts it (a lost
    // delivery to B, who is "offline" for that op). B must converge via A's
    // periodic op-log re-announce.
    let new_name = "renamed by alice (anti-entropy)";
    let rename_version = (groups::roster_version(&alice.state.db, group_id) + 1) as u64;
    let rename_op = groups::sign_op(
        &alice.state.identity,
        &alice.id(),
        &topic,
        rename_version,
        groups::OpKind::UpdateMeta { name: Some(new_name.to_string()), announcement: None },
    );
    assert_eq!(
        groups::apply_op(&alice.state.db, &rename_op, &alice.id()).expect("alice applies rename"),
        groups::ApplyEffect::Meta,
        "rename op applied locally"
    );
    let bob_gid = groups::group_id_by_topic(&bob.state.db, &topic).expect("b knows the group");
    assert_ne!(
        groups::get_group(&bob.state.db, bob_gid).unwrap().name,
        new_name,
        "sanity: B must not know the rename yet (its broadcast was dropped)"
    );

    let ok = wait_until(Duration::from_secs(30), || {
        groups::get_group(&bob.state.db, bob_gid).map(|g| g.name == new_name) == Some(true)
    })
    .await;
    assert!(ok, "B did not converge after the dropped meta op (anti-entropy failed)");

    // ------------------------------------------------------------------
    // 5. File transfer A -> B over encrypted requests (not iroh-blobs).
    // ------------------------------------------------------------------
    let src_path = peer_dir("alice").join("sample.bin");
    let payload_bytes = seeded_bytes(256 * 1024, 0xAB);
    std::fs::write(&src_path, &payload_bytes).unwrap();

    // A sends the file from a background task: `send_file` blocks until the
    // recipient's decision, so the accept side must run concurrently with it
    // (mirroring a real sender UI that stays responsive while waiting).
    let sender_peer = bob.id();
    let sender_path = src_path.to_string_lossy().to_string();
    let sender = tokio::spawn({
        let st = alice.state.clone();
        let app = handle.clone();
        async move { files::send_file(&st, &app, &sender_peer, &sender_path).await }
    });

    // B should see the incoming offer (recorded as "pending" until accepted).
    let ok = wait_until(Duration::from_secs(30), || {
        files::get_transfers(&bob.state).iter().any(|t| {
            t.direction == "incoming"
                && (t.status == "pending" || t.status == "active")
                && t.transferred == 0
        })
    })
    .await;
    assert!(ok, "B never saw the incoming file offer");

    let tid = files::get_transfers(&bob.state)
        .into_iter()
        .find(|t| t.direction == "incoming")
        .unwrap()
        .id;
    let dest_path = peer_dir("bob").join("received-sample.bin");
    assert!(
        files::begin_receive_to(&bob.state, &handle, alice.id(), tid.clone(), &dest_path),
        "B could not prepare destination"
    );
    files::update_transfer_status(&bob.state.db, &tid, "accepted");
    files::send_decision(&bob.state, &alice.id(), &tid, true)
        .await
        .expect("bob accept decision");

    // The sender's `send_file` should now complete after streaming chunks.
    sender.await.expect("sender task panicked").expect("send_file failed");

    // B finishes writing the last chunk; both sides must be "completed" and
    // the received bytes must match the source exactly.
    let ok = wait_until(Duration::from_secs(60), || {
        files::get_transfers(&alice.state)
            .iter()
            .any(|t| t.id == tid && t.status == "completed")
            && files::get_transfers(&bob.state)
                .iter()
                .any(|t| t.id == tid && t.status == "completed")
    })
    .await;
    assert!(ok, "file transfer did not complete on both sides");

    let received = std::fs::read(&dest_path).expect("read received file");
    assert_eq!(received.len(), payload_bytes.len(), "received size mismatch");
    assert_eq!(
        received, payload_bytes,
        "received file bytes do not match the source"
    );
    assert!(
        messaging::get_messages(&bob.state.db, &alice.id(), 100, 0)
            .iter()
            .any(|m| m.file_name.is_some()),
        "B has no file message bubble for the received file"
    );

    // Retain peer directories so the user can inspect the DBs/logs.
    println!("A data dir: {}", alice.dir.display());
    println!("B data dir: {}", bob.dir.display());
    println!("LIVE E2E FLOW OK");
}