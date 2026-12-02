//! The `chat` service: a view may put a message into the conversation it was
//! opened in.
//!
//! This is the first door that writes into the one thing C-Chat is actually
//! for. The locks:
//!
//!   1. **A permission, not a default.** `send:messages` is High risk, default
//!      `ask`, and the host refuses when it is not `allow`. The view learns
//!      this from `cc:init.services` before it ever tries.
//!   2. **Attribution is in the text.** Every body is prefixed with the
//!      package's own name (`〔Notes〕…`). A message a plugin wrote can never
//!      be mistaken for a message a person typed — no separate message type,
//!      no renderer, just visible provenance.
//!   3. **One conversation.** The target chat comes from the frame's own
//!      context (`chatId` / `chatType` supplied by the host), and the backend
//!      re-checks it: direct chats must be accepted friends, groups must be
//!      ones this account belongs to. A frame cannot address an arbitrary peer.
//!   4. **Slow by design.** 2 s between sends, 20 per minute, 500 characters.
//!      A plugin that wants to stream should use the realtime band, which is
//!      built for small disposable frames and costs no storage.
//!
//! Deliberately absent: reading messages, editing, deleting, receipts, typing
//! indicators. Each of those is a separate door with its own risk story.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use tauri::Runtime;

use crate::db::Database;
use crate::ext;
use crate::messaging;
use crate::AppState;

/// One message, not a document. 500 characters is already a long chat line.
pub const MAX_TEXT_CHARS: usize = 500;
/// Two sends this close together means "streaming", which belongs elsewhere.
pub const MIN_GAP: Duration = Duration::from_secs(2);
/// Ceiling per extension per minute, independent of the gap.
pub const MAX_PER_MINUTE: usize = 20;

struct Bucket {
    last: Instant,
    recent: Vec<Instant>,
}

fn buckets() -> MutexGuard<'static, HashMap<String, Bucket>> {
    static B: OnceLock<Mutex<HashMap<String, Bucket>>> = OnceLock::new();
    B.get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Rate limit check. Returns a human reason, because the view shows it.
fn take_slot(ext_id: &str, now: Instant) -> Result<(), String> {
    let mut map = buckets();
    let b = map.entry(ext_id.to_string()).or_insert_with(|| Bucket {
        last: now - MIN_GAP,
        recent: Vec::new(),
    });
    if now.duration_since(b.last) < MIN_GAP {
        return Err(format!(
            "too soon: wait {}s between messages",
            MIN_GAP.as_secs()
        ));
    }
    b.recent.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
    if b.recent.len() >= MAX_PER_MINUTE {
        return Err(format!(
            "rate limit: {MAX_PER_MINUTE} messages per minute"
        ));
    }
    b.last = now;
    b.recent.push(now);
    Ok(())
}

/// Forget a package's counters (uninstall / disable).
pub fn forget(ext_id: &str) {
    buckets().remove(ext_id);
}

/// Forget every package's counters (account switch / profile teardown).
pub fn forget_all() {
    buckets().clear();
}

/// Trim, reject empty, strip control characters (newlines survive), cap length
/// in characters rather than bytes so a Chinese line is not halved.
fn clean_text(text: &str) -> Result<String, String> {
    let cleaned: String = text
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return Err("message is empty".into());
    }
    let len = trimmed.chars().count();
    if len > MAX_TEXT_CHARS {
        return Err(format!(
            "too long: {len} characters, limit is {MAX_TEXT_CHARS}"
        ));
    }
    Ok(trimmed.to_string())
}

/// Provenance as visible text. No message type, no renderer, no ambiguity.
fn attributed(name: &str, text: &str) -> String {
    format!("〔{name}〕{text}")
}

fn check_service(db: &Database, ext_id: &str) -> Result<(), String> {
    if ext::state_of(db, ext_id).as_deref() != Some("enabled") {
        return Err(format!("extension `{ext_id}` is not enabled"));
    }
    // Card 29: `send:messages:text` is the honest name for what this has always
    // done — one text line, attributed. The old name still works, because it was
    // never wider than the new one.
    let allowed = ext::grant_of(db, ext_id, "send:messages:text").as_deref() == Some("allow")
        || ext::grant_of(db, ext_id, "send:messages").as_deref() == Some("allow");
    if !allowed {
        return Err("permission `send:messages:text` is not allowed".into());
    }
    Ok(())
}

/// Called by a view, never by the wasm guest.
pub async fn send<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    ext_id: &str,
    chat_id: &str,
    chat_type: &str,
    text: &str,
) -> Result<messaging::MessageRow, String> {
    check_service(&state.db, ext_id)?;
    let manifest = ext::stored_manifest(&state.db, ext_id)?;
    let body = clean_text(text)?;
    if chat_id.trim().is_empty() {
        return Err("no conversation is open for this view".into());
    }
    // The chat is checked before the budget is spent, so a refused target
    // never costs the extension one of its twenty slots.
    match chat_type {
        "direct" => {}
        "group" => {
            // A group chat's id *is* its topic, so membership is "there is a
            // live group row carrying this topic". A view cannot invent a
            // topic and publish into somebody else's group.
            let known = crate::groups::get_groups(&state.db)
                .into_iter()
                .any(|g| g.topic == chat_id && !g.disbanded);
            if !known {
                return Err("this account is not in that group".into());
            }
        }
        other => return Err(format!("unsupported chat type `{other}`")),
    }
    take_slot(ext_id, Instant::now())?;

    let content = attributed(&manifest.name, &body);
    let row = if chat_type == "group" {
        messaging::send_group_typed(state, app, chat_id, "text", &content, Vec::new()).await?
    } else {
        messaging::send_direct_typed(state, app, chat_id, "text", &content, Vec::new()).await?
    };

    let _ = state.db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            ext_id,
            "chat:send",
            format!(
                "{} chars into {} {}",
                body.chars().count(),
                chat_type,
                chat_id
            )
        ],
    );
    Ok(row)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_trimmed_capped_and_stripped_of_controls() {
        assert_eq!(clean_text("  hi\n").unwrap(), "hi");
        assert!(clean_text(" \n\t ").is_err());
        let long: String = "字".repeat(MAX_TEXT_CHARS + 1);
        let err = clean_text(&long).unwrap_err();
        assert!(err.starts_with("too long"), "{err}");
        // Exactly at the cap is fine, and counted in characters, not bytes.
        let edge: String = "字".repeat(MAX_TEXT_CHARS);
        assert_eq!(clean_text(&edge).unwrap().chars().count(), MAX_TEXT_CHARS);
        // A NUL or escape sequence cannot sneak into a message body.
        assert_eq!(clean_text("a\u{0}b\u{7}c").unwrap(), "abc");
    }

    #[test]
    fn attribution_is_visible_text() {
        let body = attributed("Notes", "hello");
        assert!(body.starts_with("〔Notes〕"), "{body}");
        assert!(body.ends_with("hello"));
    }

    #[test]
    fn the_host_says_how_long_to_wait() {
        let id = "cc.chat.test";
        forget(id);
        let t0 = Instant::now();
        assert!(take_slot(id, t0).is_ok());
        let early = take_slot(id, t0 + Duration::from_millis(200)).unwrap_err();
        assert!(early.starts_with("too soon"), "{early}");
        assert!(take_slot(id, t0 + MIN_GAP).is_ok());
        forget(id);
    }

    #[test]
    fn the_minute_ceiling_stops_a_chatty_extension() {
        let id = "cc.chat.burst";
        forget(id);
        let t0 = Instant::now();
        for i in 0..MAX_PER_MINUTE {
            take_slot(id, t0 + MIN_GAP * i as u32).unwrap();
        }
        let err = take_slot(id, t0 + MIN_GAP * MAX_PER_MINUTE as u32).unwrap_err();
        assert!(err.starts_with("rate limit"), "{err}");
        // A minute later the window has rolled and one message is allowed.
        let later = t0 + MIN_GAP * MAX_PER_MINUTE as u32 + Duration::from_secs(60);
        assert!(take_slot(id, later).is_ok());
        forget(id);
    }
}
