//! Adversarial corpus for the v2 extension platform.
//!
//! Every test in this file is an *attack*, not a feature: a package that lies
//! about itself, a path that climbs out of its folder, a store that tries to
//! grow past its budget, a switch that gets flipped mid-flight. They are kept
//! together so a future refactor that re-opens one of these doors fails here
//! first, with a message naming the door.
//!
//! Rule of thumb when adding a case: it must be reproducible from bytes alone.
//! "Ask the user nicely" is not a defence and cannot be tested.

use super::manifest::Manifest;
use super::serve::{self, MAX_ASSET};
use super::storage;
use super::{scan_at, set_enabled_at, set_permission};
use crate::db::Database;
use std::collections::HashSet;
use std::path::PathBuf;

// ---------------------------------------------------------------------------
// Manifest: a package describing itself as something it is not
// ---------------------------------------------------------------------------

fn parse(body: &str) -> Result<Manifest, String> {
    Manifest::parse(body.as_bytes())
}

/// Minimal valid manifest with extra fields spliced in.
fn base(extra: &str) -> String {
    format!(
        r#"{{"manifest_version":2,"id":"cc.probe","name":"Probe","version":"1.0.0"{extra}}}"#
    )
}

#[test]
fn the_manifest_cannot_escape_its_own_folder() {
    // The id becomes a directory name, so it must never describe a path.
    for bad in ["../evil", "cc/../evil", "cc.probe/../x", ".hidden", "a", &"x".repeat(65)] {
        let body = base(&"").replace("cc.probe", bad);
        assert!(parse(&body).is_err(), "id `{bad}` must be refused");
    }
    // Same for the view entry: relative, inside, no climb.
    for bad in ["../panel.html", "/etc/passwd", "C:\\\\Windows\\\\win.ini", "a/../../b.html"] {
        let body = base(&format!(
            r#","views":[{{"id":"v1","title":"V","container":"sidebar","entry":"{bad}"}}]"#
        ));
        assert!(parse(&body).is_err(), "entry `{bad}` must be refused");
    }
}

#[test]
fn no_view_may_declare_itself_a_window() {
    let body = base(r#","views":[{"id":"v1","title":"V","container":"window","entry":"index.html"}]"#);
    let err = parse(&body).unwrap_err();
    assert!(err.contains("never take over the window"), "{err}");
    // And the takeover permission is not merely unimplemented, it is unknown.
    let body = base(r#","permissions":["ui:override"]"#);
    assert!(parse(&body).unwrap_err().contains("unknown permission"));
}

#[test]
fn a_manifest_cannot_smuggle_unknown_keys() {
    // deny_unknown_fields is the difference between "we added a field" and
    // "a package wrote a field the host will silently ignore".
    for extra in [r#","shell":"dark""#, r#"",permissions":["storage","storage"]"#] {
        let body = base(extra);
        assert!(parse(&body).is_err(), "extra `{extra}` must be refused");
    }
}

#[test]
fn view_and_command_lists_are_bounded_and_unique() {
    let views: Vec<String> = (0..9)
        .map(|i| format!(r#"{{"id":"view-{i}","title":"V","container":"sidebar","entry":"p.html"}}"#))
        .collect();
    assert!(parse(&base(&format!(r#","views":[{}]"#, views.join(",")))).is_err());

    // ids are 3..=64 chars, so a 2-char id fails earlier, on the charset.
    let dup = base(r#","views":[{"id":"view-a","title":"A","container":"tab","entry":"p.html"},{"id":"view-a","title":"B","container":"tab","entry":"p.html"}]"#);
    let err = parse(&dup).unwrap_err();
    assert!(err.contains("duplicate view id"), "got: {err}");

    let cmds: Vec<String> = (0..3)
        .map(|_| r#"{"id":"run-it","title":"Run"}"#.to_string())
        .collect();
    let logic = format!(
        r#","logic":{{"entry":"main.wasm","commands":[{}]}}"#,
        cmds.join(",")
    );
    assert!(parse(&base(&logic)).unwrap_err().contains("declared twice"));
}

#[test]
fn a_manifest_cannot_ask_for_events_it_has_no_permission_for() {
    let body = base(r#","permissions":[],"logic":{"entry":"m.wasm","events":["message:new"]}"#);
    let err = parse(&body).unwrap_err();
    assert!(err.contains("read:messages"), "{err}");
    // An event the host does not deliver is a typo, not a request.
    let body = base(r#","logic":{"entry":"m.wasm","events":["message:read"]}"#);
    assert!(parse(&body).unwrap_err().contains("unknown event"));
}

#[test]
fn an_old_or_guessed_manifest_version_is_refused() {
    for v in ["1", "3"] {
        let body = base(&"").replace(r#""manifest_version":2"#, &format!(r#""manifest_version":{v}"#));
        assert!(parse(&body).is_err(), "version {v} must be refused");
    }
}

// ---------------------------------------------------------------------------
// Asset protocol: a view asking for bytes that are not its own
// ---------------------------------------------------------------------------

struct Fx {
    root: PathBuf,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn fx(tag: &str) -> Fx {
    let root = std::env::temp_dir().join(format!(
        "cchat-corpus-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("cc.probe")).unwrap();
    std::fs::write(root.join("cc.probe").join("panel.html"), b"hi").unwrap();
    std::fs::write(root.join("outside.txt"), b"secret").unwrap();
    Fx { root }
}

fn on(ids: &[&str]) -> impl Fn(&str) -> bool {
    let set: HashSet<String> = ids.iter().map(|s| s.to_string()).collect();
    move |id: &str| set.contains(id)
}

#[test]
fn encoding_tricks_do_not_get_a_view_out_of_its_folder() {
    let f = fx("enc");
    for path in [
        "/cc.probe/%2e%2e%2foutside.txt",
        "/cc.probe/..%5coutside.txt",
        "/cc.probe/panel.html%00.png", // NUL truncation games
        "/cc.probe/%2e%2e/%2e%2e/outside.txt",
        "//cc.probe//../outside.txt",
    ] {
        let r = serve::serve(&f.root, on(&["cc.probe"]), |_: &str| None, path);
        assert!(!r.ok(), "{path} must not be served (status {})", r.status);
        assert!(
            r.status == 403 || r.status == 404 || r.status == 400,
            "{path} got status {}",
            r.status
        );
    }
    // Sanity: the honest path still works, so the loop above is not vacuous.
    assert!(serve::serve(&f.root, on(&["cc.probe"]), |_: &str| None, "/cc.probe/panel.html").ok());
}

#[test]
fn the_id_must_match_the_hosts_idea_of_lowercase() {
    let f = fx("case");
    // Windows filesystems are case-insensitive, so `CC.PROBE` really would
    // resolve on disk. The name check has to happen before the disk check.
    for path in ["/CC.PROBE/panel.html", "/cc.probe./panel.html", "/cc probe/panel.html"] {
        assert_eq!(serve::serve(&f.root, on(&["cc.probe"]), |_: &str| None, path).status, 404, "{path}");
    }
}

#[test]
fn a_switch_flip_mid_session_stops_serving_immediately() {
    let f = fx("flip");
    assert!(serve::serve(&f.root, on(&["cc.probe"]), |_: &str| None, "/cc.probe/panel.html").ok());
    assert_eq!(
        serve::serve(&f.root, on(&[]), |_: &str| None, "/cc.probe/panel.html").status,
        403,
        "a disabled package must not keep leaking assets"
    );
}

#[test]
fn an_oversized_asset_is_refused_with_a_status_not_a_hang() {
    let f = fx("big");
    let big = f.root.join("cc.probe").join("huge.bin");
    // One byte over the cap: the point is the boundary, not the volume.
    let mut bytes = vec![0u8; (MAX_ASSET as usize) + 1];
    bytes[0] = 1;
    std::fs::write(&big, &bytes).unwrap();
    assert_eq!(serve::serve(&f.root, on(&["cc.probe"]), |_: &str| None, "/cc.probe/huge.bin").status, 413);
}

// ---------------------------------------------------------------------------
// Store: an extension trying to grow, or to reach into someone else's drawer
// ---------------------------------------------------------------------------

struct Store {
    root: PathBuf,
    db: Database,
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.root.parent().unwrap());
    }
}

fn store(tag: &str) -> Store {
    let root = std::env::temp_dir().join(format!(
        "cchat-corpus-kv-{}-{}-{}",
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
    Store {
        root: root.join("ext"),
        db,
    }
}

fn install(s: &Store, id: &str, perms: &str) {
    let dir = s.root.join(id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("manifest.json"),
        format!(
            r#"{{"manifest_version":2,"id":"{id}","name":"{id}","version":"1.0.0","permissions":[{perms}]}}"#
        ),
    )
    .unwrap();
    scan_at(&s.db, &s.root);
}

fn open_store(s: &Store, id: &str) {
    set_permission(&s.db, id, "storage", "allow").unwrap();
    set_enabled_at(&s.db, &s.root, id, true).unwrap();
}

#[test]
fn the_value_cap_is_exact_at_the_boundary() {
    let s = store("valsize");
    install(&s, "cc.probe", r#""storage""#);
    open_store(&s, "cc.probe");

    let at_cap = "v".repeat(storage::MAX_VALUE_BYTES);
    assert!(storage::set(&s.db, "cc.probe", "k", &at_cap).is_ok(), "exactly at cap must pass");
    let over = "v".repeat(storage::MAX_VALUE_BYTES + 1);
    assert!(storage::set(&s.db, "cc.probe", "k", &over).is_err(), "one byte over must fail");
    // The refused write leaves the old value intact: a failed save must not
    // turn into a data loss.
    assert_eq!(storage::get(&s.db, "cc.probe", "k").unwrap().as_deref(), Some(at_cap.as_str()));
}

#[test]
fn the_key_cap_and_the_key_count_cap_both_hold() {
    let s = store("keysize");
    install(&s, "cc.probe", r#""storage""#);
    open_store(&s, "cc.probe");

    let at_cap = "k".repeat(storage::MAX_KEY_BYTES);
    assert!(storage::set(&s.db, "cc.probe", &at_cap, "x").is_ok());
    let over = "k".repeat(storage::MAX_KEY_BYTES + 1);
    assert!(storage::set(&s.db, "cc.probe", &over, "x").is_err());

    // Fill to the cap with tiny pairs, then one more must be refused.
    for i in 0..(storage::MAX_KEYS - 1) {
        storage::set(&s.db, "cc.probe", &format!("f{i}"), "").unwrap();
    }
    assert!(storage::set(&s.db, "cc.probe", "one-too-many", "").is_err());
    assert_eq!(storage::keys(&s.db, "cc.probe").unwrap().len(), storage::MAX_KEYS);
}

#[test]
fn a_key_that_only_differs_by_invisible_bytes_is_still_a_key() {
    let s = store("invisible");
    install(&s, "cc.probe", r#""storage""#);
    open_store(&s, "cc.probe");

    // Leading/trailing spaces are legal text but a trap for `trim`-ing code:
    // two keys that trim to the same value must stay two keys.
    storage::set(&s.db, "cc.probe", " k ", "a").unwrap();
    storage::set(&s.db, "cc.probe", "k", "b").unwrap();
    assert_eq!(storage::get(&s.db, "cc.probe", " k ").unwrap().as_deref(), Some("a"));
    assert_eq!(storage::get(&s.db, "cc.probe", "k").unwrap().as_deref(), Some("b"));
    // Control characters are not keys at all.
    assert!(storage::set(&s.db, "cc.probe", "a\nb", "x").is_err());
    assert!(storage::set(&s.db, "cc.probe", "", "x").is_err());
}

#[test]
fn one_extension_cannot_read_anothers_drawer() {
    let s = store("tenant");
    install(&s, "cc.a", r#""storage""#);
    install(&s, "cc.b", r#""storage""#);
    open_store(&s, "cc.a");
    open_store(&s, "cc.b");

    storage::set(&s.db, "cc.b", "shared-name", "b-secret").unwrap();
    assert_eq!(
        storage::get(&s.db, "cc.a", "shared-name").unwrap(),
        None,
        "keys are namespaced by extension id, not by caller goodwill"
    );
    storage::set(&s.db, "cc.a", "shared-name", "a-value").unwrap();
    assert_eq!(storage::get(&s.db, "cc.b", "shared-name").unwrap().as_deref(), Some("b-secret"));
}

#[test]
fn revoking_storage_locks_the_drawer_even_if_the_switch_is_on() {
    let s = store("revoke");
    install(&s, "cc.probe", r#""storage""#);
    open_store(&s, "cc.probe");
    storage::set(&s.db, "cc.probe", "k", "v").unwrap();

    // Permission pulled but the extension still enabled: the drawer closes.
    set_permission(&s.db, "cc.probe", "storage", "deny").unwrap();
    assert!(storage::get(&s.db, "cc.probe", "k").is_err(), "deny must be checked per call");
    // Switching off closes it too.
    set_permission(&s.db, "cc.probe", "storage", "allow").unwrap();
    set_enabled_at(&s.db, &s.root, "cc.probe", false).unwrap();
    assert!(storage::get(&s.db, "cc.probe", "k").is_err(), "disabled must be checked per call");
    // And the data is still there once both are restored: off is not delete.
    set_enabled_at(&s.db, &s.root, "cc.probe", true).unwrap();
    assert_eq!(storage::get(&s.db, "cc.probe", "k").unwrap().as_deref(), Some("v"));
}

#[test]
fn a_package_that_is_not_installed_has_no_drawer_at_all() {
    let s = store("ghost");
    assert!(storage::get(&s.db, "cc.ghost", "k").is_err());
    assert!(storage::set(&s.db, "cc.ghost", "k", "v").is_err());
    // No row was created for it either: a refused write writes nothing.
    assert!(s
        .db
        .query_all(
            "SELECT ext_id FROM ext_kv WHERE ext_id = ?1",
            rusqlite::params!["cc.ghost"],
            |r| r.get::<_, String>(0),
        )
        .unwrap()
        .is_empty());
}

// ---------------------------------------------------------------------------
// The host itself: it must not know any particular extension by name
// ---------------------------------------------------------------------------

/// A sample that the host hard-codes is a sample that has become a feature.
/// This is the guard that keeps "anyone can add a view" honest: the only
/// place a concrete extension id is allowed is `examples/` and the tests that
/// install one as a fixture.
#[test]
fn host_sources_never_mention_a_concrete_extension_id() {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                if p.file_name().map(|n| n == "target").unwrap_or(false) {
                    continue;
                }
                walk(&p, out);
            } else if matches!(
                p.extension().and_then(|s| s.to_str()),
                Some("rs" | "ts" | "tsx")
            ) {
                out.push(p);
            }
        }
    }

    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("src-tauri sits inside the app folder");
    let mut files = Vec::new();
    walk(&repo.join("src"), &mut files); // frontend
    walk(&repo.join("src-tauri").join("src"), &mut files); // host

    let mut hits = Vec::new();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        for (i, line) in text.lines().enumerate() {
            let code = line.trim();
            // Comments and doc examples are prose, not behaviour.
            if code.starts_with("//") || code.starts_with('*') || code.starts_with("/*") {
                continue;
            }
            // An exemption has to be spelled out in the line itself, so every
            // one of them is visible in a diff: `// guard-ok: <why>`.
            if code.contains("guard-ok") {
                continue;
            }
            // Needles are assembled at runtime so this guard cannot catch itself.
            let needles = [concat!("cc", ".sample"), concat!("cc", ".example")];
            if needles.iter().any(|n| code.contains(n)) {
                hits.push(format!("{}:{}: {}", f.display(), i + 1, code));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "host code must not know a sample extension by name:\n{}",
        hits.join("\n")
    );
}
