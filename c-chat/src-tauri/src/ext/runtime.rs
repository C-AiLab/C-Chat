//! Extension runtime (card 4): lifecycle, event delivery, quota, commands.
//!
//! The sandbox (card 3) knows how to run a module; this file decides *who* runs
//! and *how often*.
//!
//! Rules:
//!
//!   * **An instance is a program, not a process.** One `Sandbox` per extension
//!     folder, created on first use, reused afterwards so a guest can keep its
//!     own in-memory state (that is the only state it has). Changing the wasm
//!     file on disk invalidates it — the mtime+size stamp is the whole cache
//!     key, so dropping in a new build Just Works.
//!   * **Disabled means silent.** A disabled extension receives no events and
//!     runs no commands. There is no "enabled but paused" state.
//!   * **Quota is a wall, not a warning.** [`EVENTS_PER_MINUTE`] events per
//!     extension per rolling minute; the excess is dropped, the host stays up.
//!   * **Permissions gate payloads.** `message:new` is only delvable when
//!     `read:messages` is granted — the manifest declares it and the user
//!     allowed it, otherwise the event never leaves the host.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;

use crate::db::Database;
use crate::ext::manifest::{
    permission_for_event, CommandDecl, Manifest, MANIFEST_FILE,
};
use crate::ext::sandbox::Sandbox;
use crate::permissions::HOST_VERSION;

/// Events one extension may receive per minute. Generous for a real client,
/// tight enough that a runaway fan-out can't stall the UI thread.
pub const EVENTS_PER_MINUTE: u32 = 60;
const WINDOW: Duration = Duration::from_secs(60);

// ---------------------------------------------------------------------------
// Instance cache
// ---------------------------------------------------------------------------

struct Cached {
    /// File stamp: `(modified, len)`. A rebuild changes one of them.
    stamp: (SystemTime, u64),
    sandbox: Arc<Mutex<Sandbox>>,
}

fn cache() -> &'static Mutex<HashMap<PathBuf, Cached>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Cached>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_cache() -> std::sync::MutexGuard<'static, HashMap<PathBuf, Cached>> {
    // A panic in a guest test must not poison the runtime for every other test.
    cache().lock().unwrap_or_else(|e| e.into_inner())
}

/// Load (or reuse) the guest for `dir`, keyed on the module file's stamp.
fn sandbox_at(dir: &Path, entry: &str) -> Result<Arc<Mutex<Sandbox>>, String> {
    let wasm = dir.join(entry);
    let meta = std::fs::metadata(&wasm)
        .map_err(|e| format!("can't read logic module `{entry}`: {e}"))?;
    let stamp = (
        meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        meta.len(),
    );

    let mut map = lock_cache();
    if let Some(hit) = map.get(dir) {
        if hit.stamp == stamp {
            return Ok(hit.sandbox.clone());
        }
    }
    let bytes = std::fs::read(&wasm).map_err(|e| format!("can't read `{entry}`: {e}"))?;
    let sandbox = Arc::new(Mutex::new(Sandbox::load(&bytes)?));
    map.insert(
        dir.to_path_buf(),
        Cached {
            stamp,
            sandbox: sandbox.clone(),
        },
    );
    Ok(sandbox)
}

/// Drop the guest (and its in-memory state) for one extension folder.
pub fn forget_at(dir: &Path) {
    lock_cache().remove(dir);
}

/// Drop every cached guest — used when an account profile changes.
pub fn forget_all() {
    lock_cache().clear();
    budgets().lock().unwrap_or_else(|e| e.into_inner()).clear();
    // Rooms belong to the account that opened them (its friends, its views).
    // A profile change closes them all; nothing is queued.
    super::channel::close_everything();
    // Chat budgets belong to the same account boundary.
    super::chat::forget_all();
    super::messages::forget_all();
    // So do notice budgets (card 21).
    super::notify::forget_all();
    // And clipboard budgets (card 22).
    super::clipboard::forget_all();
    // And picked-file handles (card 23).
    super::files::forget_all();
}

// ---------------------------------------------------------------------------
// Quota
// ---------------------------------------------------------------------------

struct Bucket {
    window_start: Instant,
    used: u32,
}

fn budgets() -> &'static Mutex<HashMap<String, Bucket>> {
    static B: OnceLock<Mutex<HashMap<String, Bucket>>> = OnceLock::new();
    B.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Take one event from the extension's minute budget. `false` = over quota.
///
/// Keyed by folder (not id) so two profiles — or a test fixture and the real
/// install — never share a bucket.
fn take_event(dir: &Path) -> bool {
    let key = dir.display().to_string();
    let mut budgets = budgets().lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    let b = budgets.entry(key).or_insert(Bucket {
        window_start: now,
        used: 0,
    });
    if now.duration_since(b.window_start) >= WINDOW {
        b.window_start = now;
        b.used = 0;
    }
    if b.used >= EVENTS_PER_MINUTE {
        return false;
    }
    b.used += 1;
    true
}

// ---------------------------------------------------------------------------
// Subscription snapshot
// ---------------------------------------------------------------------------

/// Which enabled extensions care about which events. Refreshed whenever the
/// registry changes, so the message hot path never touches disk.
#[derive(Debug, Clone, Serialize)]
pub struct Subscription {
    pub id: String,
    pub events: Vec<String>,
}

fn subs() -> &'static Mutex<Vec<Subscription>> {
    static S: OnceLock<Mutex<Vec<Subscription>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Vec::new()))
}

/// Rebuild the subscription snapshot from disk + stored state. Cheap enough to
/// call after every registry mutation; never on the message path.
pub fn refresh(db: &Database, root: &Path) {
    let mut list = Vec::new();
    if let Ok(read) = std::fs::read_dir(root) {
        for entry in read.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let folder = entry.file_name().to_string_lossy().to_string();
            if folder.starts_with('.') || folder.starts_with('_') {
                continue;
            }
            let Ok(bytes) = std::fs::read(dir.join(MANIFEST_FILE)) else {
                continue;
            };
            let Ok(m) = Manifest::parse(&bytes) else {
                continue;
            };
            let Some(logic) = m.logic.as_ref() else {
                continue;
            };
            if logic.events.is_empty() {
                continue;
            }
            if crate::ext::state_of(db, &m.id).as_deref() != Some("enabled") {
                continue;
            }
            list.push(Subscription {
                id: m.id.clone(),
                events: logic.events.clone(),
            });
        }
    }
    *subs().lock().unwrap_or_else(|e| e.into_inner()) = list;
}

/// Cheap check used by the event emitter before doing any work at all.
pub fn wants(event: &str) -> bool {
    let list = subs().lock().unwrap_or_else(|e| e.into_inner());
    list.iter().any(|s| s.events.iter().any(|e| e == event))
}

/// The single exit the UI event bus calls into.
///
/// Cheap when nothing is subscribed (`wants` is one uncontended mutex read),
/// and bounded when something is: each guest gets one fuel-capped call.
pub fn hook<R: tauri::Runtime, T: Serialize>(
    app: &tauri::AppHandle<R>,
    event: &str,
    payload: &T,
) {
    if !wants(event) {
        return;
    }
    let Some(state) = tauri::Manager::try_state::<Arc<crate::AppState>>(app) else {
        return; // no host state (unit tests, headless emit): nothing to feed
    };
    let Ok(json) = serde_json::to_string(payload) else {
        return;
    };
    fanout(&crate::ext::extensions_root(), &state.db, event, &json);
}

/// Deliver one event to every subscribed, enabled extension.
///
/// The returned strings are the guests' JSON answers. Card 5 turns them into
/// rendered cards; today they are logged and dropped, because rendering a
/// directive nobody asked for is how you get surprise UI.
pub fn fanout(root: &Path, db: &Database, event: &str, payload_json: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let targets: Vec<String> = {
        let list = subs().lock().unwrap_or_else(|e| e.into_inner());
        list.iter()
            .filter(|s| s.events.iter().any(|e| e == event))
            .map(|s| s.id.clone())
            .collect()
    };
    for id in targets {
        match dispatch_at(root, db, &id, event, payload_json) {
            Ok(Some(answer)) => out.push((id, answer)),
            Ok(None) => {}
            Err(e) => {
                tracing::warn!(target: "ext", extension = %id, error = %e, "event dispatch failed");
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Dispatch
// ---------------------------------------------------------------------------

fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    let bytes = std::fs::read(dir.join(MANIFEST_FILE))
        .map_err(|e| format!("can't read {MANIFEST_FILE}: {e}"))?;
    Manifest::parse(&bytes)
}

fn granted(db: &Database, id: &str, permission: &str) -> bool {
    db.query_all(
        "SELECT state FROM plugin_grants WHERE plugin_id = ?1 AND permission = ?2",
        rusqlite::params![id, permission],
        |r| r.get::<_, String>(0),
    )
    .map(|rows| rows.first().map(|s| s == "allow").unwrap_or(false))
    .unwrap_or(false)
}

/// Deliver one event to one extension.
///
/// `Ok(None)` means "not applicable": no logic, not subscribed, disabled, or
/// the payload's permission was not granted. `Err` is a real failure (guest
/// trapped, module missing, quota exhausted) — the caller decides whether to
/// surface it.
pub fn dispatch_at(
    root: &Path,
    db: &Database,
    id: &str,
    event: &str,
    payload_json: &str,
) -> Result<Option<String>, String> {
    let dir = root.join(id);
    let manifest = read_manifest(&dir)?;
    let Some(logic) = manifest.logic.as_ref() else {
        return Ok(None);
    };
    if !logic.events.iter().any(|e| e == event) {
        return Ok(None);
    }
    if crate::ext::state_of(db, id).as_deref() != Some("enabled") {
        return Ok(None);
    }
    if let Some(perm) = permission_for_event(event) {
        if !granted(db, id, perm) {
            return Ok(None);
        }
    }
    if !take_event(&dir) {
        return Err(format!(
            "`{id}` exceeded its {EVENTS_PER_MINUTE} events/minute budget; this event was dropped"
        ));
    }
    let sandbox = sandbox_at(&dir, &logic.entry)?;
    let mut guard = sandbox.lock().unwrap_or_else(|e| e.into_inner());
    let answer = guard.handle(payload_json)?;
    // Observability: a guest eating most of its budget is the extension author's
    // problem, but we are the ones who can see it.
    if let Some(left) = guard.fuel_left() {
        if left < crate::ext::sandbox::FUEL_PER_CALL / 4 {
            tracing::warn!(
                target: "ext",
                extension = %id,
                fuel_left = left,
                memory_bytes = guard.memory_bytes(),
                "extension used over 75% of its per-call fuel"
            );
        }
    }
    Ok(Some(answer))
}

/// Run the guest's `on-load` once, right after the user switches it on.
///
/// Called *after* the enabled state is persisted, so a guest that asks the host
/// questions sees a consistent world. A failure here is fatal for the switch:
/// the caller flips it back off and records the reason.
pub fn on_load_at(root: &Path, db: &Database, id: &str) -> Result<String, String> {
    let _ = db;
    let dir = root.join(id);
    let manifest = read_manifest(&dir)?;
    let Some(logic) = manifest.logic.as_ref() else {
        return Ok(String::new()); // view-only package: nothing to load
    };
    let ctx = serde_json::json!({
        "kind": "on-load",
        "extension_id": id,
        "host_version": HOST_VERSION,
    })
    .to_string();
    let sandbox = sandbox_at(&dir, &logic.entry)?;
    let mut guard = sandbox.lock().unwrap_or_else(|e| e.into_inner());
    guard.handle(&ctx)
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// One command contributed by an extension (for the composer's `/` list).
#[derive(Debug, Clone, Serialize)]
pub struct ExtCommand {
    pub extension_id: String,
    pub id: String,
    pub title: String,
    pub description: String,
    pub enabled: bool,
}

/// Every declared command across the root, enabled or not (the UI marks them).
pub fn commands_at(db: &Database, root: &Path) -> Vec<ExtCommand> {
    let mut out = Vec::new();
    let Ok(read) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in read.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let folder = entry.file_name().to_string_lossy().to_string();
        if folder.starts_with('.') || folder.starts_with('_') {
            continue;
        }
        let Ok(m) = read_manifest(&dir) else {
            continue;
        };
        let Some(logic) = m.logic.as_ref() else {
            continue;
        };
        let enabled = crate::ext::state_of(db, &m.id).as_deref() == Some("enabled");
        for c in &logic.commands {
            out.push(ExtCommand {
                extension_id: m.id.clone(),
                id: c.id.clone(),
                title: c.title.clone(),
                description: c.description.clone(),
                enabled,
            });
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

fn find_command(root: &Path, command: &str) -> Option<(PathBuf, Manifest, CommandDecl)> {
    let Ok(read) = std::fs::read_dir(root) else {
        return None;
    };
    for entry in read.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let folder = entry.file_name().to_string_lossy().to_string();
        if folder.starts_with('.') || folder.starts_with('_') {
            continue;
        }
        let Ok(m) = read_manifest(&dir) else {
            continue;
        };
        let Some(logic) = m.logic.as_ref() else {
            continue;
        };
        if let Some(c) = logic.commands.iter().find(|c| c.id == command).cloned() {
            return Some((dir, m, c));
        }
    }
    None
}

/// Run an extension-declared `/command`. The guest answers with JSON; the
/// caller decides what to do with it (today: post it as a card).
pub fn invoke_command_at(
    root: &Path,
    db: &Database,
    command: &str,
    args: &str,
    chat_id: &str,
    chat_type: &str,
) -> Result<(String, String), String> {
    let Some((dir, manifest, _decl)) = find_command(root, command) else {
        return Err("unknown_command".into());
    };
    let id = manifest.id.clone();
    if crate::ext::state_of(db, &id).as_deref() != Some("enabled") {
        return Err(format!("`{id}` is disabled — enable it to use `/{command}`"));
    }
    let manifest = read_manifest(&dir)?;
    let Some(logic) = manifest.logic.as_ref() else {
        return Err(format!("`{id}` declares no logic module"));
    };
    let payload = serde_json::json!({
        "kind": "command",
        "command": command,
        "args": args,
        "chat_id": chat_id,
        "chat_type": chat_type,
        "from_self": true,
    })
    .to_string();
    let sandbox = sandbox_at(&dir, &logic.entry)?;
    let mut guard = sandbox.lock().unwrap_or_else(|e| e.into_inner());
    guard.handle(&payload).map(|answer| (id, answer))
}

/// Card text from a command answer: the guest returns `{"text": "..."}` and
/// that is what the user sees. Same JSON-in/JSON-out contract as events.
pub fn card_text(answer: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(answer).ok()?;
    v.get("text")
        .and_then(|t| t.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::{scan_at, set_enabled_at, set_permission};

    struct Fixture {
        root: PathBuf,
        db: Database,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.root.parent().unwrap());
        }
    }

    fn fixture(tag: &str) -> Fixture {
        let root = std::env::temp_dir().join(format!(
            "cchat-rt-{}-{}-{}",
            tag,
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("ext")).unwrap();
        let db = Database::new(&root.join("data.db")).unwrap();
        Fixture { root: root.join("ext"), db }
    }

    /// A guest that returns `answer` from a fixed data segment for any request.
    fn echo_module(answer: &str) -> String {
        let body = answer.replace('"', "\\22");
        let n = answer.len();
        format!(
            r#"
            (module
              (memory (export "memory") 2)
              (data (i32.const 2048) "{body}")
              (func (export "cc_alloc") (param i32) (result i32) (i32.const 1024))
              (func (export "cc_free") (param i32 i32))
              (func (export "cc_handle") (param i32 i32) (result i64)
                (i64.or (i64.shl (i64.const 2048) (i64.const 32)) (i64.const {n}))
              )
            )
            "#
        )
    }

    fn trapped_module() -> &'static str {
        r#"
        (module
          (memory (export "memory") 1)
          (func (export "cc_alloc") (param i32) (result i32) (i32.const 0))
          (func (export "cc_handle") (param i32 i32) (result i64)
            (unreachable)
            (i64.const 0))
        )
        "#
    }

    fn logic_manifest(id: &str, events: &str, commands: &str) -> String {
        format!(
            r#"{{"manifest_version":2,"id":"{id}","name":"{id}","version":"1.0.0",
                "permissions":["read:messages"],
                "logic":{{"entry":"main.wasm","events":[{events}],"commands":[{commands}]}}}}"#
        )
    }

    fn install(fx: &Fixture, id: &str, manifest: &str, wasm: &str) {
        let dir = fx.root.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
        if !wasm.is_empty() {
            let bytes = wat::parse_str(wasm).expect("fixture assembles");
            std::fs::write(dir.join("main.wasm"), bytes).unwrap();
        }
        scan_at(&fx.db, &fx.root);
    }

    /// Grant every declared permission `allow` and switch the extension on.
    fn enable(fx: &Fixture, id: &str) {
        set_permission(&fx.db, id, "read:messages", "allow").unwrap();
        if let Err(e) = set_enabled_at(&fx.db, &fx.root, id, true) {
            panic!("enable {id}: {e}");
        }
    }

    #[test]
    fn a_subscribed_message_is_delivered_and_answered() {
        let fx = fixture("deliver");
        install(
            &fx,
            "cc.notes",
            &logic_manifest("cc.notes", r#""message:new""#, ""),
            &echo_module(r#"{"text":"saw it"}"#),
        );
        enable(&fx, "cc.notes");
        refresh(&fx.db, &fx.root);
        assert!(wants("message:new"));

        let answer = dispatch_at(&fx.root, &fx.db, "cc.notes", "message:new", "{}")
            .unwrap()
            .expect("subscribed and enabled");
        assert_eq!(answer, r#"{"text":"saw it"}"#);
        assert_eq!(card_text(&answer).as_deref(), Some("saw it"));
    }

    #[test]
    fn an_unsubscribed_event_or_a_disabled_extension_gets_nothing() {
        let fx = fixture("silent");
        install(
            &fx,
            "cc.notes",
            &logic_manifest("cc.notes", r#""message:new""#, ""),
            &echo_module(r#"{"ok":true}"#),
        );
        enable(&fx, "cc.notes");

        assert_eq!(
            dispatch_at(&fx.root, &fx.db, "cc.notes", "peer-online", "{}").unwrap(),
            None,
            "not subscribed"
        );

        set_enabled_at(&fx.db, &fx.root, "cc.notes", false).unwrap();
        assert_eq!(
            dispatch_at(&fx.root, &fx.db, "cc.notes", "message:new", "{}").unwrap(),
            None,
            "disabled is silent"
        );
    }

    #[test]
    fn a_denied_permission_stops_the_payload_at_the_host() {
        let fx = fixture("denied");
        install(
            &fx,
            "cc.notes",
            &logic_manifest("cc.notes", r#""message:new""#, ""),
            &echo_module(r#"{"ok":true}"#),
        );
        set_permission(&fx.db, "cc.notes", "read:messages", "deny").unwrap();
        set_enabled_at(&fx.db, &fx.root, "cc.notes", true).unwrap();
        assert_eq!(
            dispatch_at(&fx.root, &fx.db, "cc.notes", "message:new", "{}").unwrap(),
            None,
            "denied read:messages means the event never leaves the host"
        );
    }

    #[test]
    fn a_rebuilt_module_is_picked_up_without_restarting() {
        let fx = fixture("rebuild");
        install(
            &fx,
            "cc.notes",
            &logic_manifest("cc.notes", r#""message:new""#, ""),
            &echo_module(r#"{"v":1}"#),
        );
        enable(&fx, "cc.notes");
        let first = dispatch_at(&fx.root, &fx.db, "cc.notes", "message:new", "{}")
            .unwrap()
            .unwrap();
        assert_eq!(first, r#"{"v":1}"#);

        // Drop in a new build: same path, different bytes.
        let bytes = wat::parse_str(echo_module(r#"{"v":2}"#)).unwrap();
        std::fs::write(fx.root.join("cc.notes").join("main.wasm"), bytes).unwrap();

        let second = dispatch_at(&fx.root, &fx.db, "cc.notes", "message:new", "{}")
            .unwrap()
            .unwrap();
        assert_eq!(second, r#"{"v":2}"#, "stamp changed, guest reloaded");
    }

    #[test]
    fn the_minute_budget_drops_the_excess_instead_of_stalling_the_host() {
        let fx = fixture("quota");
        install(
            &fx,
            "cc.notes",
            &logic_manifest("cc.notes", r#""message:new""#, ""),
            &echo_module(r#"{"ok":true}"#),
        );
        enable(&fx, "cc.notes");
        for _ in 0..EVENTS_PER_MINUTE {
            dispatch_at(&fx.root, &fx.db, "cc.notes", "message:new", "{}")
                .unwrap()
                .expect("within budget");
        }
        let err = dispatch_at(&fx.root, &fx.db, "cc.notes", "message:new", "{}").unwrap_err();
        assert!(err.contains("events/minute budget"), "got: {err}");
    }

    #[test]
    fn a_guest_that_traps_on_load_is_switched_back_off_with_a_reason() {
        let fx = fixture("onload");
        install(
            &fx,
            "cc.bad",
            &logic_manifest("cc.bad", "", ""),
            trapped_module(),
        );
        set_permission(&fx.db, "cc.bad", "read:messages", "allow").unwrap();
        let err = set_enabled_at(&fx.db, &fx.root, "cc.bad", true).unwrap_err();
        assert!(err.contains("on-load"), "got: {err}");
        assert_eq!(
            crate::ext::state_of(&fx.db, "cc.bad").as_deref(),
            Some("disabled"),
            "on-load failure leaves it off, retryable"
        );
    }

    #[test]
    fn a_declared_command_reaches_the_guest_and_only_when_enabled() {
        let fx = fixture("command");
        install(
            &fx,
            "cc.notes",
            &logic_manifest(
                "cc.notes",
                "",
                r#"{"id":"echo","title":"Echo","description":"repeat"}"#,
            ),
            &echo_module(r#"{"text":"hello from wasm"}"#),
        );
        let listed = commands_at(&fx.db, &fx.root);
        assert_eq!(listed.len(), 1);
        assert!(!listed[0].enabled);

        assert!(invoke_command_at(&fx.root, &fx.db, "echo", "x", "c1", "direct")
            .unwrap_err()
            .contains("disabled"));

        enable(&fx, "cc.notes");
        let (id, answer) =
            invoke_command_at(&fx.root, &fx.db, "echo", "x", "c1", "direct").unwrap();
        assert_eq!(id, "cc.notes");
        assert_eq!(card_text(&answer).as_deref(), Some("hello from wasm"));
    }
}
