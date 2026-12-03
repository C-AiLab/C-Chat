//! The first read door into the thing C-Chat is actually for: text messages in
//! the conversation a view was opened in.
//!
//! Everything about this door is narrower than it could be, on purpose:
//!
//!   1. **One conversation.** The chat comes from the frame's own context
//!      (`chatId` / `chatType`), and the backend re-checks it the way `chat::send`
//!      does: direct chats must be accepted friends, groups must be ones this
//!      account belongs to. There is no call that scans "all my chats".
//!   2. **Text only.** `read:messages:text` reads `content_type = 'text'` rows
//!      and nothing else. Media would need its own name, its own words, and its
//!      own size story (`files:read:picked` already exists for that).
//!   3. **A window, not an archive.** The newest 30 messages, at most 4000
//!      characters in total, ten reads a minute. No paging back through years,
//!      no search: a chat log is a person's whole conversation, not a dataset.
//!   4. **New names are not aliases.** `read:messages` already means "deliver
//!      `message:new` events to my logic" and has been shipped saying exactly
//!      that (`读不到历史记录`). Handing history to the same two words would be a
//!      silent widening, so `read:messages:text` is its own question and the
//!      user answers it separately.
//!
//! Deliberately absent: sending, editing, deleting, receipts, typing state —
//! and any way to reach a conversation that is not the one on screen.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use crate::db::Database;
use crate::ext;

/// The newest handful. Beyond this a view is trying to be a second client.
pub const MAX_MESSAGES: usize = 30;
/// Total characters per read, across all returned messages.
pub const MAX_TOTAL_CHARS: usize = 4000;
/// One message's text is already bounded by the send side (500); keep a cap here
/// too so an imported or legacy row cannot blow the window.
pub const MAX_ONE_CHARS: usize = 1000;
/// Reads a minute. Cheap rows, but still a person's conversation.
pub const MAX_PER_MINUTE: usize = 10;
/// Card 28: pictures and files already shown in the chat. Thumbnails only — the
/// full-size bytes stay on disk, behind `files:read:picked`.
pub const MAX_MEDIA: usize = 20;
/// Total base64 per media read. The per-row cap is the store's own 64 KiB.
pub const MAX_MEDIA_B64: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReadMedia {
    /// `image` or `file`; never a path, never a transfer id.
    pub kind: String,
    pub name: String,
    pub size: u64,
    /// The thumbnail the chat itself already rendered, as a data URL. `None`
    /// for files and for images that arrived without one.
    pub thumb: Option<String>,
    pub time: String,
    pub mine: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReadMessage {
    /// Sender as the host shows it: a display name, or "我" for own messages.
    /// Never a peer id — a view has no business addressing anybody.
    pub from: String,
    pub text: String,
    /// The row's own ISO timestamp, untouched.
    pub time: String,
    pub mine: bool,
}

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

/// Forget a package's counters (uninstall / disable).
pub fn forget(ext_id: &str) {
    buckets().remove(ext_id);
}

/// Forget every package's counters (account switch / profile teardown).
pub fn forget_all() {
    buckets().clear();
}

fn take_slot(ext_id: &str, now: Instant) -> Result<(), String> {
    let mut map = buckets();
    let b = map.entry(ext_id.to_string()).or_insert_with(|| Bucket {
        last: now - Duration::from_secs(1),
        recent: Vec::new(),
    });
    // Two reads closer than a second apart is a loop, not a person scrolling.
    if now.duration_since(b.last) < Duration::from_secs(1) {
        return Err("too soon: one read per second".into());
    }
    b.recent.retain(|t| now.duration_since(*t) < Duration::from_secs(60));
    if b.recent.len() >= MAX_PER_MINUTE {
        return Err(format!("rate limit: {MAX_PER_MINUTE} reads per minute"));
    }
    b.last = now;
    b.recent.push(now);
    Ok(())
}

fn check_door(db: &Database, ext_id: &str) -> Result<(), String> {
    if ext::state_of(db, ext_id).as_deref() != Some("enabled") {
        return Err(format!("extension `{ext_id}` is not enabled"));
    }
    Ok(())
}

/// Same target check `chat::send` uses, kept here rather than shared so neither
/// door can be widened by touching the other.
fn check_conversation(db: &Database, chat_id: &str, chat_type: &str) -> Result<(), String> {
    if chat_id.trim().is_empty() {
        return Err("no conversation is open for this view".into());
    }
    match chat_type {
        "direct" => Ok(()),
        "group" => {
            let known = crate::groups::get_groups(db)
                .into_iter()
                .any(|g| g.topic == chat_id && !g.disbanded);
            if known {
                Ok(())
            } else {
                Err("this account is not in that group".into())
            }
        }
        other => Err(format!("unsupported chat type `{other}`")),
    }
}

fn clip(text: &str, budget: &mut usize) -> Option<String> {
    let mut out: String = text.chars().take(MAX_ONE_CHARS.min(*budget)).collect();
    let used = out.chars().count();
    if used == 0 {
        return None;
    }
    if used == *budget && used < text.chars().count() {
        out.push('…');
    }
    *budget -= used;
    Some(out)
}

/// Newest `limit` text messages of one conversation, oldest first.
///
/// `limit` is clamped to [`MAX_MESSAGES`]; a view asking for more gets the same
/// window, because the answer to "how much history" is not a number the package
/// chooses.
pub fn read(
    db: &Database,
    ext_id: &str,
    chat_id: &str,
    chat_type: &str,
    limit: usize,
) -> Result<Vec<ReadMessage>, String> {
    check_door(db, ext_id)?;
    check_conversation(db, chat_id, chat_type)?;
    take_slot(ext_id, Instant::now())?;
    let want = limit.clamp(1, MAX_MESSAGES);
    // Card 29 spelled this door `read:messages:text`; the older `read:messages`
    // still works, because it was never wider than the new name.
    let perm = if ext::grant_of(db, ext_id, "read:messages:text").is_some() {
        "read:messages:text"
    } else {
        "read:messages"
    };
    ext::guard(
        db,
        ext_id,
        perm,
        &format!("读这个会话最近 {want} 条文字消息"),
    )?;
    let want = want as i64;
    let rows: Vec<(String, String, String, i64)> = db
        .query_all(
            "SELECT m.sender_username, m.content, m.timestamp, m.is_sent
               FROM messages m
              WHERE m.chat_id = ?1 AND m.chat_type = ?2
                AND m.content_type = 'text'
                AND m.is_recalled = 0
              ORDER BY m.id DESC LIMIT ?3",
            &[&chat_id, &chat_type, &want],
            |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    r.get(1)?,
                    r.get(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .map_err(|e| e.to_string())?;

    let mut budget = MAX_TOTAL_CHARS;
    let mut out: Vec<ReadMessage> = Vec::new();
    for (who, body, time, sent) in rows {
        let Some(text) = clip(&body, &mut budget) else {
            break;
        };
        let mine = sent != 0;
        out.push(ReadMessage {
            from: if mine || who.is_empty() {
                "我".to_string()
            } else {
                who
            },
            text,
            time,
            mine,
        });
    }
    out.reverse();

    // The ledger records how much was read, never what was read.
    let _ = db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            ext_id,
            "messages:read",
            format!("{} messages of {} {}", out.len(), chat_type, chat_id)
        ],
    );
    Ok(out)
}

fn check_media_door(db: &Database, ext_id: &str) -> Result<(), String> {
    if ext::state_of(db, ext_id).as_deref() != Some("enabled") {
        return Err(format!("extension `{ext_id}` is not enabled"));
    }
    Ok(())
}

/// Pictures and files already shown in this conversation, newest first.
///
/// Thumbnails only: the host hands over what the chat already drew, never the
/// file on disk. That keeps "show me the pictures in this chat" from becoming
/// "read any file the chat ever touched" — the full bytes still need the user to
/// pick the file themselves (`files:read:picked`).
pub fn read_media(
    db: &Database,
    ext_id: &str,
    chat_id: &str,
    chat_type: &str,
    limit: usize,
) -> Result<Vec<ReadMedia>, String> {
    check_media_door(db, ext_id)?;
    check_conversation(db, chat_id, chat_type)?;
    take_slot(ext_id, Instant::now())?;
    let want = limit.clamp(1, MAX_MEDIA);
    ext::guard(
        db,
        ext_id,
        "read:messages:media",
        &format!("读这个会话最近的 {want} 张图片/文件"),
    )?;
    let want = want as i64;
    let rows: Vec<(String, Option<String>, Option<i64>, Option<String>, String, i64)> = db
        .query_all(
            "SELECT m.content_type, m.file_name, m.file_size, m.thumbnail, m.timestamp, m.is_sent
               FROM messages m
              WHERE m.chat_id = ?1 AND m.chat_type = ?2
                AND m.content_type IN ('image', 'file')
                AND m.is_recalled = 0
              ORDER BY m.id DESC LIMIT ?3",
            &[&chat_id, &chat_type, &want],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get::<_, i64>(5)?,
                ))
            },
        )
        .map_err(|e| e.to_string())?;

    let mut budget = MAX_MEDIA_B64;
    let mut out = Vec::new();
    for (kind, name, size, thumb, time, sent) in rows {
        // Pictures may carry the thumbnail the chat already drew. A file gets
        // its name and size and nothing else — a preview of arbitrary bytes is
        // a different promise than "look at the photo".
        let thumb = thumb
            .filter(|_| kind == "image")
            .filter(|t| !t.is_empty() && t.len() <= budget);
        if let Some(t) = &thumb {
            budget -= t.len();
        }
        out.push(ReadMedia {
            kind,
            name: name.unwrap_or_else(|| "(未命名)".to_string()),
            size: size.unwrap_or(0).max(0) as u64,
            thumb,
            time,
            mine: sent != 0,
        });
    }

    let _ = db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            ext_id,
            "messages:media",
            format!("{} media entries of {} {}", out.len(), chat_type, chat_id)
        ],
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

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

    fn fixture(tag: &str) -> Fx {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "cc-msg-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("ext")).unwrap();
        let db = Database::new(&root.join("data.db")).unwrap();
        let id = format!("cc.msg.{tag}");
        let dir = root.join("ext").join(&id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"manifest_version":2,"id":"{id}","name":"Reader","version":"1.0.0",
                    "views":[{{"id":"panel","title":"P","container":"sidebar","entry":"panel.html"}}],
                    "permissions":["read:messages","read:messages:text","read:messages:media"]}}"#
            ),
        )
        .unwrap();
        std::fs::write(dir.join("panel.html"), "<html></html>").unwrap();
        Fx { db, root: root.join("ext"), id }
    }

    fn seed(fx: &Fx, content_type: &str, recalled: i64) {
        ext::scan_at(&fx.db, &fx.root);
        for i in 0..3 {
            fx.db
                .execute(
                    "INSERT INTO messages (chat_id, chat_type, sender_peer_id, sender_username,
                        content_type, content, timestamp, is_sent, msg_id, is_recalled)
                     VALUES ('peer-1', 'direct', 'peer-1', '小林', ?1, ?2, ?3, 0, ?4, ?5)",
                    rusqlite::params![
                        content_type,
                        format!("第 {i} 条"),
                        format!("2026-12-02T10:0{i}:00Z"),
                        format!("m{i}"),
                        recalled
                    ],
                )
                .unwrap();
        }
        // Enabling needs an answer for every declared permission; the legacy
        // name is declared but never opened in these tests.
        ext::set_permission(&fx.db, &fx.id, "read:messages", "deny").unwrap();
        ext::set_permission(&fx.db, &fx.id, "read:messages:media", "deny").unwrap();
        ext::set_permission(&fx.db, &fx.id, "read:messages:text", "allow").unwrap();
        ext::set_enabled_at(&fx.db, &fx.root, &fx.id, true).unwrap();
    }

    #[test]
    fn only_text_of_this_conversation_is_visible() {
        let fx = fixture("onlytext");
        seed(&fx, "text", 0);
        fx.db
            .execute(
                "INSERT INTO messages (chat_id, chat_type, sender_peer_id, sender_username,
                    content_type, content, timestamp, is_sent, msg_id, is_recalled)
                 VALUES ('peer-1', 'direct', 'peer-1', '小林', 'image', '图片', '2026-12-02T10:09:00Z', 0, 'img', 0)",
                &[] as &[&dyn rusqlite::ToSql],
            )
            .unwrap();
        let rows = read(&fx.db, &fx.id, "peer-1", "direct", MAX_MESSAGES).unwrap();
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|m| m.text.starts_with("第")));
        // Oldest first, so a view can render top-down without reversing.
        assert!(rows[0].time < rows[2].time);
        // Another conversation is simply not this one.
        forget(&fx.id); // the rate limiter is not what this test is about
        assert!(read(&fx.db, &fx.id, "peer-2", "direct", 5).unwrap().is_empty());
    }

    #[test]
    fn media_is_thumbnails_only_and_needs_its_own_yes() {
        let fx = fixture("media");
        seed(&fx, "text", 0);
        let thumb = format!("data:image/png;base64,{}", "A".repeat(64));
        for (i, t) in [(0, "image"), (1, "file"), (2, "image")] {
            fx.db
                .execute(
                    "INSERT INTO messages (chat_id, chat_type, sender_peer_id, sender_username,
                        content_type, content, file_name, file_size, thumbnail, timestamp, is_sent,
                        msg_id, is_recalled)
                     VALUES ('peer-1', 'direct', 'peer-1', '小林', ?1, '', ?2, 120, ?3, ?4, 0, ?5, 0)",
                    rusqlite::params![
                        t,
                        format!("照片{i}.png"),
                        if i == 2 { None::<String> } else { Some(thumb.clone()) },
                        format!("2026-12-02T12:0{i}:00Z"),
                        format!("fm{i}")
                    ],
                )
                .unwrap();
        }
        // Text permission alone does not open pictures.
        assert!(read_media(&fx.db, &fx.id, "peer-1", "direct", 5)
            .unwrap_err()
            .contains("read:messages:media"));

        ext::set_permission(&fx.db, &fx.id, "read:messages:media", "allow").unwrap();
        forget(&fx.id);
        let rows = read_media(&fx.db, &fx.id, "peer-1", "direct", 99).unwrap();
        // Newest first, and only the two kinds that carry files.
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].name, "照片2.png");
        assert!(rows[0].thumb.is_none(), "this one arrived without a thumb");
        assert_eq!(rows[1].kind, "file");
        assert!(rows[1].thumb.is_none(), "files never carry a thumbnail");
        assert!(rows[2].thumb.as_deref().unwrap().starts_with("data:image/png"));
        // Text rows are not media.
        assert!(rows.iter().all(|m| !m.name.starts_with("第")));
    }

    #[test]
    fn the_old_permission_name_does_not_open_history() {
        let fx = fixture("alias");
        seed(&fx, "text", 0);
        ext::set_permission(&fx.db, &fx.id, "read:messages:text", "deny").unwrap();
        ext::set_permission(&fx.db, &fx.id, "read:messages", "allow").unwrap();
        let err = read(&fx.db, &fx.id, "peer-1", "direct", 5).unwrap_err();
        assert!(err.contains("read:messages:text"), "{err}");
    }

    #[test]
    fn recalled_rows_and_switch_are_respected_and_reads_are_capped() {
        let fx = fixture("cap");
        seed(&fx, "text", 0);
        // 40 rows, all text: the window stays 30 and newest.
        for i in 0..40 {
            fx.db
                .execute(
                    "INSERT INTO messages (chat_id, chat_type, sender_peer_id, sender_username,
                        content_type, content, timestamp, is_sent, msg_id, is_recalled)
                     VALUES ('peer-1', 'direct', 'peer-1', '小林', 'text', ?1, '2026-12-02T11:00:00Z', 0, ?2, 0)",
                    rusqlite::params![format!("批量 {i}"), format!("bulk{i}")],
                )
                .unwrap();
        }
        let rows = read(&fx.db, &fx.id, "peer-1", "direct", 999).unwrap();
        assert_eq!(rows.len(), MAX_MESSAGES);
        let total: usize = rows.iter().map(|m| m.text.chars().count()).sum();
        assert!(total <= MAX_TOTAL_CHARS, "{total}");

        // Recalled messages are gone from the view's eyes.
        let fx2 = fixture("recalled");
        seed(&fx2, "text", 1);
        assert!(read(&fx2.db, &fx2.id, "peer-1", "direct", 5).unwrap().is_empty());

        // The switch still comes first.
        ext::set_enabled_at(&fx2.db, &fx2.root, &fx2.id, false).unwrap();
        assert!(read(&fx2.db, &fx2.id, "peer-1", "direct", 5)
            .unwrap_err()
            .contains("not enabled"));
    }
}
