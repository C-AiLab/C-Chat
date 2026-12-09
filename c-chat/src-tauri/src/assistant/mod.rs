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

/// 定时任务（卡 B）：表、调度循环、冷启动补偿。
pub mod tasks;

/// 模型接入（卡 C）：key 密封存储 + OpenAI 兼容调用。
pub mod llm;

/// 会话上下文（卡 D）：把最近的对话读回来，让助手记得上一句。
pub mod context;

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
/// 卡 A 只回显。要接模型（卡 C），只改 `respond` 这个函数体，签名和调用点都不动。
pub async fn on_user_message<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    text: &str,
) {
    let Some(peer) = peer_of(&state.db) else {
        return;
    };
    let name = display_name(&state.db);
    let reply = respond(state, &peer, "direct", &peer, text, true).await;
    deliver(&state.db, app, &peer, "direct", &peer, &name, &reply);
}

/// 群里有人（就是用户本人）发了一条消息，而助手在这个群里：本地回一条。
///
/// 群聊的 `chat_id` 是 topic 而不是 peer id，这是 GroupPayload 定下的口径，
/// 所以落库时要显式带上 `chat_type = "group"`，否则会话按单聊去查，消息会
/// 出现在一个不存在的好友会话里。
pub async fn on_group_message<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    topic: &str,
    text: &str,
) {
    let Some(peer) = peer_of(&state.db) else {
        return;
    };
    let name = display_name(&state.db);
    let reply = respond(state, &peer, "group", topic, text, true).await;
    deliver(&state.db, app, topic, "group", &peer, &name, &reply);
}

/// 到点执行的定时任务：把任务正文当成一条"用户发来的指令"跑一遍。
pub async fn on_scheduled<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    chat_id: &str,
    chat_type: &str,
    prompt: &str,
) {
    let Some(peer) = peer_of(&state.db) else {
        return;
    };
    let name = display_name(&state.db);
    let reply = respond(state, &peer, chat_type, chat_id, prompt, false).await;
    deliver(&state.db, app, chat_id, chat_type, &peer, &name, &reply);
}

/// 唯一的"说什么"的地方。
///
/// 配好 key 就走模型；没配就回显 —— 回显不是敷衍，是"装完就能对话"的底线：
/// 设置页还没填东西的时候，用户至少应该看到自己说的话被收到了，而不是一个
/// 永远不回的空白会话。
async fn respond(
    state: &Arc<AppState>,
    assistant_peer: &str,
    chat_type: &str,
    chat_id: &str,
    text: &str,
    already_stored: bool,
) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return "（你发了个空消息）".to_string();
    }

    let Some((base_url, model, key)) =
        llm::ready(&state.db, &state.data_dir, &state.identity)
    else {
        return format!("收到：{trimmed}");
    };

    // 卡 D：这段对话的最近若干轮 + 当轮这一句。当轮那句话已经落库了（发送路径
    // 先 insert 再分叉到本地），所以读回来本身就是完整的一串，不需要再接一次。
    let mut turns = context::build(
        &state.db,
        chat_id,
        chat_type,
        assistant_peer,
        &state.peer_id_str,
    );
    if !already_stored {
        // 定时任务的指令不是用户手打的，`messages` 里没有这一行，得自己补上。
        // 私聊/群聊则相反：那句话已经落库、已经在 `turns` 的末尾，再补一次
        // 同一句话模型会以为自己被连问了两遍。
        turns.push(llm::Turn::user(trimmed));
    }
    // 阻塞客户端不能占 tokio 的工作线程：一次模型调用可能几十秒。
    let joined = tokio::task::spawn_blocking(move || {
        llm::complete_chat(&base_url, &key, &model, &turns)
    })
    .await;

    match joined {
        Ok(Ok(reply)) => reply,
        Ok(Err(e)) => format!("（模型调用失败：{e}）"),
        Err(e) => format!("（模型调用被中断：{e}）"),
    }
}

/// 设置页的"测试连通性"：拿**已保存的**三件套发一句最短的请求。
///
/// 不用输入框里还没保存的值 —— 那等于在测一段配置，而不是测这台机器上真的
/// 会怎么发请求。返回里带耗时，是因为"能用但慢到 40 秒"和"不能用"对用户
/// 是两件不同的事。
pub fn ping(state: &AppState) -> Result<String, String> {
    let Some((base_url, model, key)) = llm::ready(&state.db, &state.data_dir, &state.identity)
    else {
        return Err("还没配齐：接口地址、模型名、key 三样都要有".to_string());
    };
    let started = std::time::Instant::now();
    let reply = llm::complete(&base_url, &key, &model, "只回复两个字：可用")?;
    let ms = started.elapsed().as_millis();
    let head: String = reply.chars().take(80).collect();
    Ok(format!("{head}（{ms} ms）"))
}

/// 把助手的一条发言写成普通消息行。
///
/// 走 `insert_message_with_mentions`（可指定 sender）+ `NEW_MESSAGE` 事件，
/// 于是未读角标、引用、转发、搜索、渲染全部天然可用——前端不需要认识"助手"。
fn deliver<R: Runtime>(
    db: &Database,
    app: &tauri::AppHandle<R>,
    chat_id: &str,
    chat_type: &str,
    sender: &str,
    name: &str,
    reply: &str,
) {
    let timestamp = chrono::Utc::now().to_rfc3339();
    let msg_id = uuid::Uuid::new_v4().to_string();
    let row = messaging::insert_message_with_mentions(
        db,
        chat_id,
        chat_type,
        sender,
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

/// 助手是不是这个群的成员。是就返回它的 peer id。
///
/// 认群成员表，不认"主题里带没带助手"之类的约定：它要么是按签名名单加进去
/// 的正规成员，要么根本不在，中间没有模糊状态。
pub fn in_group(db: &Database, group_id: i64) -> Option<String> {
    let peer = peer_of(db)?;
    crate::groups::role_of(db, group_id, &peer).map(|_| peer)
}

/// 把助手拉进群。
///
/// 关键点：这条 Join 用**助手自己的密钥**签（issuer = 助手 peer id），不是
/// 以用户名义代签。名单是签名的，别人校验的是 issuer 的签名，所以助手在群里
/// 就是一个合法的、独立的成员——只不过它永远不上线，也收不到别人的消息。
/// 代价是别的成员只看到一个"一直离线"的人，好处是不用改名单格式、不用升
/// roster 协议版本，旧客户端也能正常校验。
pub fn join_group(state: &Arc<AppState>, group_id: i64) -> Result<(), String> {
    let group = crate::groups::get_group(&state.db, group_id).ok_or("group not found")?;
    if group.disbanded {
        return Err("group is disbanded".into());
    }
    let peer = peer_of(&state.db).ok_or("assistant not available")?;
    if crate::groups::role_of(&state.db, group_id, &peer).is_some() {
        return Ok(());
    }
    let identity = crate::crypto::Identity::load_or_generate(&state.data_dir.join(KEY_FILE))
        .map_err(|e| format!("assistant identity unavailable: {e}"))?;
    let op = crate::groups::sign_op(
        &identity,
        &peer,
        &group.topic,
        (group.roster_version + 1) as u64,
        crate::groups::OpKind::Join {
            username: display_name(&state.db),
            founder: false,
        },
    );
    crate::groups::apply_op(&state.db, &op, &state.peer_id_str)?;
    if let Some(op_key) = messaging::group_op_key(state, group_id) {
        messaging::publish_group_op(state, &group.topic, &op_key, &op);
    }
    info!(
        group = group_id,
        peer = %crate::logging::redact_peer_id(&peer),
        "Local assistant joined the group roster"
    );
    Ok(())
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

    /// 回复是异步落库的（发送路径不等模型），所以断言前要等它出现。
    async fn wait_for<F>(mut pred: F, timeout_ms: u64) -> bool
    where
        F: FnMut() -> bool,
    {
        let start = std::time::Instant::now();
        loop {
            if pred() {
                return true;
            }
            if start.elapsed().as_millis() as u64 > timeout_ms {
                return false;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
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

        let replied = wait_for(
            || {
                crate::messaging::get_messages(&state.db, &peer, 20, 0)
                    .iter()
                    .any(|m| m.sender_peer_id == peer)
            },
            3000,
        )
        .await;
        assert!(replied, "助手要回一条");
        let rows = crate::messaging::get_messages(&state.db, &peer, 20, 0);
        let reply = rows
            .iter()
            .find(|m| m.sender_peer_id == peer)
            .unwrap();
        assert_eq!(reply.content, "收到：你好");
        assert!(!reply.is_sent, "对用户来说是收到的");
        assert_eq!(reply.sender_username, DEFAULT_NAME);
        assert_eq!(reply.chat_type, "direct");
    }

    /// 卡 B：群里只有自己和助手时，消息不该往 gossip 上发（没人能回执，
    /// 只会挂到超时再被判失败），助手的回复也落在群会话里。
    #[tokio::test]
    async fn a_group_with_only_the_assistant_is_delivered_locally() {
        let (state, mut net_rx) = isolated_state();
        ensure(&state).expect("助手身份");

        let (info, _genesis) = crate::groups::create_group(
            &state.db,
            &state.identity,
            &state.peer_id_str,
            "我",
            "只有助手",
        )
        .expect("建群");
        let group_id = info.row.id;
        let topic = info.row.topic.clone();

        join_group(&state, group_id).expect("拉助手进群");
        assert!(in_group(&state.db, group_id).is_some());
        // 进群那条 Join 会广播，先把广播抽干，免得干扰下面"没出网"的断言。
        while net_rx.try_recv().is_ok() {}

        let app = tauri::test::mock_app();
        let sent = crate::messaging::send_group_typed(
            &state,
            app.handle(),
            &topic,
            "text",
            "群里有人吗",
            vec![],
        )
        .await
        .expect("发群消息");
        assert_eq!(
            sent.delivery_state, "sent",
            "没有远端成员就不该等回执"
        );
        assert!(
            net_rx.try_recv().is_err(),
            "只有自己和助手的群不该往 gossip 上发消息"
        );

        let replied = wait_for(
            || {
                crate::messaging::get_messages(&state.db, &topic, 20, 0)
                    .iter()
                    .any(|m| m.chat_type == "group" && m.sender_peer_id != state.peer_id_str)
            },
            3000,
        )
        .await;
        assert!(replied, "助手要在群里回一条");
        let rows = crate::messaging::get_messages(&state.db, &topic, 20, 0);
        let reply = rows
            .iter()
            .find(|m| m.chat_type == "group" && m.sender_peer_id != state.peer_id_str)
            .unwrap();
        assert_eq!(reply.content, "收到：群里有人吗");
        assert_eq!(reply.chat_id, topic);
    }

    /// 卡 B：到点跑一班；再 tick 一次不能重复发（run key 幂等）。
    #[tokio::test]
    async fn a_due_task_fires_once_and_never_twice() {
        let (state, _net_rx) = isolated_state();
        let peer = ensure(&state).expect("助手身份");
        let task = super::tasks::create(
            &state.db,
            "早报",
            &peer,
            "direct",
            "早报正文",
            "daily:09:00",
            chrono::Local::now(),
        )
        .expect("建任务");

        // 把下一班拨到过去，模拟"到点了没人管"。
        let past = (chrono::Local::now() - chrono::Duration::minutes(5)).to_rfc3339();
        state
            .db
            .execute(
                "UPDATE assistant_tasks SET next_run_at = ?2 WHERE task_id = ?1",
                &[&task.task_id, &past],
            )
            .unwrap();

        let app = tauri::test::mock_app();
        super::tasks::tick(&state, app.handle()).await;
        super::tasks::tick(&state, app.handle()).await;

        let delivered = wait_for(
            || {
                crate::messaging::get_messages(&state.db, &peer, 50, 0)
                    .iter()
                    .any(|m| m.sender_peer_id == peer)
            },
            3000,
        )
        .await;
        assert!(delivered, "到点的任务要发一条");
        let rows = crate::messaging::get_messages(&state.db, &peer, 50, 0);
        let fired = rows
            .iter()
            .filter(|m| m.sender_peer_id == peer && m.content == "收到：早报正文")
            .count();
        assert_eq!(fired, 1, "同一班只能发一次");

        let next: String = state
            .db
            .query_row(
                "SELECT next_run_at FROM assistant_tasks WHERE task_id = ?1",
                &[&task.task_id],
                |r| r.get(0),
            )
            .unwrap();
        let next = chrono::DateTime::parse_from_rfc3339(&next).unwrap();
        assert!(next > chrono::Local::now(), "下一班必须落在未来");
    }

    /// 卡 B：错过不止一班时不自动补，转「待处理」且持久化，聊天里一条都不发。
    #[tokio::test]
    async fn missed_runs_turn_pending_instead_of_flooding_the_chat() {
        let (state, _net_rx) = isolated_state();
        let peer = ensure(&state).expect("助手身份");
        let task = super::tasks::create(
            &state.db,
            "早报",
            &peer,
            "direct",
            "早报正文",
            "daily:09:00",
            chrono::Local::now(),
        )
        .expect("建任务");

        let three_days_ago =
            (chrono::Local::now() - chrono::Duration::days(3)).to_rfc3339();
        state
            .db
            .execute(
                "UPDATE assistant_tasks SET last_run_at = ?2, next_run_at = ?2 WHERE task_id = ?1",
                &[&task.task_id, &three_days_ago],
            )
            .unwrap();

        let app = tauri::test::mock_app();
        super::tasks::resume(&state, app.handle()).await;

        let row: (String, i64) = state
            .db
            .query_row(
                "SELECT state, missed FROM assistant_tasks WHERE task_id = ?1",
                &[&task.task_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(row.0, "pending", "欠了不止一班要转待处理");
        assert!(row.1 >= 2, "欠的班数要记下来，实际 {}", row.1);

        let rows = crate::messaging::get_messages(&state.db, &peer, 50, 0);
        assert!(
            !rows.iter().any(|m| m.sender_peer_id == peer),
            "待处理期间不该往聊天里灌消息"
        );
    }
}
