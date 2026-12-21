//! 卡 C：给助手接一个模型。
//!
//! 三件事，按重要性排：
//!
//!   1. **Key 不落明文。** 只进 `<账户目录>/assistant_llm.key`，内容是
//!      AES-256-GCM 密文；加密密钥由本账户的 ed25519 身份种子派生。settings
//!      表里只有 `assistant_base_url` / `assistant_model` 这两个"不算秘密"的
//!      值。`settings` 是明文 TEXT 且有导出面（config_portability），把 key
//!      放进去等于写在日记本上。
//!   2. **Key 不出明文信道。** 接口地址必须是 https；唯一放行 http 的是
//!      环回地址（本地跑 Ollama / llama.cpp 的常见姿势）。否则一个手滑写成
//!      `http://` 的域名就会把 Bearer 头裸奔出去。
//!   3. **失败要说话。** 模型挂了、key 过期、地址写错，都要以助手消息的形式
//!      回到聊天里，而不是静默 —— 用户看不到的错误等于没发生。
//!
//! 传输用 reqwest 的阻塞客户端（本仓只开了 `blocking` 特性），所以放进
//! `spawn_blocking`，不占 tokio 的工作线程。

use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};
use tracing::warn;

use crate::crypto::e2e;
use crate::crypto::Identity;
use crate::db::Database;

/// 密文文件。和 `assistant.key`（身份）平级，但互不相干：一个是它"是谁"，
/// 一个是它"用什么钥匙去敲模型的门"。
const KEY_FILE: &str = "assistant_llm.key";

/// settings 里只放这两样：地址和模型名。它们会出现在日志排查里，也不算秘密。
const BASE_URL_SETTING: &str = "assistant_base_url";
const MODEL_SETTING: &str = "assistant_model";

/// 派生加密密钥的域分隔串。换掉它等于把已有的 key 全部作废，所以要克制。
const DOMAIN: &[u8] = b"cchat-assistant-llm-v1\x00";

/// 请求模型时带的系统提示。卡 C 不搞提示词工程，先把"它是谁"说清楚。
const SYSTEM_PROMPT: &str =
    "你是 C-Chat 里的本地助手。回答简洁、直接，用用户使用的语言；不寒暄，不复述问题。";

/// 单次请求的超时。模型慢是常态，但一条聊天消息等两分钟已经没有意义。
const TIMEOUT_SECS: u64 = 60;

#[derive(Serialize, Clone, Debug)]
pub struct Config {
    pub base_url: String,
    pub model: String,
    /// 只告诉前端"有没有"，永不回传 key 本身。
    pub has_key: bool,
    /// 三样都齐、key 也解得开：现在真的能给模型发请求。
    /// 前端靠它决定是直接放行消息，还是先引导用户完成设置。
    pub ready: bool,
}

pub fn config(db: &Database, dir: &Path) -> Config {
    Config {
        base_url: crate::user::get_setting(db, BASE_URL_SETTING).unwrap_or_default(),
        model: crate::user::get_setting(db, MODEL_SETTING).unwrap_or_default(),
        has_key: dir.join(KEY_FILE).exists(),
        ready: false,
    }
}

/// 带 `ready` 的完整配置：`ready` 和真正发请求时用的是同一把尺子
/// （`ready()`），避免前端以为配好了、后端却仍然拒答。
pub fn config_for(db: &Database, dir: &Path, identity: &Identity) -> Config {
    let mut cfg = config(db, dir);
    cfg.ready = ready(db, dir, identity).is_some();
    cfg
}

/// 从 ed25519 身份种子派生存储密钥。
///
/// 安全性等价于 `<账户目录>/identity.key`（它本身就是明文落盘的，这是本仓既有
/// 的口径）：能读到目录的人两样都能拿到，但"备份/导出/日志顺手带走一份 key"
/// 这类事故被挡住了 —— 那才是现实中真正会发生的泄露。
fn storage_key(identity: &Identity) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(DOMAIN);
    h.update(identity.signing_key_bytes());
    h.finalize().into()
}

fn key_path(dir: &Path) -> PathBuf {
    dir.join(KEY_FILE)
}

/// 读回明文 key。文件不存在、解不开，都当作"没配"。
pub fn api_key(dir: &Path, identity: &Identity) -> Option<String> {
    let blob = std::fs::read(key_path(dir)).ok()?;
    let plain = e2e::decrypt_with_key(&storage_key(identity), &blob).ok()?;
    String::from_utf8(plain).ok().filter(|s| !s.trim().is_empty())
}

/// 写入配置。`api_key` 为 None 表示"只改地址和模型，key 保持原样"——
/// 设置页每次保存都要求重填 key 是不合理的。
pub fn set_config(
    db: &Database,
    dir: &Path,
    identity: &Identity,
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
) -> Result<(), String> {
    let base_url = base_url.trim();
    let model = model.trim();

    if !base_url.is_empty() {
        validate_base_url(base_url)?;
    }
    if model.len() > 128 {
        return Err("model name is too long".into());
    }

    crate::user::set_setting(db, BASE_URL_SETTING, base_url);
    crate::user::set_setting(db, MODEL_SETTING, model);

    if let Some(key) = api_key {
        let key = key.trim();
        if key.is_empty() {
            clear_key(dir);
            return Ok(());
        }
        if key.len() > 4096 {
            return Err("api key is too long".into());
        }
        // `e2e::encrypt_with_key` 的输出是 nonce || 密文，整体即可落盘。
        let blob = e2e::encrypt_with_key(&storage_key(identity), key.as_bytes())
            .map_err(|e| format!("failed to seal the key: {e}"))?;
        std::fs::write(key_path(dir), blob).map_err(|e| format!("failed to store the key: {e}"))?;
    }
    Ok(())
}

pub fn clear_key(dir: &Path) {
    let _ = std::fs::remove_file(key_path(dir));
}

/// 接口地址白名单式校验：https 放行，http 只放行环回地址。
pub fn validate_base_url(url: &str) -> Result<(), String> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("https://") {
        return Ok(());
    }
    if lower.starts_with("http://") {
        let rest = &lower["http://".len()..];
        let host = rest.split('/').next().unwrap_or("");
        let host = host.split(':').next().unwrap_or("");
        if matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "0.0.0.0") {
            return Ok(());
        }
        return Err("http is only allowed for localhost; use https".into());
    }
    Err("base url must start with https://".into())
}

/// 配好了没有：三样都齐才算能用。
pub fn ready(db: &Database, dir: &Path, identity: &Identity) -> Option<(String, String, String)> {
    let cfg = config(db, dir);
    if cfg.base_url.is_empty() || cfg.model.is_empty() || !cfg.has_key {
        return None;
    }
    let key = api_key(dir, identity)?;
    Some((cfg.base_url, cfg.model, key))
}

/// 送进 `messages` 数组的一条。`role` 只有 `user` / `assistant` 两种 ——
/// `system` 由本模块自己加，不让调用方覆盖（否则上下文里的某条消息就能改写
/// 助手的身份）。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Turn {
    pub role: String,
    pub content: String,
    /// 模型要求调用工具时，这一轮 assistant 消息里带的就是它。普通对话为空。
    #[serde(skip)]
    pub tool_calls: Vec<ToolCall>,
    /// 回填工具结果时，要指认是哪一次调用（OpenAI 系的 `role: "tool"` 格式）。
    #[serde(skip)]
    pub tool_call_id: Option<String>,
}

impl Turn {
    pub fn user(content: impl Into<String>) -> Self {
        Self { role: "user".into(), content: content.into(), tool_calls: Vec::new(), tool_call_id: None }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: "assistant".into(),
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }

    /// 模型这一轮没有文字、只有工具调用。
    pub fn assistant_calls(calls: Vec<ToolCall>) -> Self {
        Self {
            role: "assistant".into(),
            content: String::new(),
            tool_calls: calls,
            tool_call_id: None,
        }
    }

    /// 把一次工具的结果送回模型。
    pub fn tool(call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: Some(call_id.into()),
        }
    }

    fn to_json(&self) -> serde_json::Value {
        if self.role == "tool" {
            return serde_json::json!({
                "role": "tool",
                "tool_call_id": self.tool_call_id.clone().unwrap_or_default(),
                "content": self.content,
            });
        }
        if self.tool_calls.is_empty() {
            return serde_json::json!({"role": self.role, "content": self.content});
        }
        let calls: Vec<serde_json::Value> = self
            .tool_calls
            .iter()
            .map(|c| {
                serde_json::json!({
                    "id": c.id,
                    "type": "function",
                    "function": {"name": c.name, "arguments": c.arguments},
                })
            })
            .collect();
        // `content` 为 null 是各家都接受的口径：这一轮模型只说话不写字。
        let content = if self.content.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::Value::String(self.content.clone())
        };
        serde_json::json!({"role": "assistant", "content": content, "tool_calls": calls})
    }
}

/// 模型要求的一次工具调用。`arguments` 原样保留 JSON 字符串——解析留给调用方，
/// 因为坏参数应该变成"这次调用失败"而不是"整轮回复失败"。
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

/// 一轮模型输出：要么是话，要么是要工具。两者可以同时有。
#[derive(Debug, Clone, Default)]
pub struct Step {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
}

/// 单轮调用：只有这一句话。留给"测试连通性"这类不需要上下文的地方。
pub fn complete(base_url: &str, key: &str, model: &str, prompt: &str) -> Result<String, String> {
    complete_chat(base_url, key, model, &[Turn::user(prompt)])
}

/// 调一次模型。阻塞实现，调用方负责丢进 `spawn_blocking`。
pub fn complete_chat(
    base_url: &str,
    key: &str,
    model: &str,
    turns: &[Turn],
) -> Result<String, String> {
    let step = complete_step(base_url, key, model, turns, &[], None)?;
    if step.content.trim().is_empty() {
        return Err("model returned no content".to_string());
    }
    Ok(step.content)
}

/// 带工具的一轮调用。`tools` 是 OpenAI 的工具声明数组（空则不声明），
/// `extra_system` 是追加在固定系统提示之后的一段临时说明（例如"你现在可以替
/// 用户发消息，收件人只有这几个"）。
///
/// 与 `complete_chat` 的差别只有两点：请求里多一个 `tools`，解析时多看一个
/// `tool_calls`。仍然是一次请求，循环由调用方驱动——它才知道工具怎么执行。
pub fn complete_step(
    base_url: &str,
    key: &str,
    model: &str,
    turns: &[Turn],
    tools: &[serde_json::Value],
    extra_system: Option<&str>,
) -> Result<Step, String> {
    validate_base_url(base_url)?;
    let url = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    // 系统提示永远是我们这条，且永远排第一。
    let mut messages: Vec<serde_json::Value> = Vec::with_capacity(turns.len() + 1);
    let system = match extra_system {
        Some(extra) if !extra.trim().is_empty() => format!("{SYSTEM_PROMPT}\n\n{}", extra.trim()),
        _ => SYSTEM_PROMPT.to_string(),
    };
    messages.push(serde_json::json!({"role": "system", "content": system}));
    for turn in turns {
        messages.push(turn.to_json());
    }
    let mut body = serde_json::json!({
        "model": model,
        "messages": messages,
        "stream": false,
    });
    if !tools.is_empty() {
        body["tools"] = serde_json::Value::Array(tools.to_vec());
        body["tool_choice"] = serde_json::json!("auto");
    }

    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(TIMEOUT_SECS))
        .build()
        .map_err(|e| format!("http client: {e}"))?;
    let resp = client
        .post(&url)
        .bearer_auth(key)
        .header("Content-Type", "application/json")
        .body(body.to_string())
        .send()
        .map_err(|e| format!("request failed: {e}"))?;

    let status = resp.status();
    let text = resp.text().unwrap_or_default();
    if !status.is_success() {
        // 只回截断后的响应体：它可能包含错误码和一句人话，但不含我们的 key。
        let snippet: String = text.chars().take(300).collect();
        warn!(status = %status, "assistant model call failed");
        return Err(format!("model returned {status}: {snippet}"));
    }

    let parsed: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("bad json from model: {e}"))?;
    let message = parsed
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .ok_or_else(|| "model returned no message".to_string())?;

    let content = message
        .get("content")
        .and_then(|c| c.as_str())
        .unwrap_or_default()
        .trim()
        .to_string();

    let mut calls = Vec::new();
    if let Some(list) = message.get("tool_calls").and_then(|c| c.as_array()) {
        for (i, call) in list.iter().enumerate() {
            let name = call
                .get("function")
                .and_then(|f| f.get("name"))
                .and_then(|n| n.as_str())
                .unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let arguments = call
                .get("function")
                .and_then(|f| f.get("arguments"))
                .map(|a| match a {
                    serde_json::Value::String(s) => s.clone(),
                    other => other.to_string(),
                })
                .unwrap_or_else(|| "{}".to_string());
            let id = call
                .get("id")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .unwrap_or_else(|| format!("call_{i}"));
            calls.push(ToolCall { id, name: name.to_string(), arguments });
        }
    }

    if content.is_empty() && calls.is_empty() {
        return Err("model returned no content".to_string());
    }
    Ok(Step { content, tool_calls: calls })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cchat-llm-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn identity(dir: &Path) -> Identity {
        std::fs::write(dir.join("identity.key"), [17u8; 32]).unwrap();
        Identity::load_or_generate(&dir.join("identity.key")).unwrap()
    }

    fn db(dir: &Path) -> Database {
        Database::new(&dir.join("data.db")).unwrap()
    }

    #[test]
    fn the_key_is_sealed_and_never_reaches_the_settings_table() {
        let dir = temp_dir();
        let db = db(&dir);
        let id = identity(&dir);

        set_config(
            &db,
            &dir,
            &id,
            "https://api.example.com/v1",
            "chat-model",
            Some("sk-secret-value"),
        )
        .unwrap();

        // 能读回来。
        assert_eq!(api_key(&dir, &id).as_deref(), Some("sk-secret-value"));

        // 落盘的是密文：原样搜不到明文。
        let blob = std::fs::read(dir.join(KEY_FILE)).unwrap();
        let hay = String::from_utf8_lossy(&blob);
        assert!(!hay.contains("sk-secret-value"), "key 不能明文落盘");

        // settings 里只有地址和模型。
        let rows = db
            .query_all("SELECT key FROM settings", &[], |r| r.get::<_, String>(0))
            .unwrap();
        assert!(rows.iter().any(|k| k == BASE_URL_SETTING));
        assert!(
            !rows.iter().any(|k| k.contains("key")),
            "settings 里不许出现 key: {rows:?}"
        );

        // 可移植性导出只认白名单；助手相关的键一个都不能在里面，否则填一次
        // key 就会被"换个环境"顺手带到别人的机器上。
        assert!(
            !crate::config_portability::SETTING_KEYS
                .iter()
                .any(|k| k.starts_with("assistant_")),
            "assistant_* 不能进 config_portability 白名单"
        );
    }

    #[test]
    fn saving_without_a_key_keeps_the_existing_one() {
        let dir = temp_dir();
        let db = db(&dir);
        let id = identity(&dir);
        set_config(&db, &dir, &id, "https://a.example.com/v1", "m1", Some("k1")).unwrap();
        set_config(&db, &dir, &id, "https://b.example.com/v1", "m2", None).unwrap();

        let cfg = config(&db, &dir);
        assert_eq!(cfg.base_url, "https://b.example.com/v1");
        assert_eq!(cfg.model, "m2");
        assert!(cfg.has_key);
        assert_eq!(api_key(&dir, &id).as_deref(), Some("k1"));
    }

    #[test]
    fn an_empty_key_clears_it() {
        let dir = temp_dir();
        let db = db(&dir);
        let id = identity(&dir);
        set_config(&db, &dir, &id, "https://a.example.com/v1", "m", Some("k")).unwrap();
        set_config(&db, &dir, &id, "https://a.example.com/v1", "m", Some("  ")).unwrap();
        assert!(api_key(&dir, &id).is_none());
        assert!(!config(&db, &dir).has_key);
    }

    #[test]
    fn plain_http_is_refused_except_on_loopback() {
        assert!(validate_base_url("https://api.example.com/v1").is_ok());
        assert!(validate_base_url("http://127.0.0.1:11434/v1").is_ok());
        assert!(validate_base_url("http://localhost:8080/v1").is_ok());
        assert!(validate_base_url("http://api.example.com/v1").is_err());
        assert!(validate_base_url("api.example.com").is_err());
        assert!(validate_base_url("ftp://x").is_err());
    }

    #[test]
    fn ready_needs_all_three_pieces() {
        let dir = temp_dir();
        let db = db(&dir);
        let id = identity(&dir);
        assert!(ready(&db, &dir, &id).is_none(), "什么都没配时不能用");
        assert!(!config_for(&db, &dir, &id).ready, "没配好时前端要看到 ready=false");
        set_config(&db, &dir, &id, "", "m", Some("k")).unwrap();
        assert!(ready(&db, &dir, &id).is_none(), "缺地址不能用");
        assert!(!config_for(&db, &dir, &id).ready);
        set_config(&db, &dir, &id, "https://a.example.com/v1", "m", Some("")).unwrap();
        assert!(ready(&db, &dir, &id).is_none(), "缺 key 不能用");
        assert!(!config_for(&db, &dir, &id).ready);
        set_config(&db, &dir, &id, "https://a.example.com/v1", "m", Some("k")).unwrap();
        assert!(ready(&db, &dir, &id).is_some());
        assert!(config_for(&db, &dir, &id).ready, "三样齐了前端才放行");
    }

    /// 拿一个本地假服务端跑一次真实请求：验证路径、Bearer 头和解析。
    #[test]
    fn complete_talks_openai_compatible_json() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 8192];
            let n = sock.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            assert!(req.starts_with("POST /v1/chat/completions"), "{req}");
            assert!(req.to_lowercase().contains("authorization: bearer sk-test"), "{req}");
            assert!(req.contains("\"model\":\"m1\""), "{req}");
            let body = r#"{"choices":[{"message":{"role":"assistant","content":"  你好，我在。  "}}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).unwrap();
        });

        let out = complete(&format!("http://127.0.0.1:{port}/v1"), "sk-test", "m1", "在吗").unwrap();
        assert_eq!(out, "你好，我在。", "两侧空白要去掉");
        server.join().unwrap();
    }

    /// 卡 D：多轮进来时，`messages` 必须是 system 打头、按顺序排列的一串。
    #[test]
    fn complete_chat_sends_the_whole_thread_under_one_system_prompt() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 16384];
            let n = sock.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = req.split("\r\n\r\n").nth(1).expect("要有请求体");
            let json: serde_json::Value = serde_json::from_str(body).unwrap();
            let msgs = json["messages"].as_array().unwrap();
            assert_eq!(msgs.len(), 4, "system + 三轮: {msgs:?}");
            assert_eq!(msgs[0]["role"], "system");
            assert_eq!(msgs[1]["role"], "user");
            assert_eq!(msgs[1]["content"], "第一句");
            assert_eq!(msgs[2]["role"], "assistant");
            assert_eq!(msgs[3]["role"], "user");
            // 调用方只能给 user/assistant，system 不许被顶替。
            assert!(json["messages"].as_array().unwrap()[1..].iter().all(|m| m["role"] != "system"));

            let reply = r#"{"choices":[{"message":{"content":"好的"}}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                reply.len(),
                reply
            );
            sock.write_all(resp.as_bytes()).unwrap();
        });

        let turns = [
            Turn::user("第一句"),
            Turn::assistant("第一句的回答"),
            Turn::user("第二句"),
        ];
        let out = complete_chat(&format!("http://127.0.0.1:{port}/v1"), "sk-test", "m1", &turns)
            .unwrap();
        assert_eq!(out, "好的");
        server.join().unwrap();
    }
}
