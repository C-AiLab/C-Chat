//! Developer tools behind the extension platform (card 13).
//!
//! Two things a modding ecosystem lives or dies on, neither of which existed
//! before this card:
//!
//!   * **The view's own log, visible.** A view runs on an opaque origin with
//!     no devtools reachable from the app; `console.log` went nowhere. It can
//!     now say `parent.postMessage({type:'cc:log', level:'warn', text:'…'})`
//!     and the line lands in a bounded, per-extension ring buffer that the
//!     settings page can show, plus the app log.
//!   * **Save → see.** Editing a file behind a running view used to mean
//!     quitting the app. [`signature`] fingerprints the package folder; the
//!     frame polls it and offers a reload when it changes.
//!
//! Everything here is in-memory and per-process: logs are a debugging aid,
//! not a database. Restarting the app empties them, and that is fine.

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

/// How many lines one extension may keep. Small on purpose: this is the last
/// 120 lines of "what did my view just do", not an archive.
pub const MAX_LINES: usize = 120;
/// One line is one sentence. Long blobs belong in the log file, not here.
pub const MAX_TEXT: usize = 500;
/// Lines accepted per [`WINDOW`] per extension, before the buffer says
/// "…(throttled)" instead of eating the app's time.
pub const BURST: usize = 200;
pub const WINDOW: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Serialize)]
pub struct LogLine {
    /// Epoch milliseconds, UTC. The UI formats it locally.
    pub at: i64,
    /// `debug` | `info` | `warn` | `error`.
    pub level: String,
    pub text: String,
}

#[derive(Default)]
struct Store {
    lines: HashMap<String, VecDeque<LogLine>>,
    /// Timestamps (epoch ms) of recently accepted lines, for the throttle.
    stamps: HashMap<String, VecDeque<i64>>,
    /// Lines dropped since the last "throttled" notice was written.
    dropped: HashMap<String, u64>,
}

fn store() -> &'static Mutex<Store> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(Store::default()))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `info` is the fallback: an unknown level is still a line worth keeping.
pub fn normalise_level(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "debug" => "debug",
        "warn" | "warning" => "warn",
        "error" | "err" => "error",
        _ => "info",
    }
}

/// Trim to [`MAX_TEXT`] characters (not bytes — a CJK log line is not a blob)
/// and flatten newlines, so one entry stays one entry.
pub fn clean_text(raw: &str) -> String {
    let flat = raw.replace('\r', " ").replace('\n', " ");
    let flat = flat.trim();
    let mut out: String = flat.chars().take(MAX_TEXT).collect();
    if flat.chars().count() > MAX_TEXT {
        out.push('…');
    }
    out
}

/// Would this line be accepted now? Pure so the throttle is testable without
/// sleeping: `stamps` is pruned in place.
fn accept(stamps: &mut VecDeque<i64>, now: i64, window_ms: i64, burst: usize) -> bool {
    while let Some(&t) = stamps.front() {
        if now - t > window_ms {
            stamps.pop_front();
        } else {
            break;
        }
    }
    if stamps.len() >= burst {
        return false;
    }
    stamps.push_back(now);
    true
}

/// Record one line for `id`. Never fails from the view's point of view: a
/// refused line (throttled) costs nothing and cannot poison the app.
pub fn record(id: &str, level: &str, text: &str) {
    if id.is_empty() {
        return;
    }
    let level = normalise_level(level);
    let text = clean_text(text);
    if text.is_empty() {
        return;
    }
    let now = now_ms();
    let Ok(mut s) = store().lock() else { return };

    let window_ms = WINDOW.as_millis() as i64;
    let stamps = s.stamps.entry(id.to_string()).or_default();
    if !accept(stamps, now, window_ms, BURST) {
        let n = s.dropped.entry(id.to_string()).or_insert(0);
        *n += 1;
        // Say it once, in-band, rather than silently losing lines forever.
        if *n >= 50 {
            let note = format!("（限频：又丢弃了 {n} 条日志，等这一分钟过去）");
            *n = 0;
            push(&mut s, id, "warn", note, now);
        }
        return;
    }
    push(&mut s, id, level, text, now);
}

fn push(s: &mut Store, id: &str, level: &str, text: String, at: i64) {
    let buf = s.lines.entry(id.to_string()).or_default();
    if buf.len() >= MAX_LINES {
        buf.pop_front();
    }
    buf.push_back(LogLine {
        at,
        level: level.to_string(),
        text,
    });
}

/// The last (up to [`MAX_LINES`]) lines of one extension, oldest first.
pub fn read(id: &str) -> Vec<LogLine> {
    let Ok(s) = store().lock() else {
        return Vec::new();
    };
    s.lines.get(id).map(|b| b.iter().cloned().collect()).unwrap_or_default()
}

/// Drop an extension's lines (the settings page "clear" button).
pub fn clear(id: &str) {
    if let Ok(mut s) = store().lock() {
        s.lines.remove(id);
        s.stamps.remove(id);
        s.dropped.remove(id);
    }
}

/// Called when a package is uninstalled: no reason to keep its last words.
/// (There is no uninstall command yet; `ext_logs_clear` is the manual version.)
#[allow(dead_code)]
pub fn forget(id: &str) {
    clear(id);
}

// ---------------------------------------------------------------------------
// Save → see: a fingerprint of the package folder
// ---------------------------------------------------------------------------

/// Directories never worth walking: hidden folders (`.git`) and vendored
/// trees that change wholesale (a view that ships `node_modules` gets one
/// reload, not ten thousand).
const SKIP_DIRS: &[&str] = &["node_modules", "target", "dist"];

/// A cheap, order-independent-ish fingerprint of everything in `dir`:
/// name + size + mtime, folded into one hash. Two edits with the same size
/// and the same nanosecond would collide; that is not a real scenario.
pub fn signature(dir: &Path) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    walk(dir, dir, 0, &mut h);
    format!("{:016x}", h.finish())
}

fn walk(base: &Path, dir: &Path, depth: u8, h: &mut impl Hasher) {
    if depth > 6 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        let path = e.path();
        // Relative path keeps two same-named files in different folders apart.
        let rel = path.strip_prefix(base).unwrap_or(&path).display().to_string();
        rel.hash(h);
        match e.metadata() {
            Ok(md) if md.is_dir() => walk(base, &path, depth + 1, h),
            Ok(md) => {
                md.len().hash(h);
                if let Ok(t) = md.modified() {
                    if let Ok(d) = t.duration_since(UNIX_EPOCH) {
                        d.as_nanos().hash(h);
                    }
                }
            }
            Err(_) => 0u8.hash(h),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique(id: &str) -> String {
        format!("cc.test.{id}.{}", now_ms())
    }

    #[test]
    fn lines_are_bounded_and_oldest_falls_off() {
        let id = unique("ring");
        for i in 0..(MAX_LINES + 40) {
            record(&id, "info", &format!("line {i}"));
        }
        let got = read(&id);
        assert_eq!(got.len(), MAX_LINES, "the ring is exactly MAX_LINES");
        assert!(got.last().unwrap().text.ends_with(&format!("line {}", MAX_LINES + 39)));
        clear(&id);
    }

    #[test]
    fn text_is_flattened_and_truncated() {
        let id = unique("text");
        record(&id, "info", &"a\nb".repeat(400));
        let got = read(&id);
        assert_eq!(got.len(), 1);
        assert!(!got[0].text.contains('\n'), "newlines are flattened");
        assert!(got[0].text.chars().count() <= MAX_TEXT + 1, "one ellipsis is added");
        assert!(got[0].text.ends_with('…'));
        clear(&id);
    }

    #[test]
    fn unknown_levels_fall_back_to_info() {
        let id = unique("level");
        record(&id, "VERBOSE", "hello");
        assert_eq!(read(&id)[0].level, "info");
        record(&id, "warning", "careful");
        assert_eq!(read(&id)[1].level, "warn");
        clear(&id);
    }

    #[test]
    fn the_throttle_is_a_sliding_window() {
        let mut stamps = VecDeque::new();
        let mut accepted = 0;
        for i in 0..(BURST + 10) {
            if accept(&mut stamps, 1_000, 60_000, BURST) {
                accepted += 1;
            }
            let _ = i;
        }
        assert_eq!(accepted, BURST, "the burst is exactly BURST lines");
        // One window later the same burst is allowed again.
        assert!(accept(&mut stamps, 61_001, 60_000, BURST));
    }

    #[test]
    fn throttled_lines_do_not_grow_the_buffer() {
        let id = unique("burst");
        for _ in 0..(BURST + 30) {
            record(&id, "info", "spam");
        }
        // 120-line ring, 200-line burst: the ring is full of accepted lines,
        // not of throttled ones.
        assert_eq!(read(&id).len(), BURST.min(MAX_LINES));
        clear(&id);
    }

    #[test]
    fn empty_lines_and_empty_ids_are_ignored() {
        record("", "info", "no id");
        assert!(read("").is_empty());
        let id = unique("empty");
        record(&id, "info", "   \n  ");
        assert!(read(&id).is_empty());
    }

    #[test]
    fn signature_moves_when_a_file_changes() {
        let dir = std::env::temp_dir().join(format!("cc-sig-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), "<html></html>").unwrap();
        let a = signature(&dir);
        // Same content, rewritten: mtime moves, signature moves.
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(dir.join("index.html"), "<html></html>").unwrap();
        let b = signature(&dir);
        assert_ne!(a, b, "a rewrite is a change");

        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(dir.join("app.js"), "console.log(1)").unwrap();
        let c = signature(&dir);
        assert_ne!(b, c, "a new file is a change");

        // Read-only noise: touching nothing produces the same fingerprint.
        assert_eq!(c, signature(&dir));

        // Vendored trees are skipped, so `npm install` does not trigger the
        // reload chip for every file it wrote.
        let vendored = dir.join("node_modules");
        std::fs::create_dir_all(&vendored).unwrap();
        std::fs::write(vendored.join("dep.js"), "x").unwrap();
        assert_eq!(c, signature(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
