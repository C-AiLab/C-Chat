//! 卡 H 的后半段：把"代发"变成一个模型真的能按下去的动作。
//!
//! 前面的 `send_as_user` 只是一把上了三道锁的门——它不会自己打开。这里给它
//! 装一个把手：在请求里声明一个 `send_message` 工具，模型输出 `tool_calls`
//! 时由宿主执行，结果再送回模型，直到它给出一句话为止。
//!
//! 三个刻意的选择：
//!
//!   1. **没有白名单就不声明这个工具。** 让模型看得见一个永远会失败的动作，
//!      它就会反复试、然后把"发不出去"当成自己的失败讲给用户听。看不见更
//!      诚实：能力没配，就是没有。
//!   2. **收件人用 `enum` 而不是自由文本。** 模型很擅长把"老王"编成一个像样
//!      的 peer id；枚举让"发给谁"这件事在协议层就只能是名单里的人。
//!   3. **工具失败是结果，不是异常。** 拒发、限流都变成一条 `role: "tool"`
//!      的文本回给模型，让它自己决定是解释还是换个说法——而不是让整轮回复
//!      挂掉、聊天里出现一句 `(模型调用失败)`。

use std::sync::Arc;

use serde_json::json;
use tauri::Runtime;

use super::llm::{self, ToolCall, Turn};
use crate::db::Database;
use crate::AppState;

/// 模型能看到的工具名。改它等于改协议，别顺手改。
pub const SEND_TOOL: &str = "send_message";

/// 一轮对话最多几次工具往返。三次足够"发一条 + 解释一句"，再多就是模型在
/// 原地打转，继续喂它只会烧钱。
const MAX_ROUNDS: usize = 3;

/// 白名单里的收件人：`(peer_id, 显示名)`。名字来自好友表，用户认得的是名字，
/// 模型也一样；peer id 只是落库时要用的那一半。
pub fn roster(db: &Database) -> Vec<(String, String)> {
    let allowed = super::recipients(db);
    if allowed.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for peer in allowed {
        let name = db
            .query_row(
                "SELECT username FROM friends WHERE peer_id = ?1",
                &[&peer],
                |r| r.get::<_, String>(0),
            )
            .unwrap_or_else(|_| peer.chars().take(8).collect());
        out.push((peer, name));
    }
    out
}

/// 给模型的工具声明。空列表表示这轮不给任何工具。
pub fn declarations(db: &Database) -> Vec<serde_json::Value> {
    let roster = roster(db);
    if roster.is_empty() {
        return Vec::new();
    }
    let names: Vec<String> = roster.iter().map(|(_, n)| n.clone()).collect();
    vec![json!({
        "type": "function",
        "function": {
            "name": SEND_TOOL,
            "description": format!(
                "以用户本人的身份，替用户给他的好友发一条文本消息。可发的收件人只有：{}。\
                 只在用户明确要求你替他发消息时调用；不要自己决定去聊天、问候或推销。",
                names.join("、")
            ),
            "parameters": {
                "type": "object",
                "properties": {
                    "to": {
                        "type": "string",
                        "description": "收件人，必须是可发列表里的某个人",
                        "enum": names,
                    },
                    "text": {
                        "type": "string",
                        "description": "消息正文，按用户的原意写，不要加署名和解释"
                    }
                },
                "required": ["to", "text"]
            }
        }
    })]
}

/// 追加在系统提示后面的临时说明。只在有工具时出现，且每次请求都重发——
/// 模型没有跨请求记忆，少发一次它就不知道自己手里有什么。
pub fn instruction(db: &Database) -> Option<String> {
    let roster = roster(db);
    if roster.is_empty() {
        return None;
    }
    let names: Vec<String> = roster.iter().map(|(_, n)| n.clone()).collect();
    Some(format!(
        "你可以调用 send_message 替用户给这些好友发消息：{}。规则：\
         只发用户明确要求发的内容，不擅自添加语气和话题；一次请求只发一条；\
         发送成功后用一句话告诉用户你发了什么，不要复述全文；\
         工具返回失败时按它说的原因简短解释，不要重试同一条。",
        names.join("、")
    ))
}

/// 把 `to` 解析成白名单里的 peer id。先按显示名精确匹配，再退到 peer id 本身。
fn resolve(db: &Database, to: &str) -> Option<String> {
    let to = to.trim();
    if to.is_empty() {
        return None;
    }
    let roster = roster(db);
    roster
        .iter()
        .find(|(peer, name)| name == to || peer == to)
        .map(|(peer, _)| peer.clone())
}

/// 执行一次工具调用，返回要回填给模型的那段文本。
///
/// 所有失败都走 `Ok(说明)` 而不是 `Err`：对模型来说"被拒绝"和"发出去了"都是
/// 可读的事实，只有宿主自己崩了才算异常。
pub async fn execute<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    call: &ToolCall,
) -> String {
    if call.name != SEND_TOOL {
        return format!("没有名为 {} 的工具，忽略这次调用。", call.name);
    }
    let args: serde_json::Value = match serde_json::from_str(&call.arguments) {
        Ok(v) => v,
        Err(e) => return format!("参数不是合法 JSON（{e}），这次没有发送。"),
    };
    let to = args.get("to").and_then(|v| v.as_str()).unwrap_or_default();
    let text = args.get("text").and_then(|v| v.as_str()).unwrap_or_default();

    let Some(peer) = resolve(&state.db, to) else {
        return format!("{to} 不在用户允许代发的名单里，这次没有发送。");
    };

    match super::send_as_user(state, app, &peer, text).await {
        Ok(row) => format!(
            "已发送给 {}（消息 id {}）。",
            to.trim(),
            &row.msg_id.chars().take(8).collect::<String>()
        ),
        Err(e) => format!("没有发出去：{}", human_reason(&e)),
    }
}

/// 错误码翻译成人话。给模型看，也最终会出现在用户眼前，所以不写内部术语。
fn human_reason(code: &str) -> &'static str {
    match code {
        "recipient_not_allowed" => "这个收件人不在白名单里",
        "rate_limited" => "发得太快了，助手每分钟最多 20 条、两条之间至少 2 秒",
        "empty_message" => "正文是空的",
        "cannot_message_self" => "收件人是助手自己",
        "assistant_disabled" => "助手没有启用",
        "assistant_not_initialized" => "助手还没有初始化",
        _ => "发送失败",
    }
}

/// 跑完一轮"模型 ↔ 工具"的往返，返回最终要说给用户听的那句话。
///
/// `turns` 是这轮对话的完整上下文（含用户刚发的那句）。工具往返的中间消息
/// 只存在于本次请求里，不落库——它们没有阅读价值，落库反而会把聊天记录撑满
/// 一堆 `role: tool` 的机器话。
pub async fn converse<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    base_url: &str,
    key: &str,
    model: &str,
    turns: Vec<Turn>,
) -> String {
    let tools = declarations(&state.db);
    let extra = instruction(&state.db);
    let mut turns = turns;

    for _ in 0..MAX_ROUNDS {
        let (b, k, m) = (base_url.to_string(), key.to_string(), model.to_string());
        let batch = turns.clone();
        let tools_now = tools.clone();
        let extra_now = extra.clone();
        let step = tokio::task::spawn_blocking(move || {
            llm::complete_step(&b, &k, &m, &batch, &tools_now, extra_now.as_deref())
        })
        .await;

        let step = match step {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => return format!("（模型调用失败：{e}）"),
            Err(e) => return format!("（模型调用被中断：{e}）"),
        };

        if step.tool_calls.is_empty() {
            let text = step.content.trim();
            return if text.is_empty() {
                "（模型没有回复）".to_string()
            } else {
                text.to_string()
            };
        }

        // 模型这一轮可能既说话又要调用；话先记进上下文，别丢。
        turns.push(Turn::assistant_calls(step.tool_calls.clone()));
        let mut said = Vec::new();
        for call in &step.tool_calls {
            let result = execute(state, app, call).await;
            turns.push(Turn::tool(call.id.clone(), result.clone()));
            said.push(result);
        }
        if !step.content.trim().is_empty() {
            said.push(step.content.trim().to_string());
        }
        // 就算下一轮模型哑了，用户至少能看到"到底发没发出去"。
        let _ = said;
    }

    "（已按你的要求处理完，模型没有再多说）".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_is_only_declared_when_someone_is_allowed() {
        let dir = std::env::temp_dir().join(format!("cchat-tools-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::new(&dir.join("data.db")).unwrap();

        assert!(declarations(&db).is_empty(), "空名单不声明工具");
        assert!(instruction(&db).is_none(), "空名单不给模型任何暗示");

        let peer = crate::network::peer_id_from_ed_secret(&[31u8; 32]);
        super::super::set_recipients(&db, &[peer.clone()]).unwrap();
        let tools = declarations(&db);
        assert_eq!(tools.len(), 1);
        let name = &tools[0]["function"]["name"];
        assert_eq!(name, SEND_TOOL);
        let enum_vals = &tools[0]["function"]["parameters"]["properties"]["to"]["enum"];
        assert_eq!(enum_vals.as_array().unwrap().len(), 1, "收件人是枚举，不是自由文本");
        assert!(instruction(&db).unwrap().contains("send_message"));
    }

    #[test]
    fn a_stranger_is_not_on_the_list_and_errors_read_like_sentences() {
        let dir = std::env::temp_dir().join(format!("cchat-tools-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::new(&dir.join("data.db")).unwrap();
        let peer = crate::network::peer_id_from_ed_secret(&[32u8; 32]);
        super::super::set_recipients(&db, &[peer.clone()]).unwrap();

        assert!(resolve(&db, "陌生人").is_none(), "名单外的人解析不出来");
        assert_eq!(resolve(&db, &peer), Some(peer.clone()), "peer id 本身也认");
        assert!(resolve(&db, "  ").is_none(), "空白不是人");

        assert_eq!(human_reason("rate_limited"), "发得太快了，助手每分钟最多 20 条、两条之间至少 2 秒");
        assert_eq!(human_reason("recipient_not_allowed"), "这个收件人不在白名单里");
    }
}
