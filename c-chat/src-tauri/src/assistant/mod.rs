//! 本地 AI 助手（卡 A：身份 + 路由 + 回显）
//!
//! 为什么放在宿主里、不做成插件：插件发消息走 `ext::chat::send`，规矩定死了
//! ——一律以**用户本人**名义发出、正文带〔包名〕前缀、还有 2 s/条 的节流。
//! 也就是说插件能替你说话，但不能成为"另一个人"被回复。助手要出现在好友栏、
//! 以自己的身份回话，只能是宿主的一等身份。
//!
//! 本模块只做三件事（卡 A，不含模型调用）：
//!   1. `ensure`：给账户派生一把助手密钥，并在 `friends` 里保证有一行；
//!   2. `is_local`：判断某个 peer 是不是本账户的助手；
//!   3. `on_user_message`：收到发给助手的消息时给一个回复（卡 A 先回显，
//!      卡 B 在这里换成模型调用，落库和事件路径都不用动）。
//!
//! 关键约束：助手**永远不出网**。它没有对端进程，X25519 握手必然失败，
//! `is_online` 也永远为假——所以 `send_direct_typed` 在 `ensure_session`
//! 之前就要分叉到本地，不能让它进离线队列。

use std::sync::Arc;

use tauri::Runtime;
use tracing::info;

use crate::db::Database;
use crate::messaging;
use crate::{events, AppState};

/// 好友栏里显示的默认名字（可被 `assistant_name` 设置覆盖）。
pub const DEFAULT_NAME: &str = "本地助手";

/// 助手私钥落在账户目录下，和 `identity.key` 平级但互不相干。
pub const KEY_FILE: &str = "assistant.key";

const PEER_SETTING: &str = "assistant_peer";
const NAME_SETTING: &str = "assistant_name";
const ENABLED_SETTING: &str = "assistant_enabled";

pub fn is_enabled(db: &Database) -> bool {
    crate::user::get_setting(db, ENABLED_SETTING).as_deref() != Some("0")
}

/// 本账户的助手 peer id（未初始化时 `None`）。
pub fn peer_of(db: &Database) -> Option<String> {
    crate::user::get_setting(db, PEER_SETTING).filter(|s| !s.is_empty())
}

pub fn display_name(db: &Database) -> String {
    crate::user::get_setting(db, NAME_SETTING)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_NAME.to_string())
}

/// 这个 peer 是不是本账户的本地助手。
///
/// 认的是设置里记下的 id，而不是名字或头像——远端可以自称"本地助手"，
/// 但派生不出同一个 id（ed25519 公钥不可伪造）。
pub fn is_local(db: &Database, peer: &str) -> bool {
    peer_of(db).as_deref() == Some(peer)
}

/// 账户级初始化：生成/读取助手密钥，写一条 accepted 的好友行。
///
/// 幂等：每次建 AppState（首次登录、切换账号）都跑一次，已有行只刷新名字。
/// 返回助手的 peer id。
pub fn ensure(state: &AppState) -> Option<String> {
    if !is_enabled(&state.db) {
        return peer_of(&state.db);
    }
    let identity = match crate::crypto::Identity::load_or_generate(&state.data_dir.join(KEY_FILE)) {
        Ok(i) => i,
        Err(e) => {
            tracing::warn!(error = %e, "Assistant identity unavailable; assistant disabled for this account");
            return None;
        }
    };
    // 与用户身份同一套派生：ed25519 种子 -> iroh 公钥 hex。
    let peer = crate::network::peer_id_from_ed_secret(identity.signing_key_bytes());
    let name = display_name(&state.db);
    seed_friend(
        &state.db,
        &peer,
        &name,
        &identity.public_key_bytes(),
        &pixel_avatar(),
    );
    let _ = crate::user::set_setting(&state.db, PEER_SETTING, &peer);
    info!(
        peer = %crate::logging::redact_peer_id(&peer),
        "Local assistant identity ready"
    );
    Some(peer)
}

/// 往 `friends` 里写（或刷新）助手那一行。
///
/// `public_key` 必须是 32 字节 ed25519 公钥，否则安全码/加密路径会拿到空值。
/// `is_accepted = 1, is_incoming = 0`：对好友模块而言这就是一个"已经是好友"
/// 的普通联系人，好友栏、会话列表、搜索全都不用改。
fn seed_friend(db: &Database, peer: &str, name: &str, public_key: &[u8; 32], avatar: &str) {
    let _ = db.execute(
        "INSERT INTO friends (peer_id, username, public_key, avatar_type, avatar_data,
                              is_accepted, is_incoming, kind)
         VALUES (?1, ?2, ?3, 'pixel', ?4, 1, 0, 'assistant')
         ON CONFLICT(peer_id) DO UPDATE SET
             username    = excluded.username,
             public_key  = excluded.public_key,
             avatar_data = excluded.avatar_data,
             is_accepted = 1,
             is_incoming = 0,
             kind        = 'assistant'",
        &[&peer, &name, &public_key.to_vec(), &avatar],
    );
}

/// 64 格像素头像，全空——前端会退回默认底色，不会画成奇怪的东西。
fn pixel_avatar() -> String {
    let cells = vec!["\"\""; 64].join(",");
    format!("[{cells}]")
}

/// 用户给助手发了一条消息：生成回复并落库。
///
/// 卡 A 只回显。要接模型（卡 B），只改这个函数体，签名和调用点都不动。
pub async fn on_user_message<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    text: &str,
) {
    let Some(peer) = peer_of(&state.db) else {
        return;
    };
    let name = display_name(&state.db);

    let trimmed = text.trim();
    let reply = if trimmed.is_empty() {
        "（你发了个空消息）".to_string()
    } else {
        format!("收到：{trimmed}")
    };
    deliver_reply(&state.db, app, &peer, &name, &reply);
}

/// 把助手的回复写成一条普通收件消息。
///
/// 走 `insert_message_with_mentions`（可指定 sender）+ `NEW_MESSAGE` 事件，
/// 于是未读角标、引用、转发、搜索、渲染全部天然可用——前端不需要认识"助手"。
fn deliver_reply<R: Runtime>(
    db: &Database,
    app: &tauri::AppHandle<R>,
    peer: &str,
    name: &str,
    reply: &str,
) {
    let timestamp = chrono::Utc::now().to_rfc3339();
    let msg_id = uuid::Uuid::new_v4().to_string();
    let row = messaging::insert_message_with_mentions(
        db,
        peer,
        "direct",
        peer,
        name,
        "text",
        reply,
        &timestamp,
        false, // is_sent = false：对用户来说是收到的
        &msg_id,
        &[],
    );
    events::emit_event(app, events::NEW_MESSAGE, &row);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db() -> Database {
        let dir = std::env::temp_dir().join(format!(
            "cchat-assistant-test-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Database::new(&dir.join("data.db")).unwrap()
    }

    #[test]
    fn seed_is_idempotent_and_recognised() {
        let db = temp_db();
        let key = [7u8; 32];
        let peer = crate::network::peer_id_from_ed_secret(&key);
        seed_friend(&db, &peer, "本地助手", &key, &pixel_avatar());
        seed_friend(&db, &peer, "本地助手", &key, &pixel_avatar());

        let count: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM friends WHERE peer_id = ?1",
                &[&peer],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "重复初始化不能长出第二个助手");

        let row = crate::friends::get_friends(&db);
        let f = row.iter().find(|f| f.peer_id == peer).expect("好友栏里应有助手");
        assert!(f.is_accepted);
        assert!(!f.is_incoming);
        assert_eq!(f.username, "本地助手");
        assert_eq!(f.kind, "assistant", "前端靠 kind 画 AI 角标");

        crate::user::set_setting(&db, PEER_SETTING, &peer);
        assert!(is_local(&db, &peer));
        assert!(!is_local(&db, "deadbeef"));
    }

    #[test]
    fn seed_does_not_clobber_existing_peer() {
        // 助手行只按 peer_id 覆盖自己，不能影响真实好友。
        let db = temp_db();
        let friend_key = [9u8; 32];
        let friend_peer = crate::network::peer_id_from_ed_secret(&friend_key);
        seed_friend(&db, &friend_peer, "棋友", &friend_key, &pixel_avatar());
        seed_friend(&db, &friend_peer, "本地助手", &[7u8; 32], &pixel_avatar());
        let row = crate::friends::get_friends(&db);
        assert_eq!(row.len(), 1);
    }
}

/// 卡 A 的端到端验证：一条发给助手的私聊在宿主内闭环，不碰网络。
///
/// 这里手工拼一个 AppState 而不复用 live_tests 的 launch_peer——那套会绑真
/// iroh 端点（要中继 + DNS）。助手这条路的重点恰恰是"根本不需要端点"，
/// 所以测试也不该依赖网络；`net_rx` 留着，用来证明没有东西被塞进出网队列。
#[cfg(test)]
mod route_tests {
    use super::*;

    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;

    use tokio::sync::mpsc;

    fn isolated_state() -> (Arc<AppState>, mpsc::UnboundedReceiver<crate::network::NetCommand>) {
        let dir = std::env::temp_dir().join(format!(
            "cchat-assistant-route-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let db = crate::db::Database::init(&dir.join("data.db")).unwrap();
        let seed = [11u8; 32];
        std::fs::write(dir.join("identity.key"), seed).unwrap();
        let identity = crate::crypto::Identity::load_or_generate(&dir.join("identity.key")).unwrap();
        let iroh_secret = iroh::SecretKey::from_bytes(&seed);
        let iroh_public = iroh_secret.public();
        let x_secret = x25519_dalek::StaticSecret::from([13u8; 32]);
        let x_pub = x25519_dalek::PublicKey::from(&x_secret);
        let telemetry = std::sync::Arc::new(crate::telemetry::TelemetryCache::default());
        let (net_tx, net_rx) = mpsc::unbounded_channel();

        let state = Arc::new(AppState {
            db,
            identity,
            iroh_secret,
            iroh_public,
            x_secret,
            x_pub,
            peer_id_str: iroh_public.to_string(),
            net_tx,
            outbound_pipeline: crate::messaging::MessagePipeline::new(),
            inbound_pipeline: crate::messaging::InboundPipeline::new(telemetry.clone()),
            account_id: "route-test".into(),
            data_dir: dir,
            username: Mutex::new(Some("我".into())),
            avatar: Mutex::new(("pixel".into(), String::new())),
            sessions: Mutex::new(HashMap::new()),
            discovered: Mutex::new(HashMap::new()),
            online: Mutex::new(HashSet::new()),
            links: Mutex::new(HashMap::new()),
            live_ever: Mutex::new(HashSet::new()),
            transfers: crate::files::TransferRegistry::new(),
            pending_joins: Mutex::new(HashMap::new()),
            logged_in: AtomicBool::new(true),
            relay_active: AtomicBool::new(false),
            shutting_down: AtomicBool::new(false),
            relay_fallback_notice: Mutex::new(None),
            privacy_mode_active: AtomicBool::new(false),
            net_status: Mutex::new("online".into()),
            telemetry,
        });
        (state, net_rx)
    }

    #[tokio::test]
    async fn a_message_to_the_assistant_is_answered_inside_the_host() {
        let (state, mut net_rx) = isolated_state();
        let peer = ensure(&state).expect("助手身份");

        let contact = crate::friends::get_friends(&state.db)
            .into_iter()
            .find(|f| f.peer_id == peer)
            .expect("助手要在通讯录里");
        assert!(contact.is_accepted && !contact.is_incoming);
        assert_eq!(contact.kind, "assistant");

        let app = tauri::test::mock_app();
        let sent = crate::messaging::send_direct_typed(
            &state,
            app.handle(),
            &peer,
            "text",
            "你好",
            vec![],
        )
        .await
        .expect("发给助手的消息不该失败");
        assert_eq!(sent.delivery_state, "sent", "本地投递，不进离线队列");

        assert!(
            net_rx.try_recv().is_err(),
            "助手消息不能出现在出网队列里"
        );

        let rows = crate::messaging::get_messages(&state.db, &peer, 20, 0);
        let reply = rows
            .iter()
            .find(|m| m.sender_peer_id == peer)
            .expect("助手要回一条");
        assert_eq!(reply.content, "收到：你好");
        assert!(!reply.is_sent, "对用户来说是收到的");
        assert_eq!(reply.sender_username, DEFAULT_NAME);
        assert_eq!(reply.chat_type, "direct");
    }
}
