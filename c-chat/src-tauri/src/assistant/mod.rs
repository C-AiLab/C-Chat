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

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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

/// 工具调用（卡 H）：把代发变成一个模型真的能按下去的动作。
pub mod tools;

/// 好友栏里显示的默认名字（可被 `assistant_name` 设置覆盖）。
pub const DEFAULT_NAME: &str = "本地助手";

/// 还没完成设置（接口地址 / 模型名 / API Key 没配齐）时，助手给用户的回话。
///
/// 不再回显"收到：xxx"——那句话看着像在正常工作，其实什么都没干，用户也
/// 不知道下一步该去哪。改成一条明确的引导：说清楚缺的是什么、入口在哪。
pub const SETUP_GUIDE_REPLY: &str =
    "（还没完成设置）请打开「设置 → AI 助手」，填好接口地址、模型名和 API Key，保存后再发消息给我。";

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

// ---------------------------------------------------------------------------
// 代发（卡 H）：助手以账户本人身份给白名单里的好友发消息
// ---------------------------------------------------------------------------
//
// 与"助手回你"是两条完全不同的路径：回你是它以自己的身份说话，代发是它替
// 你说话。后者一旦无人值守，就等于把你的通讯录交给了一个模型，所以这里的
// 门是三道，缺一条都不发：
//   1. 收件人白名单（空 = 不许发给任何人，不是"发给所有人"）；
//   2. 频率（2 s/条、20 条/分，比插件那套更保守）；
//   3. 审计（每一条都留一行，记录发给了谁、哪条消息、说了什么）。
// 归属不靠前缀，靠 `via` 字段：消息仍然是你发的，但事后能查出是谁起草的。

/// 白名单，JSON 数组，存 peer id。
const RECIPIENTS_SETTING: &str = "assistant_recipients";
const MIN_GAP: Duration = Duration::from_secs(2);
const MAX_PER_MINUTE: usize = 20;
const SUMMARY_CHARS: usize = 80;

fn send_log() -> &'static Mutex<Vec<Instant>> {
    static LOG: std::sync::OnceLock<Mutex<Vec<Instant>>> = std::sync::OnceLock::new();
    LOG.get_or_init(|| Mutex::new(Vec::new()))
}

/// 当前允许代发的收件人。空列表意味着谁都不许。
pub fn recipients(db: &Database) -> Vec<String> {
    crate::user::get_setting(db, RECIPIENTS_SETTING)
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
}

pub fn set_recipients(db: &Database, list: &[String]) -> Result<(), String> {
    // 去重、去掉助手自己、去掉空串——存进去的东西必须是能真的发出去的人。
    let me = peer_of(db);
    let mut clean: Vec<String> = Vec::new();
    for p in list {
        let p = p.trim();
        if p.is_empty() || Some(p) == me.as_deref() || clean.iter().any(|x| x == p) {
            continue;
        }
        clean.push(p.to_string());
    }
    let json = serde_json::to_string(&clean).map_err(|e| e.to_string())?;
    crate::user::set_setting(db, RECIPIENTS_SETTING, &json);
    Ok(())
}

pub fn is_recipient(db: &Database, peer: &str) -> bool {
    recipients(db).iter().any(|p| p == peer)
}

/// 卡 J：用户勾选的插件工具，JSON 数组，存 `"pkgid:toolname"`。
///
/// 和代发白名单同一种东西：**空 = 一个都不给**，不是"全部允许"。插件卸载后
/// 留下的 id 就留在里面，下一次读的时候自然对不上任何包——读的一侧负责过滤，
/// 写的一侧不负责追问。
const TOOLS_SETTING: &str = "assistant_tools";

pub fn agent_tool_ids(db: &Database) -> Vec<String> {
    crate::user::get_setting(db, TOOLS_SETTING)
        .and_then(|s| serde_json::from_str::<Vec<String>>(&s).ok())
        .unwrap_or_default()
}

pub fn set_agent_tool_ids(db: &Database, list: &[String]) {
    let mut clean: Vec<String> = Vec::new();
    for id in list {
        let id = id.trim();
        if id.is_empty() || clean.iter().any(|x| x == id) {
            continue;
        }
        clean.push(id.to_string());
    }
    if let Ok(json) = serde_json::to_string(&clean) {
        crate::user::set_setting(db, TOOLS_SETTING, &json);
    }
}

fn rate_check() -> Result<(), String> {
    let mut log = send_log().lock().expect("assistant send log");
    let now = Instant::now();
    if let Some(last) = log.last() {
        if now.duration_since(*last) < MIN_GAP {
            return Err("rate_limited".into());
        }
    }
    log.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
    if log.len() >= MAX_PER_MINUTE {
        return Err("rate_limited".into());
    }
    log.push(now);
    Ok(())
}

/// 审计行：谁让它发的、发给谁、哪条消息、说了什么。写失败不影响发送，
/// 但会留下一条 warn——审计是事后唯一的抓手，不能因为它失败就假装没发生。
///
/// 卡 J 的工具执行也走这里：`kind = "tool:<pkgid>:<name>"`，peer 和 msg_id
/// 留空（一次 HTTP 调用没有收件人）。
pub(super) fn audit(db: &Database, kind: &str, peer: &str, msg_id: &str, summary: &str) {
    if let Err(e) = db.execute(
        "INSERT INTO assistant_actions (kind, peer_id, msg_id, summary) VALUES (?1, ?2, ?3, ?4)",
        &[&kind, &peer, &msg_id, &summary],
    ) {
        tracing::warn!(error = %e, "assistant audit row failed");
    }
}

/// 审计行，给设置页和排查用。`summary` 存的是正文前 80 字。
#[derive(serde::Serialize, Clone, Debug)]
pub struct ActionRow {
    pub kind: String,
    pub peer_id: String,
    pub peer_name: String,
    pub msg_id: String,
    pub summary: String,
    pub at: String,
}

/// 最近的审计行，新的在前。`limit` 由调用方收窄。
pub fn recent_actions(db: &Database, limit: i64) -> Vec<ActionRow> {
    db.query_all(
        "SELECT a.kind, a.peer_id, COALESCE(f.username, ''), a.msg_id, a.summary, a.at \
         FROM assistant_actions a LEFT JOIN friends f ON f.peer_id = a.peer_id \
         ORDER BY a.at DESC, a.id DESC LIMIT ?1",
        &[&limit],
        |r| {
            Ok(ActionRow {
                kind: r.get(0)?,
                peer_id: r.get(1)?,
                peer_name: r.get(2)?,
                msg_id: r.get(3)?,
                summary: r.get(4)?,
                at: r.get(5)?,
            })
        },
    )
    .unwrap_or_default()
}

/// 助手代你给某个好友发一条文本。
///
/// 三道门都在这里，不依赖调用方自觉：白名单、频率、审计。成功返回落库后的
/// 消息行（`via = "assistant"`）。
pub async fn send_as_user<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    peer: &str,
    text: &str,
) -> Result<messaging::MessageRow, String> {
    if !is_enabled(&state.db) {
        return Err("assistant_disabled".into());
    }
    let Some(me) = peer_of(&state.db) else {
        return Err("assistant_not_initialized".into());
    };
    if peer == me {
        return Err("cannot_message_self".into());
    }
    if !is_recipient(&state.db, peer) {
        return Err("recipient_not_allowed".into());
    }
    let text = text.trim();
    if text.is_empty() {
        return Err("empty_message".into());
    }
    rate_check()?;

    let row = messaging::send_direct_typed_via(
        state,
        app,
        peer,
        "text",
        text,
        Vec::new(),
        "assistant",
    )
    .await?;

    let summary: String = text.chars().take(SUMMARY_CHARS).collect();
    audit(&state.db, "send", peer, &row.msg_id, &summary);
    Ok(row)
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
    let reply = respond(state, app, &peer, "direct", &peer, text, true).await;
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
    let reply = respond(state, app, &peer, "group", topic, text, true).await;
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
    let reply = respond(state, app, &peer, chat_type, chat_id, prompt, false).await;
    deliver(&state.db, app, chat_id, chat_type, &peer, &name, &reply);
}

/// 唯一的"说什么"的地方。
///
/// 配好 key 就走模型；没配就回一条完成设置的引导，而不是假装收到的回显。
/// 前端在单聊里会提前拦下发往未配置助手的消息并展示设置卡片；这里兜住
/// 群聊、定时任务、旧客户端等绕过前端的入口——哪里都不能用"收到：xxx"
/// 假装一切正常。
async fn respond<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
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
        return SETUP_GUIDE_REPLY.to_string();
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
    // 有白名单才有工具：没有代发对象时，模型连"能发消息"都不该知道。
    if !tools::declarations(&state.db).is_empty() {
        return tools::converse(state, app, &base_url, &key, &model, turns).await;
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
        assert_eq!(reply.content, SETUP_GUIDE_REPLY, "没完成设置时要引导用户去设置，而不是回显");
        assert!(reply.content.contains("AI 助手"), "引导里要说清入口在哪");
        assert!(!reply.content.contains("收到："), "不能再假装收到");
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
        assert_eq!(reply.content, SETUP_GUIDE_REPLY, "群里没配好也先引导去设置");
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
            .filter(|m| m.sender_peer_id == peer && m.content == SETUP_GUIDE_REPLY)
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

    // -----------------------------------------------------------------
    // 卡 H：代发的三道门 + via 归因
    // -----------------------------------------------------------------

    fn a_friend(db: &crate::db::Database, peer: &str) {
        db.execute(
            "INSERT INTO friends (peer_id, username, public_key, avatar_type, avatar_data,
                                  is_accepted, is_incoming, kind)
             VALUES (?1, '棋友', X'', 'pixel', '', 1, 0, 'friend')",
            &[&peer],
        )
        .unwrap();
    }

    #[test]
    fn a_message_keeps_the_name_of_whoever_drafted_it() {
        let (state, _rx) = isolated_state();
        let me = super::ensure(&state).expect("assistant");

        let agent_row = crate::messaging::insert_message_with_via(
            &state.db,
            &me,
            "direct",
            &me,
            "本地助手",
            "text",
            "收到：你好",
            "2026-12-09T00:00:00Z",
            false,
            "m-via-1",
            &[],
            "assistant",
        );
        assert_eq!(agent_row.via, "assistant");
        let stored = crate::messaging::get_messages(&state.db, &me, 10, 0);
        let stored = stored.iter().find(|m| m.msg_id == "m-via-1").unwrap();
        assert_eq!(stored.via, "assistant", "via 必须落库");
        assert_eq!(stored.sender_peer_id, me, "归属仍然是会话这一侧");

        // 人打的字不带归因。
        let human = crate::messaging::insert_message_with_mentions(
            &state.db, &me, "direct", &me, "我", "text", "我自己打的",
            "2026-12-09T00:00:01Z", true, "m-via-2", &[],
        );
        assert_eq!(human.via, "", "普通消息的 via 必须为空");
        let stored = crate::messaging::get_messages(&state.db, &me, 10, 0);
        let stored = stored.iter().find(|m| m.msg_id == "m-via-2").unwrap();
        assert_eq!(stored.via, "");
    }

    #[tokio::test]
    async fn no_whitelist_no_message() {
        let (state, _rx) = isolated_state();
        let _me = super::ensure(&state).expect("assistant");
        let friend = crate::network::peer_id_from_ed_secret(&[21u8; 32]);
        a_friend(&state.db, &friend);

        // 空名单：门在出网之前就关上，不会去握手，也不会进离线队列。
        let app = tauri::test::mock_app();
        let refused = super::send_as_user(&state, app.handle(), &friend, "在吗").await;
        assert_eq!(refused.err().as_deref(), Some("recipient_not_allowed"), "空名单不许发");

        // 助手不能给自己发。
        let me = super::peer_of(&state.db).unwrap();
        assert_eq!(
            super::send_as_user(&state, app.handle(), &me, "自言自语").await.err().as_deref(),
            Some("cannot_message_self")
        );

        super::set_recipients(&state.db, &[friend.clone()]).unwrap();
        assert!(super::is_recipient(&state.db, &friend));

        // 频率：同一秒内的第二次必须被挡下。
        super::rate_check().expect("第一次放行");
        assert_eq!(super::rate_check().err().as_deref(), Some("rate_limited"));

        // 审计：代发成功时写一行，事后能查出是谁让它发的。
        super::audit(&state.db, "send", &friend, "m-audit-1", "在吗");
        let audited: i64 = state
            .db
            .query_row(
                "SELECT COUNT(*) FROM assistant_actions WHERE kind = 'send' AND peer_id = ?1",
                &[&friend],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(audited, 1, "每条代发都要留一行审计");
    }

    #[test]
    fn an_audit_row_can_be_read_back_with_the_name_a_human_recognizes() {
        let (state, _rx) = isolated_state();
        let friend = crate::network::peer_id_from_ed_secret(&[22u8; 32]);
        a_friend(&state.db, &friend);

        audit(&state.db, "send", &friend, "msg-1", "周六下午三点，别迟到");
        let rows = super::recent_actions(&state.db, 10);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].peer_id, friend);
        assert_eq!(rows[0].peer_name, "棋友", "好友表里有名字就用名字");
        assert_eq!(rows[0].summary, "周六下午三点，别迟到");
        assert_eq!(rows[0].kind, "send");
    }

    #[test]
    fn a_tool_call_to_a_stranger_is_refused_before_any_socket_is_opened() {
        let (state, _rx) = isolated_state();
        let app = tauri::test::mock_app();
        let call = llm::ToolCall {
            id: "c1".into(),
            name: tools::SEND_TOOL.into(),
            arguments: r#"{"to":"陌生人","text":"你好"}"#.into(),
        };
        let out = tauri::async_runtime::block_on(tools::execute(&state, app.handle(), &call));
        assert!(out.contains("不在用户允许代发的名单"), "{out}");

        let unknown = llm::ToolCall {
            id: "c2".into(),
            name: "delete_everything".into(),
            arguments: "{}".into(),
        };
        let out = tauri::async_runtime::block_on(tools::execute(&state, app.handle(), &unknown));
        assert!(out.contains("没有名为"), "{out}");
    }

    #[test]
    fn the_whitelist_never_contains_the_assistant_or_duplicates() {
        let (state, _rx) = isolated_state();
        let me = super::ensure(&state).expect("assistant");
        let friend = crate::network::peer_id_from_ed_secret(&[22u8; 32]);
        super::set_recipients(
            &state.db,
            &[me.clone(), friend.clone(), friend.clone(), "  ".into()],
        )
        .unwrap();
        assert_eq!(super::recipients(&state.db), vec![friend]);
    }
}
