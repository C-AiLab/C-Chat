//! Published corpora (vendored, not invented here).
//!
//! Hand-written cases only cover what I happened to think of. These two lists
//! are copied from SecLists (MIT) and trimmed — the industry's own answer to
//! "what do people actually try", which keeps growing without me.
//! Provenance and trim rules: `corpus_data/README.md`.

use super::manifest::Manifest;
use super::serve;
use super::storage;
use super::{scan_at, set_enabled_at, set_permission};
use crate::db::Database;
use std::collections::HashSet;
use std::path::PathBuf;

const PUBLISHED_TRAVERSAL: &str = include_str!("corpus_data/traversal.txt");
const NAUGHTY: &str = include_str!("corpus_data/naughty.txt");

fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim_end).filter(|l| !l.is_empty())
}

// ---------------------------------------------------------------------------
// Fixtures (kept local so this file can run on its own)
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
        "cchat-pub-{}-{}-{}",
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
        "cchat-pub-kv-{}-{}-{}",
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

// ---------------------------------------------------------------------------
// Traversal: every published path, against a real package
// ---------------------------------------------------------------------------

/// Nothing in the LFI/traversal sets is a legitimate asset name, so a 200
/// anywhere here is a leak. The assertion is "no 200", not "a specific status":
/// which refusal is used is the host's business, that it refuses is the test.
#[test]
fn the_published_traversal_corpus_never_yields_a_file() {
    let f = fx("trav");
    let mut checked = 0usize;
    let mut bad = Vec::new();
    for raw in lines(PUBLISHED_TRAVERSAL) {
        let path = format!("/cc.probe/{raw}");
        let r = serve::serve(&f.root, on(&["cc.probe"]), |_: &str| None, &path);
        if r.ok() {
            bad.push(raw.to_string());
        }
        checked += 1;
    }
    assert!(
        bad.is_empty(),
        "{} of {checked} published traversal vectors were SERVED: {:?}",
        bad.len(),
        &bad[..bad.len().min(5)]
    );
    assert!(
        checked >= 300,
        "corpus shrank to {checked} vectors — check the vendored file"
    );
}

/// The same corpus used as a manifest `entry`. Whatever the host accepts must
/// still be inside the package; one rule enforced in two places.
#[test]
fn the_published_corpus_cannot_turn_an_entry_into_a_way_out() {
    let mut checked = 0usize;
    let mut accepted = 0usize;
    for raw in lines(PUBLISHED_TRAVERSAL) {
        let body = format!(
            r#"{{"manifest_version":2,"id":"cc.probe","name":"P","version":"1.0.0","views":[{{"id":"view-a","title":"V","container":"sidebar","entry":{}}}]}}"#,
            serde_json::to_string(raw).unwrap()
        );
        if let Ok(m) = Manifest::parse(body.as_bytes()) {
            accepted += 1;
            let e = &m.views[0].entry;
            assert!(!e.contains(".."), "accepted a climbing entry: {e}");
            assert!(!e.contains('\\'), "accepted a backslash entry: {e}");
            assert!(!e.starts_with('/'), "accepted an absolute entry: {e}");
            assert!(!e.contains(':'), "accepted a drive-qualified entry: {e}");
        }
        checked += 1;
    }
    assert!(checked >= 300);
    // The interesting half of the claim: nearly all of it is refused outright.
    assert!(
        accepted * 10 < checked,
        "{accepted} of {checked} traversal vectors were accepted as entries"
    );
}

// ---------------------------------------------------------------------------
// Naughty strings: three host-side fields, three different invariants
// ---------------------------------------------------------------------------

#[test]
fn the_naughty_string_list_does_not_survive_the_field_rules() {
    let s = store("naughty");
    install(&s, "cc.probe", r#""storage""#);
    set_permission(&s.db, "cc.probe", "storage", "allow").unwrap();
    set_enabled_at(&s.db, &s.root, "cc.probe", true).unwrap();

    let mut bad = Vec::new();
    for raw in lines(NAUGHTY) {
        // 1. id: if accepted, it must be a name the filesystem cannot alias.
        let body = format!(
            r#"{{"manifest_version":2,"id":{},"name":"P","version":"1.0.0"}}"#,
            serde_json::to_string(raw).unwrap()
        );
        if let Ok(m) = Manifest::parse(body.as_bytes()) {
            let id = &m.id;
            assert!(!id.ends_with('.'), "accepted an id with a trailing dot: {id:?}");
            assert!(!id.contains(' '), "accepted an id with a space: {id:?}");
            assert!(!id.contains('/'), "accepted an id with a slash: {id:?}");
            assert!(!id.contains('\\'), "accepted an id with a backslash: {id:?}");
        }

        // 2. storage value: any text is legal, but it must come back identical.
        if raw.len() <= storage::MAX_VALUE_BYTES {
            storage::set(&s.db, "cc.probe", "naughty", raw).unwrap();
            match storage::get(&s.db, "cc.probe", "naughty") {
                Ok(Some(v)) if v == raw => {}
                other => bad.push(format!("value round-trip failed for {raw:?}: {other:?}")),
            }
        }

        // 3. storage key: if accepted, it must not smuggle a control character.
        if storage::set(&s.db, "cc.probe", raw, "v").is_ok() {
            assert!(
                !raw.chars().any(|c| c.is_control()),
                "a control character became a storage key: {raw:?}"
            );
        }
    }
    assert!(bad.is_empty(), "{:?}", &bad[..bad.len().min(5)]);
}
