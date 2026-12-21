//! 卡 D：助手记得住上下文。
//!
//! 卡 C 的 `respond` 只把当轮那句话扔给模型，于是助手的每一次回答都像第一次
//! 见面 —— 用户说"帮我起个名字"，它起了；再说"换个风格"，它不知道在说什么。
//! 对聊天窗口里的助手来说，这是最刺眼的缺陷：它坐在一段对话里，却看不见对话。
//!
//! 这里做的事很朴素：把**这个会话最近的消息**从库里读回来，按 `messages`
//! 数组的形状交给模型。不新建表、不另存一份记忆 —— 消息本来就在 `messages`
//! 里，再存一份就多了一个会和真相分叉的副本。
//!
//! 三条取舍：
//!
//!   1. **只带文本。** 图片/文件在模型那里要么是 URL 要么是 base64，两者都
//!      要有下载与费用；卡 D 先把它们跳过，而不是塞一句"用户发了图片"让模型
//!      去猜（它会顺着这半句话编）。
//!   2. **跳过自己的桩消息。** 没配 key 时的设置引导、老版本的"收到：xxx"、
//!      失败时的"（模型调用失败：xxx）"都是宿主写的，不是助手说的。带回去
//!      会让模型学着自己的失败格式说话。
//!   3. **预算是字符数，不是条数。** 条数只挡住"聊了一千句"这种极端情况；
//!      真正撑爆请求的是几条超长粘贴。两条都设，取先到的那条。
//!
//! 群聊里每条前面加发言人名字：模型不知道谁是"我"，而在一群人里，"你说的"
//! 和"别人说的"必须分得开，否则它会替别人答话。

use crate::db::Database;
use crate::messaging;

/// 一次请求最多带几条历史（含当轮）。
pub const MAX_TURNS: usize = 24;

/// 这些条加起来的字符预算。中文按字算，8000 字约等于一次中等长度的上下文。
pub const MAX_CHARS: usize = 8000;

/// 单条消息的截断长度。一条几万字的粘贴不该把整段上下文挤没。
pub const MAX_ONE: usize = 2000;

/// 宿主替助手写的话，不能当成助手说过的话喂回去。
const HOST_WRITTEN_PREFIXES: &[&str] = &[
    "（还没完成设置", // 未配置时的设置引导
    "收到：",           // 旧版本卡 A 的回显桩（兼容老数据库）
    "（模型调用失败",   // 卡 C 的失败回执
    "（模型调用被中断", // 同上
    "（你发了个空消息", // 空消息回执
];

/// 把一条消息算不算"能进上下文"的判断单独拎出来，测试和文档都指着它。
fn usable(row: &messaging::MessageRow, assistant_peer: &str) -> bool {
    if row.is_recalled || row.content_type != "text" {
        return false;
    }
    let text = row.content.trim();
    if text.is_empty() {
        return false;
    }
    if row.sender_peer_id == assistant_peer
        && HOST_WRITTEN_PREFIXES
            .iter()
            .any(|p| text.starts_with(p))
    {
        return false;
    }
    true
}

fn one_line(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= MAX_ONE {
        return trimmed.to_string();
    }
    let kept: String = trimmed.chars().take(MAX_ONE).collect();
    format!("{kept}…")
}

/// 读回 `chat_id` 的最近若干轮，按时间正序返回。
///
/// `assistant_peer` 用来区分"助手说的"和"人说的"；`self_peer` 在群聊里用来
/// 给用户自己的话加名字（单聊不需要，一方就是用户本人）。
pub fn build(
    db: &Database,
    chat_id: &str,
    chat_type: &str,
    assistant_peer: &str,
    self_peer: &str,
) -> Vec<llm_turn::Turn> {
    // 多取一些：中间会跳过图片、回忆消息和宿主写的桩，取 24 条常常不够 24 条可用。
    let rows = messaging::get_messages(db, chat_id, (MAX_TURNS * 4) as i64, 0);

    let mut picked: Vec<llm_turn::Turn> = Vec::new();
    let mut budget = MAX_CHARS;

    for row in rows.iter() {
        if picked.len() >= MAX_TURNS {
            break;
        }
        if !usable(row, assistant_peer) {
            continue;
        }
        let mut content = one_line(&row.content);
        if chat_type == "group" && row.sender_peer_id != assistant_peer {
            let who = if row.sender_peer_id == self_peer {
                "我".to_string()
            } else if row.sender_username.trim().is_empty() {
                "某人".to_string()
            } else {
                row.sender_username.trim().to_string()
            };
            content = format!("{who}：{content}");
        }
        let cost = content.chars().count();
        if cost > budget {
            // 预算见底：再往前的都更老，留着不如丢掉。
            break;
        }
        budget -= cost;
        picked.push(if row.sender_peer_id == assistant_peer {
            llm_turn::Turn::assistant(content)
        } else {
            llm_turn::Turn::user(content)
        });
    }

    picked.reverse(); // 库里是新→旧，模型要旧→新
    picked
}

/// 只是为了在文件里少写几层路径：`llm::Turn` 的别名。
use crate::assistant::llm as llm_turn;

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "me-peer";
    const BOT: &str = "assistant-peer";

    fn test_db() -> Database {
        let dir = std::env::temp_dir().join(format!("cchat-assist-ctx-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Database::init(&dir.join("data.db")).unwrap()
    }

    fn seed(db: &Database, chat_id: &str, chat_type: &str, sender: &str, text: &str, kind: &str) {
        let name = match sender {
            BOT => "本地助手",
            "alice-peer" => "alice",
            _ => sender,
        };
        super::messaging::insert_message_with_mentions(
            db,
            chat_id,
            chat_type,
            sender,
            name,
            kind,
            text,
            &chrono::Utc::now().to_rfc3339(),
            sender == ME,
            &uuid::Uuid::new_v4().to_string(),
            &[],
        );
    }

    fn recall_last(db: &Database, chat_id: &str) {
        db.execute(
            "UPDATE messages SET is_recalled = 1, content = ''
             WHERE id = (SELECT id FROM messages WHERE chat_id = ?1 ORDER BY id DESC LIMIT 1)",
            &[&chat_id],
        )
        .unwrap();
    }

    fn build_direct(db: &Database, chat_id: &str) -> Vec<llm_turn::Turn> {
        build(db, chat_id, "direct", BOT, ME)
    }

    #[test]
    fn a_direct_chat_reads_back_in_order_with_roles() {
        let db = test_db();
        seed(&db, "p1", "direct", ME, "在吗", "text");
        seed(&db, "p1", "direct", BOT, "在", "text");
        seed(&db, "p1", "direct", ME, "帮我起个名", "text");

        let turns = build_direct(&db, "p1");
        assert_eq!(turns.len(), 3);
        assert_eq!(turns[0].role, "user");
        assert_eq!(turns[1].role, "assistant");
        assert_eq!(turns[2].role, "user");
        // 单聊不加发言人前缀。
        assert_eq!(turns[0].content, "在吗");
        assert_eq!(turns[2].content, "帮我起个名");
    }

    #[test]
    fn host_written_stubs_never_reach_the_model() {
        let db = test_db();
        seed(&db, "p1", "direct", ME, "你好", "text");
        seed(&db, "p1", "direct", BOT, "收到：你好", "text");
        seed(&db, "p1", "direct", BOT, "（模型调用失败：401）", "text");
        seed(&db, "p1", "direct", BOT, "（你发了个空消息）", "text");
        seed(&db, "p1", "direct", BOT, "真正的回答", "text");

        let turns = build_direct(&db, "p1");
        assert_eq!(turns.len(), 2, "{turns:?}");
        assert_eq!(turns[1].content, "真正的回答");
    }

    #[test]
    fn pictures_and_recalled_rows_are_skipped() {
        let db = test_db();
        seed(&db, "p1", "direct", ME, "看图", "text");
        seed(&db, "p1", "direct", ME, "", "image");
        seed(&db, "p1", "direct", ME, "这行被撤回了", "text");
        recall_last(&db, "p1");

        let turns = build_direct(&db, "p1");
        assert_eq!(turns.len(), 1, "{turns:?}");
        assert_eq!(turns[0].content, "看图");
    }

    #[test]
    fn a_group_prefixes_who_said_what() {
        let db = test_db();
        seed(&db, "t1", "group", "alice-peer", "今晚谁值班", "text");
        seed(&db, "t1", "group", ME, "我今晚", "text");
        seed(&db, "t1", "group", BOT, "那我把提醒定在八点", "text");

        let turns = build(&db, "t1", "group", BOT, ME);
        assert_eq!(turns.len(), 3);
        assert_eq!(turns[0].content, "alice：今晚谁值班");
        assert_eq!(turns[1].content, "我：我今晚");
        // 助手自己说的话不加前缀，否则模型会以为别人替它说话。
        assert_eq!(turns[2].content, "那我把提醒定在八点");
        assert_eq!(turns[2].role, "assistant");
    }

    #[test]
    fn the_newest_turns_win_when_the_budget_runs_out() {
        let db = test_db();
        for i in 0..40 {
            seed(&db, "p1", "direct", ME, &format!("第{i}条"), "text");
        }

        let turns = build_direct(&db, "p1");
        assert!(turns.len() <= MAX_TURNS, "条数上限没生效: {}", turns.len());
        // 最新的那条一定在，且排在最后。
        assert_eq!(turns.last().unwrap().content, "第39条");
        // 最老的那条被挤掉了。
        assert!(!turns.iter().any(|t| t.content == "第0条"));
    }

    #[test]
    fn a_huge_message_is_cut_not_dropped() {
        let db = test_db();
        let long = "字".repeat(MAX_ONE + 500);
        seed(&db, "p1", "direct", ME, &long, "text");

        let turns = build_direct(&db, "p1");
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].content.chars().count(), MAX_ONE + 1); // 截断 + 省略号
        assert!(turns[0].content.ends_with('…'));
    }
}
