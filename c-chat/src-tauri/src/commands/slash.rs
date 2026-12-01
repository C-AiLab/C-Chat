//! Native slash commands (/clear, /ping, /help) — moved verbatim out of the
//! removed `plugins/mod.rs` during the plugin-subsystem excision (card 0,
//! docs/PLUGIN_EXCISION.md). These three commands are Rust-core chat UX,
//! not plugin functionality: the composer keeps offering them and the
//! `list_commands` / `execute_command` Tauri commands keep their names.
//! The plugin-declared command half of the old registry was deleted with
//! the subsystem — only the fixed native table remains.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Serialize;
use tauri::State;

use crate::db::Database;

// ---------------------------------------------------------------------------
// Wire types (unchanged shape — the frontend SlashCommand type is untouched)
// ---------------------------------------------------------------------------

/// One entry of `list_commands` — native only since the excision; the
/// `plugin` kind is no longer produced but the field stays (wire compat).
#[derive(Serialize)]
pub struct SlashCommand {
    /// Bare name, no leading `/` (e.g. "ping").
    pub name: String,
    /// "native" | "plugin" — the frontend draws a different glyph per kind.
    pub kind: &'static str,
    /// Owning plugin id (kind = "plugin" only; always None now).
    pub plugin_id: Option<String>,
    /// Manifest icon (emoji) for plugin commands; native uses its own glyph.
    pub icon: Option<String>,
    /// Localized one-line description ("zh-CN"/"en-US" keys).
    pub description: HashMap<String, String>,
    /// Optional usage hint, e.g. "@user [reason]".
    pub args_hint: Option<String>,
}

/// Result of `execute_command`. `note` is an i18n KEY the frontend
/// translates ("" = silent); `reload` tells it to refetch this chat's
/// messages (fold flags changed, e.g. after /clear).
#[derive(Serialize)]
pub struct CommandOutcome {
    pub ok: bool,
    pub note: String,
    pub reload: bool,
}

/// The fixed native command table (Rust core logic, no plugin involved).
fn native_commands() -> Vec<SlashCommand> {
    let mk = |name: &str, zh: &str, en: &str| SlashCommand {
        name: name.to_string(),
        kind: "native",
        plugin_id: None,
        icon: None,
        description: HashMap::from([
            ("zh-CN".to_string(), zh.to_string()),
            ("en-US".to_string(), en.to_string()),
        ]),
        args_hint: None,
    };
    vec![
        mk("clear", "清空当前聊天（折叠消息，可展开恢复）", "Clear this chat (folds messages, expandable)"),
        mk("ping", "查看本端状态与对端连通性", "Show local status and peer connectivity"),
        mk("help", "列出全部可用指令", "List all available commands"),
    ]
}

/// All commands the composer may offer: the fixed native table plus every
/// command an installed extension declares (card 4).
///
/// Extension commands reuse the `kind: "plugin"` slot the frontend already
/// draws differently — that is why the composer needs no change to show them.
pub fn list_slash_commands(db: &Database) -> Vec<SlashCommand> {
    let mut list = native_commands();
    for c in crate::ext::runtime::commands_at(db, &crate::ext::extensions_root()) {
        list.push(SlashCommand {
            name: c.id.clone(),
            kind: "plugin",
            plugin_id: Some(c.extension_id.clone()),
            icon: None,
            description: HashMap::from([
                ("zh-CN".to_string(), c.description.clone()),
                ("en-US".to_string(), c.description.clone()),
            ]),
            args_hint: None,
        });
    }
    list
}

/// Pick the description for the UI language ("zh…"/"en…"/"system").
fn desc_of(map: &HashMap<String, String>, lang: &str) -> String {
    let prefer_en = lang.starts_with("en");
    let first = if prefer_en { "en-US" } else { "zh-CN" };
    let second = if prefer_en { "zh-CN" } else { "en-US" };
    map.get(first)
        .or_else(|| map.get(second))
        .or_else(|| map.values().next())
        .cloned()
        .unwrap_or_default()
}

/// Localize the two card strings /ping and /help produce (backend-generated
/// cards; everything user-facing elsewhere goes through frontend i18n keys).
fn native_card_text(key: &str, lang: &str) -> &'static str {
    let en = lang.starts_with("en");
    match key {
        "peer_online" if en => "● peer online (E2E session ready)",
        "peer_online" => "● 对端在线（E2E 会话就绪）",
        "peer_offline" if en => "○ peer offline (message would queue)",
        "peer_offline" => "○ 对端离线（消息将进入离线队列）",
        "members" if en => "members",
        "members" => "名成员",
        "help_title" if en => "Available commands",
        "help_title" => "可用指令",
        _ => "",
    }
}

/// Native command dispatch (Rust core logic). Returns None when the command
/// is not native.
fn execute_native<R: tauri::Runtime>(
    state: &Arc<crate::AppState>,
    app: &tauri::AppHandle<R>,
    command: &str,
    _args: &str,
    chat_id: &str,
    chat_type: &str,
) -> Option<CommandOutcome> {
    let lang = crate::user::get_setting(&state.db, "language").unwrap_or_default();
    match command {
        // Visual clear: fold every row of this chat. Rows are NEVER deleted
        // (house rule) — the placeholder bar can expand them all back.
        "clear" => {
            let n = state
                .db
                .execute(
                    "UPDATE messages SET is_folded = 1 WHERE chat_id = ?1 AND is_folded = 0",
                    &[&chat_id],
                )
                .unwrap_or(0);
            tracing::debug!(chat_id, folded = n, "slash /clear");
            Some(CommandOutcome {
                ok: true,
                note: "command.cleared".into(),
                reload: true,
            })
        }
        // Local heartbeat card: timestamp + peer connectivity. There is no
        // wire-level ping protocol (adding one would change the encrypted
        // schema), so this reports the authoritative local view instead of
        // inventing a round-trip number.
        "ping" => {
            let time = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
            let mut rows = vec![serde_json::json!({
                "type": "text",
                "text": format!("⏱ {time}")
            })];
            if chat_type == "direct" {
                let online = state.is_online(chat_id);
                rows.push(serde_json::json!({
                    "type": "text",
                    "text": native_card_text(if online { "peer_online" } else { "peer_offline" }, &lang)
                }));
            } else if let Some(group) = crate::groups::group_id_by_topic(&state.db, chat_id)
                .and_then(|gid| crate::groups::get_group(&state.db, gid))
            {
                rows.push(serde_json::json!({
                    "type": "text",
                    "text": format!("👥 {} {}", group.member_count, native_card_text("members", &lang))
                }));
            }
            insert_native_card(state, app, chat_id, chat_type, "PONG", rows);
            Some(CommandOutcome {
                ok: true,
                note: String::new(),
                reload: false,
            })
        }
        // Card listing every available command.
        "help" => {
            let mut rows = Vec::new();
            for cmd in list_slash_commands(&state.db) {
                let hint = cmd.args_hint.as_deref().unwrap_or("");
                rows.push(serde_json::json!({
                    "type": "text",
                    "text": format!("/{} {} — {}", cmd.name, hint, desc_of(&cmd.description, &lang)).trim().to_string()
                }));
            }
            insert_native_card(state, app, chat_id, chat_type, native_card_text("help_title", &lang), rows);
            Some(CommandOutcome {
                ok: true,
                note: String::new(),
                reload: false,
            })
        }
        _ => None,
    }
}

/// Store a backend-generated card as a local message row (content_type
/// "card" — the frontend's directive renderer picks it up) and emit it.
fn insert_native_card<R: tauri::Runtime>(
    state: &Arc<crate::AppState>,
    app: &tauri::AppHandle<R>,
    chat_id: &str,
    chat_type: &str,
    title: &str,
    rows: Vec<serde_json::Value>,
) {
    let directive = serde_json::json!({ "card": { "title": title, "rows": rows } }).to_string();
    let username = state
        .username
        .lock()
        .expect("username mutex")
        .clone()
        .unwrap_or_default();
    let row = crate::messaging::insert_message_with_mentions(
        &state.db,
        chat_id,
        chat_type,
        &state.peer_id_str,
        &username,
        "card",
        &directive,
        &chrono::Utc::now().to_rfc3339(),
        true,
        &uuid::Uuid::new_v4().to_string(),
        &[],
    );
    crate::events::emit_event(app, crate::events::NEW_MESSAGE, &row);
}

/// The `execute_command` core: native commands only since the excision.
pub fn execute_slash_command<R: tauri::Runtime>(
    state: &Arc<crate::AppState>,
    app: &tauri::AppHandle<R>,
    command: &str,
    args: &str,
    chat_id: &str,
) -> Result<CommandOutcome, String> {
    let command = command.trim().trim_start_matches('/').to_ascii_lowercase();
    if command.is_empty() {
        return Err("empty_command".into());
    }
    // Resolve the chat type from the database (a group topic resolves to a
    // group id; anything else is a direct peer id).
    let chat_type = if crate::groups::group_id_by_topic(&state.db, chat_id).is_some() {
        "group"
    } else {
        "direct"
    };

    // Native commands — Rust core logic.
    if let Some(outcome) = execute_native(state, app, &command, args, chat_id, chat_type) {
        return Ok(outcome);
    }

    // Extension-declared commands (card 4). The guest answers JSON; its
    // `text` field becomes a card in the chat, the same shape /ping uses.
    match crate::ext::runtime::invoke_command_at(
        &crate::ext::extensions_root(),
        &state.db,
        &command,
        args,
        chat_id,
        chat_type,
    ) {
        Ok((ext_id, answer)) => {
            if let Some(text) = crate::ext::runtime::card_text(&answer) {
                let title = format!("/{command} · {ext_id}");
                insert_native_card(
                    state,
                    app,
                    chat_id,
                    chat_type,
                    &title,
                    vec![serde_json::json!({ "type": "text", "text": text })],
                );
            }
            Ok(CommandOutcome {
                ok: true,
                note: String::new(),
                reload: false,
            })
        }
        Err(e) if e == "unknown_command" => Err("unknown_command".into()),
        Err(e) => Err(e),
    }
}

// ---------------------------------------------------------------------------
// Tauri commands — same names as before the excision
// ---------------------------------------------------------------------------

/// All slash commands the composer offers (native table).
#[tauri::command]
pub fn list_commands(
    mgr: State<'_, Arc<crate::account::AccountManager>>,
) -> Vec<SlashCommand> {
    let state = mgr.current();
    list_slash_commands(&state.db)
}

/// Execute a `/command` in a chat. NEVER sends a normal message — the
/// frontend already refuses to route slash input through `send_message`;
/// this is the only path for it.
#[tauri::command]
pub fn execute_command(
    mgr: State<'_, Arc<crate::account::AccountManager>>,
    app: tauri::AppHandle,
    command: String,
    args: String,
    chat_id: String,
) -> Result<CommandOutcome, String> {
    let state = mgr.current();
    execute_slash_command(&state, &app, &command, &args, &chat_id)
}
