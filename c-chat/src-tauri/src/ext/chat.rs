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
    media_buckets().remove(ext_id);
}

/// Forget every package's counters (account switch / profile teardown).
pub fn forget_all() {
    buckets().clear();
    media_buckets().clear();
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
    // never wider than the new one. Either name may be at `allow` or at `ask`;
    // an `ask` is answered per message, in this call.
    Ok(())
}

/// The door, asked at the moment the message is about to land in the room.
///
/// `chat_id` is the target (`peer id` for a direct chat, `topic` for a group).
/// A `restricted` grant is held to the conversations the user circled: the
/// message either goes to one of those or it does not go at all.
fn check_send(db: &Database, ext_id: &str, chat_id: &str, text: &str) -> Result<(), String> {
    let perm = if ext::grant_of(db, ext_id, "send:messages:text").is_some() {
        "send:messages:text"
    } else if ext::grant_of(db, ext_id, "send:messages").is_some() {
        "send:messages"
    } else {
        return Err(format!("`{ext_id}` has not declared `send:messages:text`"));
    };
    ext::guard_scoped(
        db,
        ext_id,
        perm,
        chat_id,
        &format!("在这个会话里发一条消息：「{}」", truncate_for_prompt(text)),
    )
}

fn truncate_for_prompt(text: &str) -> String {
    let mut out: String = text.chars().take(40).collect();
    if text.chars().count() > 40 {
        out.push('…');
    }
    out
}

// ---- pictures (card 31) ----------------------------------------------------

/// One picture every few seconds, and six a minute. An image is kilobytes to
/// megabytes and lands as a bubble on somebody else's screen.
pub const MEDIA_MIN_GAP: Duration = Duration::from_secs(5);
pub const MEDIA_MAX_PER_MINUTE: usize = 6;
/// An image someone might actually send, not a disk image.
pub const MAX_MEDIA_BYTES: u64 = 8 * 1024 * 1024;

struct MediaBucket {
    last: Instant,
    recent: Vec<Instant>,
}

fn media_buckets() -> MutexGuard<'static, HashMap<String, MediaBucket>> {
    static B: OnceLock<Mutex<HashMap<String, MediaBucket>>> = OnceLock::new();
    B.get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn take_media_slot(ext_id: &str, now: Instant) -> Result<(), String> {
    let mut map = media_buckets();
    let b = map.entry(ext_id.to_string()).or_insert_with(|| MediaBucket {
        last: now - MEDIA_MIN_GAP,
        recent: Vec::new(),
    });
    if now.duration_since(b.last) < MEDIA_MIN_GAP {
        return Err(format!(
            "too soon: wait {}s between pictures",
            MEDIA_MIN_GAP.as_secs()
        ));
    }
    b.recent.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
    if b.recent.len() >= MEDIA_MAX_PER_MINUTE {
        return Err(format!(
            "rate limit: {MEDIA_MAX_PER_MINUTE} pictures per minute"
        ));
    }
    b.last = now;
    b.recent.push(now);
    Ok(())
}

fn check_media_service(db: &Database, ext_id: &str) -> Result<(), String> {
    if ext::state_of(db, ext_id).as_deref() != Some("enabled") {
        return Err(format!("extension `{ext_id}` is not enabled"));
    }
    Ok(())
}

/// The picture's own gate, asked with the file in hand.
fn check_media_send(
    db: &Database,
    ext_id: &str,
    chat_id: &str,
    name: &str,
    size: u64,
) -> Result<(), String> {
    ext::guard_scoped(
        db,
        ext_id,
        "send:messages:media",
        chat_id,
        &format!("在这个会话里发一张图：{name}（{} KB）", (size / 1024).max(1)),
    )
}

/// Everything that can be checked without a live account: the door, the handle,
/// the kind, the size. Split out so the rules are testable without an AppState.
fn vet_media(
    db: &Database,
    ext_id: &str,
    chat_id: &str,
    handle: &str,
) -> Result<(std::path::PathBuf, String, u64), String> {
    check_media_service(db, ext_id)?;
    let (path, name, size) = super::files::path_of(ext_id, handle)?;
    check_media_send(db, ext_id, chat_id, &name, size)?;
    if !crate::files::is_image_name(&name) {
        return Err("only pictures can be sent this way".into());
    }
    if size > MAX_MEDIA_BYTES {
        return Err(format!("too large: {size} bytes, limit is {MAX_MEDIA_BYTES}"));
    }
    Ok((path, name, size))
}

/// Send one picture the user picked, into the conversation on screen.
///
/// The bytes come from a picked handle, never from a path: a view cannot send a
/// file it was not handed. Images only, up to 8 MB, five seconds apart. There is
/// deliberately no caption parameter — a caption is a text message, and text
/// messages already carry the package's name in front. Letting an image carry
/// text would create a bubble whose provenance depends on a field the package
/// controls.
pub async fn send_media<R: Runtime>(
    state: &Arc<AppState>,
    app: &tauri::AppHandle<R>,
    ext_id: &str,
    chat_id: &str,
    chat_type: &str,
    handle: &str,
) -> Result<crate::files::TransferInfo, String> {
    if chat_id.trim().is_empty() {
        return Err("no conversation is open for this view".into());
    }
    let (path, _name, size) = vet_media(&state.db, ext_id, chat_id, handle)?;
    match chat_type {
        "direct" => {}
        "group" => {
            let known = crate::groups::get_groups(&state.db)
                .into_iter()
                .any(|g| g.topic == chat_id && !g.disbanded);
            if !known {
                return Err("this account is not in that group".into());
            }
        }
        other => return Err(format!("unsupported chat type `{other}`")),
    }
    take_media_slot(ext_id, Instant::now())?;

    let row = if chat_type == "group" {
        crate::files::send_group_file(state, app, chat_id, &path.to_string_lossy()).await?
    } else {
        crate::files::send_file(state, app, chat_id, &path.to_string_lossy()).await?
    };

    let _ = state.db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            ext_id,
            "chat:send-media",
            format!("{size} bytes into {chat_type} {chat_id}")
        ],
    );
    Ok(row)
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
    // Asked after the target and the budget are settled, so the question names
    // the text that would really appear in the room.
    check_send(&state.db, ext_id, chat_id, &content)?;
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
    fn a_picture_needs_its_own_grant_a_handle_and_an_image() {
        use std::path::PathBuf;

        struct Fx {
            db: Database,
            root: PathBuf,
            id: String,
        }
        impl Drop for Fx {
            fn drop(&mut self) {
                forget(&self.id);
                let _ = std::fs::remove_dir_all(&self.root);
            }
        }

        let root = std::env::temp_dir().join(format!(
            "cchat-sendmedia-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("ext")).unwrap();
        let db = Database::new(&root.join("data.db")).unwrap();
        let id = "cc.chat.media".to_string();
        let dir = root.join("ext").join(&id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            r#"{"manifest_version":2,"id":"cc.chat.media","name":"Shots","version":"1.0.0",
                "views":[{"id":"panel","title":"P","container":"sidebar","entry":"panel.html"}],
                "permissions":["files:read:picked","send:messages:media"]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("panel.html"), "<html></html>").unwrap();
        let fx = Fx { db, root: root.join("ext"), id };

        ext::scan_at(&fx.db, &fx.root);
        ext::set_permission(&fx.db, &fx.id, "send:messages:media", "deny").unwrap();
        ext::set_permission(&fx.db, &fx.id, "files:read:picked", "allow").unwrap();
        ext::set_enabled_at(&fx.db, &fx.root, &fx.id, true).unwrap();

        // Two small files: one picture, one not.
        let png = root.join("shot.png");
        let txt = root.join("notes.txt");
        std::fs::write(&png, [0x89u8, b'P', b'N', b'G']).unwrap();
        std::fs::write(&txt, "hello").unwrap();
        let shot = super::super::files::pick(&fx.db, &fx.id, &png).unwrap();
        let notes = super::super::files::pick(&fx.db, &fx.id, &txt).unwrap();
        let shot = shot["handle"].as_str().unwrap().to_string();
        let notes = notes["handle"].as_str().unwrap().to_string();

        // Permission "no": refused before the handle is even looked at.
        assert!(vet_media(&fx.db, &fx.id, "peer-1", &shot)
            .unwrap_err()
            .contains("send:messages:media"));

        ext::set_permission(&fx.db, &fx.id, "send:messages:media", "allow").unwrap();
        // A handle that belongs to nobody is not a file.
        assert!(vet_media(&fx.db, &fx.id, "peer-1", "f99").unwrap_err().contains("unknown handle"));
        // A picked file that is not a picture is not a picture.
        assert!(vet_media(&fx.db, &fx.id, "peer-1", &notes)
            .unwrap_err()
            .contains("only pictures"));
        // The picture passes, and nothing but the path leaves.
        let (path, name, size) = vet_media(&fx.db, &fx.id, "peer-1", &shot).unwrap();
        assert_eq!(name, "shot.png");
        assert_eq!(size, 4);
        assert!(path.ends_with("shot.png"));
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
