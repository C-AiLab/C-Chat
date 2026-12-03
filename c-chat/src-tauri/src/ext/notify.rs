//! Card 21: the `notify` door — a view may raise one desktop notice.
//!
//! The first door that reaches *outside* the app window without carrying data
//! with it. What makes it L1 rather than L2: a notice has no payload channel —
//! the user reads it and it is gone. Nothing is written to disk, nothing is
//! read back, and no other program can query it.
//!
//! The locks:
//!
//!   1. **A permission and a switch.** `notify` is declarable, defaults to
//!      `allow` on its own rung, and still needs the package enabled. Both are
//!      re-checked here, never trusted from the frame.
//!   2. **The title is the host's.** A view supplies only text. The title is the
//!      package's name, so a notice can never be dressed up as a message from a
//!      person, from C-Chat itself, or from another package.
//!   3. **One notice cannot become a feed.** 3 s apart, 5 per minute, 200
//!      characters. A plugin with something long to say has a view to say it in.
//!   4. **The ledger counts, it does not quote.** The audit row records length,
//!      never the text: what a person is told in a notification is not
//!      something the host should keep a copy of.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use tauri::Runtime;

use crate::db::Database;
use crate::ext;

/// A notice is a headline, not a paragraph.
pub const MAX_TEXT_CHARS: usize = 200;
/// Back-to-back notices are a feed; the host does not host feeds.
pub const MIN_GAP: Duration = Duration::from_secs(3);
/// Ceiling per extension per minute, independent of the gap.
pub const MAX_PER_MINUTE: usize = 5;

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

/// Rate limit check. The reason is human-readable because the view shows it.
fn take_slot(ext_id: &str, now: Instant) -> Result<(), String> {
    let mut map = buckets();
    let b = map.entry(ext_id.to_string()).or_insert_with(|| Bucket {
        last: now - MIN_GAP,
        recent: Vec::new(),
    });
    if now.duration_since(b.last) < MIN_GAP {
        return Err(format!("too soon: wait {}s between notices", MIN_GAP.as_secs()));
    }
    b.recent
        .retain(|t| now.duration_since(*t) < Duration::from_secs(60));
    if b.recent.len() >= MAX_PER_MINUTE {
        return Err(format!("rate limit: {MAX_PER_MINUTE} notices per minute"));
    }
    b.last = now;
    b.recent.push(now);
    Ok(())
}

/// Forget a package's counters (disable / uninstall).
pub fn forget(ext_id: &str) {
    buckets().remove(ext_id);
}

/// Forget every package's counters (account switch / profile teardown).
pub fn forget_all() {
    buckets().clear();
}

/// Trim, reject empty, flatten newlines, drop control characters, cap in
/// characters (a Chinese notice is not half a notice).
pub fn clean_text(text: &str) -> Result<String, String> {
    let flat: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect();
    let trimmed = flat.trim();
    if trimmed.is_empty() {
        return Err("notice text is empty".into());
    }
    let len = trimmed.chars().count();
    if len > MAX_TEXT_CHARS {
        return Err(format!("too long: {len} characters, limit is {MAX_TEXT_CHARS}"));
    }
    Ok(trimmed.to_string())
}

/// A ready-to-show notice. Separate from sending it so the rules above are
/// testable without a desktop session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// Always the package's own name — never anything the view chose.
    pub title: String,
    pub body: String,
}

pub fn prepare(name: &str, text: &str) -> Result<Prepared, String> {
    Ok(Prepared { title: name.to_string(), body: clean_text(text)? })
}

fn check_service(db: &Database, ext_id: &str) -> Result<(), String> {
    if ext::state_of(db, ext_id).as_deref() != Some("enabled") {
        return Err(format!("extension `{ext_id}` is not enabled"));
    }
    Ok(())
}

/// Raise one notice. Called by a view through the bridge, never by the wasm
/// guest, and never with a title the caller picked.
pub fn send<R: Runtime>(
    app: &tauri::AppHandle<R>,
    db: &Database,
    ext_id: &str,
    text: &str,
) -> Result<(), String> {
    check_service(db, ext_id)?;
    let manifest = ext::stored_manifest(db, ext_id)?;
    let notice = prepare(&manifest.name, text)?;
    take_slot(ext_id, Instant::now())?;
    ext::guard(
        db,
        ext_id,
        "notify",
        &format!("弹一条系统通知：「{}」", notice.body.chars().take(40).collect::<String>()),
    )?;

    use tauri_plugin_notification::NotificationExt;
    app.notification()
        .builder()
        .title(&notice.title)
        .body(&notice.body)
        .show()
        .map_err(|e| format!("the system refused the notice: {e}"))?;

    // Length, not content. The ledger answers "how often", not "what did it say".
    let _ = db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            ext_id,
            "notify",
            format!("{} chars shown as `{}`", notice.body.chars().count(), notice.title)
        ],
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_flattened_capped_and_stripped() {
        assert_eq!(clean_text("  hi there\n").unwrap(), "hi there");
        // A newline cannot become a second paragraph nobody censored.
        assert_eq!(clean_text("a\nb").unwrap(), "a b");
        assert!(clean_text(" \r\n\t ").is_err());
        assert_eq!(clean_text("a\u{0}b\u{7}c").unwrap(), "abc");
        let long: String = "字".repeat(MAX_TEXT_CHARS + 1);
        assert!(clean_text(&long).unwrap_err().starts_with("too long"));
        let edge: String = "字".repeat(MAX_TEXT_CHARS);
        assert_eq!(clean_text(&edge).unwrap().chars().count(), MAX_TEXT_CHARS);
    }

    #[test]
    fn the_title_belongs_to_the_host() {
        let n = prepare("Notes", "backup done").unwrap();
        assert_eq!(n.title, "Notes");
        assert_eq!(n.body, "backup done");
    }

    #[test]
    fn the_host_says_how_long_to_wait() {
        let id = "cc.notify.test";
        forget(id);
        let t0 = Instant::now();
        assert!(take_slot(id, t0).is_ok());
        let early = take_slot(id, t0 + Duration::from_millis(500)).unwrap_err();
        assert!(early.starts_with("too soon"), "{early}");
        assert!(take_slot(id, t0 + MIN_GAP).is_ok());
        forget(id);
    }

    #[test]
    fn the_minute_ceiling_stops_a_noisy_extension() {
        let id = "cc.notify.burst";
        forget(id);
        let t0 = Instant::now();
        for i in 0..MAX_PER_MINUTE {
            take_slot(id, t0 + MIN_GAP * i as u32).unwrap();
        }
        let err = take_slot(id, t0 + MIN_GAP * MAX_PER_MINUTE as u32).unwrap_err();
        assert!(err.starts_with("rate limit"), "{err}");
        let later = t0 + MIN_GAP * MAX_PER_MINUTE as u32 + Duration::from_secs(60);
        assert!(take_slot(id, later).is_ok());
        forget(id);
    }
}
