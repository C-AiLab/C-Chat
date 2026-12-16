//! Card 22: the `clipboard:write` door.
//!
//! The clipboard is the one place where "the host wrote something" is instantly
//! readable by **every other program on the machine** — including ones with no
//! relationship to C-Chat. That is a different kind of risk from `notify`: a
//! notice is read and gone, clipboard text sits there until somebody pastes it,
//! and the classic attack is a silent swap (copy a wallet address, paste a
//! different one).
//!
//! So this door has five locks, and the last two are what make it acceptable:
//!
//!   1. **A permission, L3, default `ask`.** Not a default allow, and not L2
//!      either: L2 is "the one file you picked", while the clipboard is *whatever
//!      the user happens to have copied* — a whole category of their stuff, and
//!      every other program can read what lands there.
//!   2. **The user is told, in the app, every time.** A successful write raises a
//!      toast naming the package and the length. No silent swaps.
//!   3. **Small and slow.** 8000 characters, 1 s apart, 10 per minute.
//!   4. **It takes itself back.** After 60 s the host re-checks the clipboard and,
//!      only if it still holds exactly what the package wrote, puts back what
//!      was there before. A newer write by anyone (the package, another app, the
//!      user) cancels the restore: the clipboard is not ours to keep.
//!   5. **The ledger records the length, not the text.**
//!
//! Deliberately absent: reading the clipboard (`clipboard:read` is L4 and stays
//! shut), images, and any "append" mode.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use crate::db::Database;
use crate::ext;

/// A paste, not a document. Longer than this is a file transfer, not a copy.
pub const MAX_TEXT_CHARS: usize = 8000;
/// Back-to-back writes are a hijack, not a convenience.
pub const MIN_GAP: Duration = Duration::from_secs(1);
/// Ceiling per extension per minute.
pub const MAX_PER_MINUTE: usize = 10;
/// How long a package's text may stay on the clipboard before the host takes
/// it back. Long enough to paste, short enough that forgetting is harmless.
pub const HOLD: Duration = Duration::from_secs(60);
/// Card 30: reading is a one-shot. The user presses a button, the ticket lives
/// this long, and one read spends it. A standing read permission would mean
/// every future copy is readable; this means exactly one.
pub const READ_TICKET: Duration = Duration::from_secs(60);

/// The platform clipboard, behind a trait so the rules are testable without a
/// desktop session (and without touching the real clipboard of the machine
/// running the tests).
pub trait Board {
    fn get(&mut self) -> Option<String>;
    fn set(&mut self, text: &str) -> Result<(), String>;
    fn clear(&mut self) -> Result<(), String>;
}

/// Production clipboard. `arboard` picks the right backend per platform.
pub struct System;

#[cfg(not(any(target_os = "ios", target_os = "android")))]
impl Board for System {
    fn get(&mut self) -> Option<String> {
        // 剪贴板是全局独占资源：别的程序正拿着它的那几十毫秒里，第一次读就会
        // 失败。占用值得再等一等；里面确实不是文字，就别装作在读。
        for attempt in 0..3 {
            match arboard::Clipboard::new() {
                Ok(mut c) => match c.get_text() {
                    Ok(text) => return Some(text),
                    Err(arboard::Error::ClipboardOccupied) => {}
                    Err(_) => return None,
                },
                Err(arboard::Error::ClipboardOccupied) => {}
                Err(_) => return None,
            }
            if attempt < 2 {
                std::thread::sleep(Duration::from_millis(30));
            }
        }
        None
    }
    fn set(&mut self, text: &str) -> Result<(), String> {
        let mut c = arboard::Clipboard::new()
            .map_err(|e| format!("the system clipboard is unavailable: {e}"))?;
        c.set_text(text.to_string())
            .map_err(|e| format!("the system refused the write: {e}"))
    }
    fn clear(&mut self) -> Result<(), String> {
        let mut c = arboard::Clipboard::new()
            .map_err(|e| format!("the system clipboard is unavailable: {e}"))?;
        c.clear().map_err(|e| format!("the system refused the clear: {e}"))
    }
}

/// Mobile clipboard. iOS/Android have no `arboard` backend; the system
/// pasteboard is reached through Tauri's clipboard-manager plugin, whose
/// handle we keep in the same global slot the ask window uses.
#[cfg(any(target_os = "ios", target_os = "android"))]
impl Board for System {
    fn get(&mut self) -> Option<String> {
        let app = crate::ext::host_handle()?;
        use tauri_plugin_clipboard_manager::ClipboardExt;
        app.clipboard().read_text().ok()
    }
    fn set(&mut self, text: &str) -> Result<(), String> {
        let app = crate::ext::host_handle()
            .ok_or_else(|| "the system clipboard is unavailable".to_string())?;
        use tauri_plugin_clipboard_manager::ClipboardExt;
        app.clipboard()
            .write_text(text.to_string())
            .map_err(|e| format!("the system refused the write: {e}"))
    }
    fn clear(&mut self) -> Result<(), String> {
        let app = crate::ext::host_handle()
            .ok_or_else(|| "the system clipboard is unavailable".to_string())?;
        use tauri_plugin_clipboard_manager::ClipboardExt;
        app.clipboard()
            .write_text(String::new())
            .map_err(|e| format!("the system refused the clear: {e}"))
    }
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

fn take_slot(ext_id: &str, now: Instant) -> Result<(), String> {
    let mut map = buckets();
    let b = map.entry(ext_id.to_string()).or_insert_with(|| Bucket {
        last: now - MIN_GAP,
        recent: Vec::new(),
    });
    if now.duration_since(b.last) < MIN_GAP {
        return Err(format!("too soon: wait {}s between writes", MIN_GAP.as_secs()));
    }
    b.recent
        .retain(|t| now.duration_since(*t) < Duration::from_secs(60));
    if b.recent.len() >= MAX_PER_MINUTE {
        return Err(format!("rate limit: {MAX_PER_MINUTE} writes per minute"));
    }
    b.last = now;
    b.recent.push(now);
    Ok(())
}

// ---- reads (card 30) -------------------------------------------------------

fn tickets() -> MutexGuard<'static, HashMap<String, Instant>> {
    static T: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// The user said yes, once. Returns how many seconds the ticket is good for.
pub fn mint_read(ext_id: &str) -> u64 {
    let until = Instant::now() + READ_TICKET;
    tickets().insert(ext_id.to_string(), until);
    READ_TICKET.as_secs()
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReadOut {
    pub text: String,
    pub chars: usize,
    pub truncated: bool,
}

/// Read the clipboard once, against a ticket the user minted.
///
/// Nothing here is silent: the ledger gets the character count, the view gets
/// the text, and a package with the permission but no ticket gets a plain
/// refusal it can explain to the user ("ask the user to allow one read").
pub fn read(
    db: &Database,
    ext_id: &str,
    board: &mut dyn Board,
    now: Instant,
) -> Result<ReadOut, String> {
    if ext::state_of(db, ext_id).as_deref() != Some("enabled") {
        return Err(format!("extension `{ext_id}` is not enabled"));
    }
    ext::guard(
        db,
        ext_id,
        "clipboard:read",
        "读一次剪贴板里的内容（这个包能看到你现在复制的东西）",
    )?;
    let live = {
        let mut map = tickets();
        match map.get(ext_id) {
            Some(until) if *until > now => {
                map.remove(ext_id); // one read per ticket, spent before we look
                true
            }
            _ => {
                map.remove(ext_id);
                false
            }
        }
    };
    if !live {
        return Err("the user has not allowed a clipboard read just now".into());
    }

    let text = board
        .get()
        .ok_or_else(|| "the clipboard is empty or holds something that is not text".to_string())?;
    let chars = text.chars().count();
    let truncated = chars > MAX_TEXT_CHARS;
    let text: String = text.chars().take(MAX_TEXT_CHARS).collect();
    let out = ReadOut {
        text,
        chars: chars.min(MAX_TEXT_CHARS),
        truncated,
    };

    let _ = db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
        rusqlite::params![ext_id, "clipboard:read", format!("{} chars", out.chars)],
    );
    Ok(out)
}

pub fn forget(ext_id: &str) {
    tickets().remove(ext_id);
    buckets().remove(ext_id);
}

pub fn forget_all() {
    buckets().clear();
}

/// Trim, drop control characters (a `\u{1b}` in a pasted shell line runs), cap
/// in characters. Newlines survive: pasting a small block is legitimate.
pub fn clean_text(text: &str) -> Result<String, String> {
    let cleaned: String = text
        .chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return Err("clipboard text is empty".into());
    }
    let len = trimmed.chars().count();
    if len > MAX_TEXT_CHARS {
        return Err(format!("too long: {len} characters, limit is {MAX_TEXT_CHARS}"));
    }
    Ok(trimmed.to_string())
}

fn check_service(db: &Database, ext_id: &str) -> Result<(), String> {
    if ext::state_of(db, ext_id).as_deref() != Some("enabled") {
        return Err(format!("extension `{ext_id}` is not enabled"));
    }
    Ok(())
}

/// What a successful write left behind, so the caller can undo it later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    pub text: String,
    /// What was on the clipboard before, so "take it back" means *restore*, not
    /// "wipe whatever the user had".
    pub previous: Option<String>,
    /// Bumped on every write; the restore task acts only on the newest one.
    pub generation: u64,
}

static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 宿主自己界面上的"复制"。和插件那条路分开：没有包、没有权限、没有 60 秒
/// 收回 —— 用户按复制，就是复制。
///
/// 存在的理由是"静默失败"：WebView 的 `navigator.clipboard` 在窗口失焦、或
/// WebView2 拒绝时会直接 reject，前端一吞，剪贴板里还是上一次的东西，用户
/// 到下一步粘出旧内容还以为是自己的问题。走这里至少有一个明确的成败。
pub fn write_host(board: &mut dyn Board, text: &str) -> Result<usize, String> {
    if text.is_empty() {
        return Err("nothing to copy".into());
    }
    board.set(text)?;
    Ok(text.chars().count())
}

/// 宿主界面上的"粘贴"读哪一份文字。
///
/// 和插件那条 read 的区别只有一个：没有票据。用户是亲手按下 Ctrl+V 的，
/// 这一次读取就是他自己的动作，不需要再问一遍。
pub fn read_host(board: &mut dyn Board) -> Result<String, String> {
    board
        .get()
        .ok_or_else(|| "the clipboard holds no text right now".to_string())
}

/// True when the clipboard still holds exactly what the package put there.
/// Anything else — a newer write, another app, a manual copy — means hands off.
pub fn should_take_back(current: Option<&str>, written: &str) -> bool {
    matches!(current, Some(c) if c == written)
}

/// Gate, clean, budget, write, audit. Returns the plan the restore task needs.
pub fn write(
    db: &Database,
    ext_id: &str,
    board: &mut dyn Board,
    text: &str,
) -> Result<Placed, String> {
    check_service(db, ext_id)?;
    // The manifest is only read for the ledger's sake; a faulted package would
    // have failed the state check above.
    let _ = ext::stored_manifest(db, ext_id)?;
    let body = clean_text(text)?;
    // Asked here, not earlier: the question is worth answering when the user can
    // see what this call would put on the clipboard.
    ext::guard(
        db,
        ext_id,
        "clipboard:write",
        &format!("把 {} 个字符放进剪贴板", body.chars().count()),
    )?;
    take_slot(ext_id, Instant::now())?;

    let previous = board.get();
    board.set(&body)?;

    let generation = GENERATION.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;

    let _ = db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            ext_id,
            "clipboard:write",
            format!(
                "{} chars, taken back in {}s unless changed",
                body.chars().count(),
                HOLD.as_secs()
            )
        ],
    );

    Ok(Placed { text: body, previous, generation })
}

/// Take the text back after [`HOLD`], if it is still ours.
///
/// Runs on its own thread with its own clipboard handle: the write path must not
/// keep a platform handle alive for a minute, and a restore that cannot reach
/// the clipboard is simply skipped.
pub fn schedule_take_back(placed: Placed) {
    std::thread::spawn(move || {
        std::thread::sleep(HOLD);
        if GENERATION.load(std::sync::atomic::Ordering::SeqCst) != placed.generation {
            return; // somebody wrote after us; the clipboard is theirs now
        }
        let mut board = System;
        if !should_take_back(board.get().as_deref(), &placed.text) {
            return; // the user copied something else in the meantime
        }
        let _ = match &placed.previous {
            Some(prev) if !prev.is_empty() => board.set(prev),
            _ => board.clear(),
        };
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clipboard that lives in memory: no desktop, no side effects.
    #[derive(Default)]
    struct Fake {
        content: Option<String>,
        fail: bool,
    }

    impl Board for Fake {
        fn get(&mut self) -> Option<String> {
            self.content.clone()
        }
        fn set(&mut self, text: &str) -> Result<(), String> {
            if self.fail {
                return Err("the system refused the write".into());
            }
            self.content = Some(text.to_string());
            Ok(())
        }
        fn clear(&mut self) -> Result<(), String> {
            self.content = None;
            Ok(())
        }
    }

    #[test]
    fn text_is_trimmed_and_stripped_of_escape_sequences() {
        assert_eq!(clean_text("  hello\n").unwrap(), "hello");
        // A pasted shell line must not carry the escape byte that runs it.
        assert_eq!(clean_text("a\u{1b}b").unwrap(), "ab");
        // A block of lines is legitimate copy material and survives.
        assert_eq!(clean_text("one\ntwo").unwrap(), "one\ntwo");
        assert!(clean_text("  \n\t ").is_err());
        let long: String = "字".repeat(MAX_TEXT_CHARS + 1);
        assert!(clean_text(&long).unwrap_err().starts_with("too long"));
    }

    #[test]
    fn the_host_says_how_long_to_wait() {
        let id = "cc.clip.test";
        forget(id);
        let t0 = Instant::now();
        assert!(take_slot(id, t0).is_ok());
        let err = take_slot(id, t0 + Duration::from_millis(300)).unwrap_err();
        assert!(err.starts_with("too soon"), "{err}");
        assert!(take_slot(id, t0 + MIN_GAP).is_ok());
        forget(id);
    }

    #[test]
    fn the_minute_ceiling_stops_a_hijack() {
        let id = "cc.clip.burst";
        forget(id);
        let t0 = Instant::now();
        for i in 0..MAX_PER_MINUTE {
            take_slot(id, t0 + MIN_GAP * i as u32).unwrap();
        }
        let err = take_slot(id, t0 + MIN_GAP * MAX_PER_MINUTE as u32).unwrap_err();
        assert!(err.starts_with("rate limit"), "{err}");
        forget(id);
    }

    #[test]
    fn a_restore_only_happens_while_the_text_is_still_ours() {
        assert!(should_take_back(Some("abc"), "abc"));
        // The user copied something else: hands off.
        assert!(!should_take_back(Some("xyz"), "abc"));
        // Cleared by somebody: nothing to take back.
        assert!(!should_take_back(None, "abc"));
    }

    struct Fx {
        root: std::path::PathBuf,
        db: Database,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn fixture(tag: &str) -> Fx {
        let root = std::env::temp_dir().join(format!(
            "cchat-clip-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("ext")).unwrap();
        let db = Database::new(&root.join("data.db")).unwrap();
        let dir = root.join("ext").join("cc.clip.probe");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            r#"{"manifest_version":2,"id":"cc.clip.probe","name":"Clipper","version":"1.0.0",
                "views":[{"id":"panel","title":"P","container":"sidebar","entry":"panel.html"}],
                "permissions":["clipboard:write","clipboard:read"]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("panel.html"), "<html></html>").unwrap();
        Fx { root: root.join("ext"), db }
    }

    #[test]
    fn the_door_is_shut_without_the_switch_and_the_grant() {
        let fx = fixture("gates");
        ext::scan_at(&fx.db, &fx.root);
        let mut board = Fake::default();

        // Switched off: nothing is written, whatever the grant would say.
        ext::set_permission(&fx.db, "cc.clip.probe", "clipboard:read", "deny").unwrap();
        let err = write(&fx.db, "cc.clip.probe", &mut board, "hi").unwrap_err();
        assert!(err.contains("not enabled"), "{err}");
        assert_eq!(board.get(), None);

        // On, but answered "no": enabling needs every permission answered, and
        // `deny` is an answer. The door stays shut.
        ext::set_permission(&fx.db, "cc.clip.probe", "clipboard:write", "deny").unwrap();
        ext::set_enabled_at(&fx.db, &fx.root, "cc.clip.probe", true).unwrap();
        let err = write(&fx.db, "cc.clip.probe", &mut board, "hi").unwrap_err();
        assert!(err.contains("is denied"), "{err}");
        assert_eq!(board.get(), None, "a refused write must not touch the clipboard");

        // Allowed: the text lands, the previous value is remembered, and the
        // ledger keeps the length rather than the text.
        ext::set_permission(&fx.db, "cc.clip.probe", "clipboard:write", "allow").unwrap();
        let placed = write(&fx.db, "cc.clip.probe", &mut board, "  42 Bitcoin  ").unwrap();
        assert_eq!(board.get().as_deref(), Some("42 Bitcoin"));
        assert_eq!(placed.previous, None);
        let detail: String = fx
            .db
            .query_row(
                "SELECT detail FROM plugin_audit WHERE plugin_id = 'cc.clip.probe' AND action = 'clipboard:write'",
                rusqlite::params![],
                |r| r.get(0),
            )
            .unwrap();
        assert!(detail.starts_with("10 chars"), "{detail}");
        assert!(!detail.contains("Bitcoin"), "the ledger must not quote: {detail}");
    }

    #[test]
    fn a_read_needs_a_ticket_the_user_minted_and_spends_it() {
        let fx = fixture("read");
        ext::scan_at(&fx.db, &fx.root);
        ext::set_permission(&fx.db, "cc.clip.probe", "clipboard:write", "deny").unwrap();
        ext::set_permission(&fx.db, "cc.clip.probe", "clipboard:read", "deny").unwrap();
        ext::set_enabled_at(&fx.db, &fx.root, "cc.clip.probe", true).unwrap();
        let mut board = Fake {
            content: Some("密码是 hunter2".into()),
            fail: false,
        };
        let now = Instant::now();

        // Permission answered "no": no ticket in the world opens it.
        assert!(read(&fx.db, "cc.clip.probe", &mut board, now)
            .unwrap_err()
            .contains("is denied"));

        // Allowed, but no ticket: nothing is read, and nothing is spent.
        ext::set_permission(&fx.db, "cc.clip.probe", "clipboard:read", "allow").unwrap();
        assert!(read(&fx.db, "cc.clip.probe", &mut board, now)
            .unwrap_err()
            .contains("has not allowed a clipboard read"));

        // A ticket is one read. The second call has to ask the user again.
        mint_read("cc.clip.probe");
        let out = read(&fx.db, "cc.clip.probe", &mut board, now).unwrap();
        assert_eq!(out.text, "密码是 hunter2");
        assert!(!out.truncated);
        assert!(read(&fx.db, "cc.clip.probe", &mut board, now)
            .unwrap_err()
            .contains("has not allowed a clipboard read"));

        // An old ticket is not a ticket.
        mint_read("cc.clip.probe");
        let later = now + READ_TICKET + Duration::from_secs(1);
        assert!(read(&fx.db, "cc.clip.probe", &mut board, later)
            .unwrap_err()
            .contains("has not allowed a clipboard read"));

        // Long text is cut, and the ledger keeps the count, never the text.
        mint_read("cc.clip.probe");
        board.content = Some("字".repeat(MAX_TEXT_CHARS + 5));
        let out = read(&fx.db, "cc.clip.probe", &mut board, Instant::now()).unwrap();
        assert!(out.truncated);
        assert_eq!(out.chars, MAX_TEXT_CHARS);
        assert_eq!(out.text.chars().count(), MAX_TEXT_CHARS);
        let detail: String = fx
            .db
            .query_row(
                "SELECT detail FROM plugin_audit WHERE plugin_id = 'cc.clip.probe'
                   AND action = 'clipboard:read' ORDER BY id DESC LIMIT 1",
                rusqlite::params![],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(detail, format!("{MAX_TEXT_CHARS} chars"));
    }

    #[test]
    fn a_write_remembers_what_it_replaced() {
        // The pieces `write()` composes, exercised without a database: the
        // previous value is captured before the new text lands.
        let mut board = Fake::default();
        board.set("what the user had").unwrap();
        let previous = board.get();
        board.set("from the package").unwrap();
        assert_eq!(previous.as_deref(), Some("what the user had"));
        assert!(should_take_back(board.get().as_deref(), "from the package"));
        // Restoring means putting the old value back, not wiping the clipboard.
        board.set(previous.unwrap().as_str()).unwrap();
        assert_eq!(board.get().as_deref(), Some("what the user had"));
    }
}
