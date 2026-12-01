//! Per-extension storage (card 6) — the drawer a view is allowed to own.
//!
//! Rules that make this a drawer and not a disk:
//!
//!   * **Scoped by extension id in the SQL key**, so `cc.a` cannot read or
//!     overwrite `cc.b`'s rows even if it guesses the key name.
//!   * **Gated twice**: the package must be enabled *and* `storage` must be
//!     `allow`. Denying the permission later makes the old data unreadable
//!     rather than deleting it — the user can change their mind.
//!   * **Quota is four numbers**, checked before the write, not after:
//!     [`MAX_KEY_BYTES`], [`MAX_VALUE_BYTES`], [`MAX_KEYS`],
//!     [`MAX_TOTAL_BYTES`]. A rejected write leaves the previous value intact.
//!   * **No hidden cost**: deleting a key is one DELETE, listing usage is one
//!     SUM. Nothing here ever scans the whole database.

use std::collections::BTreeMap;

use crate::db::Database;
use crate::{ext, permissions::PermissionState};

/// A key is a name, not a document.
pub const MAX_KEY_BYTES: usize = 128;
/// One value is a save file, not a disk image. 32 KB holds a game's JSON save
/// with room to spare, and still refuses anything trying to live here rent-free.
pub const MAX_VALUE_BYTES: usize = 32 * 1024;
/// Small enough that the settings page can show "12/256 键" honestly.
pub const MAX_KEYS: usize = 256;
/// Total budget across keys, key bytes included. Four saves plus settings.
pub const MAX_TOTAL_BYTES: usize = 128 * 1024;

/// Bytes a key occupies in the store (its own name counts).
fn cost(key: &str, value: &str) -> usize {
    key.len() + value.len()
}

fn live(db: &Database, id: &str, permission: &str) -> Result<(), String> {
    if ext::state_of(db, id).as_deref() != Some("enabled") {
        return Err(format!("`{id}` is not enabled"));
    }
    let state = db
        .query_row(
            "SELECT state FROM plugin_grants WHERE plugin_id = ?1 AND permission = ?2",
            rusqlite::params![id, permission],
            |r| r.get::<_, String>(0),
        )
        .unwrap_or_default();
    let parsed = PermissionState::parse(&state).unwrap_or(PermissionState::Deny);
    if parsed != PermissionState::Allow {
        return Err(format!(
            "`{id}` has not been granted `{permission}` — the extension is asking for something the user did not allow"
        ));
    }
    Ok(())
}

fn valid_key(key: &str) -> Result<(), String> {
    if key.is_empty() {
        return Err("key is empty".into());
    }
    if key.len() > MAX_KEY_BYTES {
        return Err(format!(
            "key is {} bytes, over the {MAX_KEY_BYTES} byte limit",
            key.len()
        ));
    }
    if key.chars().any(|c| c.is_control()) {
        return Err("key contains control characters".into());
    }
    Ok(())
}

/// `(keys, total bytes)` as the settings page would show it.
pub fn usage(db: &Database, id: &str) -> Result<(usize, usize), String> {
    db.query_row(
        "SELECT COUNT(*), COALESCE(SUM(LENGTH(key) + LENGTH(value)), 0) FROM ext_kv WHERE ext_id = ?1",
        rusqlite::params![id],
        |r| Ok((r.get::<_, i64>(0)? as usize, r.get::<_, i64>(1)? as usize)),
    )
    .map_err(|e| e.to_string())
}

pub fn get(db: &Database, id: &str, key: &str) -> Result<Option<String>, String> {
    live(db, id, "storage")?;
    valid_key(key)?;
    db.query_row(
        "SELECT value FROM ext_kv WHERE ext_id = ?1 AND key = ?2",
        rusqlite::params![id, key],
        |r| r.get::<_, String>(0),
    )
    .map(Some)
    .or_else(|e| match e {
        crate::db::DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        other => Err(other.to_string()),
    })
}

pub fn set(db: &Database, id: &str, key: &str, value: &str) -> Result<(), String> {
    live(db, id, "storage")?;
    valid_key(key)?;
    if value.len() > MAX_VALUE_BYTES {
        return Err(format!(
            "value is {} bytes, over the {MAX_VALUE_BYTES} byte limit",
            value.len()
        ));
    }

    // Budget = everything except this key (a rewrite of an existing key only
    // pays the difference).
    let (keys, bytes) = usage(db, id)?;
    let existing: Option<(String, String)> = db
        .query_all(
            "SELECT key, value FROM ext_kv WHERE ext_id = ?1 AND key = ?2",
            rusqlite::params![id, key],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .map_err(|e| e.to_string())?
        .into_iter()
        .next();

    let replaced_bytes = existing
        .as_ref()
        .map(|(k, v)| cost(k, v))
        .unwrap_or(0);
    let new_total = bytes - replaced_bytes + cost(key, value);
    let new_keys = if existing.is_some() { keys } else { keys + 1 };

    if new_keys > MAX_KEYS {
        return Err(format!(
            "this would be key #{new_keys}, over the {MAX_KEYS} key limit — delete something first"
        ));
    }
    if new_total > MAX_TOTAL_BYTES {
        return Err(format!(
            "this would use {new_total} bytes, over the {MAX_TOTAL_BYTES} byte budget"
        ));
    }

    db.execute(
        "INSERT INTO ext_kv (ext_id, key, value, updated_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(ext_id, key) DO UPDATE SET
             value = excluded.value,
             updated_at = excluded.updated_at",
        rusqlite::params![id, key, value, chrono::Utc::now().to_rfc3339()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Returns whether the key existed. Deleting a missing key is not an error —
/// a view retrying a delete should not see a failure it cannot act on.
pub fn delete(db: &Database, id: &str, key: &str) -> Result<bool, String> {
    live(db, id, "storage")?;
    valid_key(key)?;
    let existed = get_exists(db, id, key)?;
    db.execute(
        "DELETE FROM ext_kv WHERE ext_id = ?1 AND key = ?2",
        rusqlite::params![id, key],
    )
    .map_err(|e| e.to_string())?;
    Ok(existed)
}

fn get_exists(db: &Database, id: &str, key: &str) -> Result<bool, String> {
    db.query_row(
        "SELECT 1 FROM ext_kv WHERE ext_id = ?1 AND key = ?2",
        rusqlite::params![id, key],
        |_| Ok(true),
    )
    .or_else(|e| match e {
        crate::db::DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows) => Ok(false),
        other => Err(other.to_string()),
    })
}

/// Keys this extension owns — a view may show "my notes" without guessing
/// names. Values are not returned: a list is a list.
pub fn keys(db: &Database, id: &str) -> Result<Vec<String>, String> {
    live(db, id, "storage")?;
    db.query_all(
        "SELECT key FROM ext_kv WHERE ext_id = ?1 ORDER BY key",
        rusqlite::params![id],
        |r| r.get::<_, String>(0),
    )
    .map_err(|e| e.to_string())
}

/// The whole drawer, key → value, read-only (card 12).
///
/// Same two gates as every other call, because this is the same drawer: a page
/// only gets a snapshot when the package is enabled and the user allowed
/// `storage`. Used to prime the `localStorage` shim, so a plain web page can
/// read synchronously on its first line.
pub fn snapshot(db: &Database, id: &str) -> Result<BTreeMap<String, String>, String> {
    live(db, id, "storage")?;
    db.query_all(
        "SELECT key, value FROM ext_kv WHERE ext_id = ?1 ORDER BY key",
        rusqlite::params![id],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    )
    .map(|rows| rows.into_iter().collect())
    .map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::{scan_at, set_enabled_at, set_permission};
    use std::path::PathBuf;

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
            "cchat-kv-{}-{}-{}",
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
        Fixture {
            root: root.join("ext"),
            db,
        }
    }

    fn install(fx: &Fixture, id: &str, permissions: &str) {
        let dir = fx.root.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"manifest_version":2,"id":"{id}","name":"{id}","version":"1.0.0","permissions":[{permissions}]}}"#
            ),
        )
        .unwrap();
        scan_at(&fx.db, &fx.root);
    }

    fn allow_storage(fx: &Fixture, id: &str) {
        set_permission(&fx.db, id, "storage", "allow").unwrap();
        set_enabled_at(&fx.db, &fx.root, id, true).unwrap();
    }

    #[test]
    fn a_granted_extension_round_trips_its_own_keys() {
        let fx = fixture("roundtrip");
        install(&fx, "cc.notes", r#""storage""#);
        allow_storage(&fx, "cc.notes");

        assert_eq!(get(&fx.db, "cc.notes", "n1").unwrap(), None);
        set(&fx.db, "cc.notes", "n1", "买牛奶").unwrap();
        assert_eq!(get(&fx.db, "cc.notes", "n1").unwrap().as_deref(), Some("买牛奶"));
        assert_eq!(keys(&fx.db, "cc.notes").unwrap(), vec!["n1".to_string()]);
        assert_eq!(delete(&fx.db, "cc.notes", "n1").unwrap(), true);
        assert_eq!(delete(&fx.db, "cc.notes", "n1").unwrap(), false);
        assert_eq!(get(&fx.db, "cc.notes", "n1").unwrap(), None);
    }

    #[test]
    fn storage_is_gated_by_state_and_permission_not_by_the_caller() {
        let fx = fixture("gate");
        install(&fx, "cc.notes", r#""storage""#);
        // Declared, granted by its `local` layer, but the package is still off.
        assert!(set(&fx.db, "cc.notes", "k", "v").unwrap_err().contains("not enabled"));

        set_permission(&fx.db, "cc.notes", "storage", "deny").unwrap();
        set_enabled_at(&fx.db, &fx.root, "cc.notes", true).unwrap();
        let err = set(&fx.db, "cc.notes", "k", "v").unwrap_err();
        assert!(err.contains("not been granted `storage`"), "got: {err}");
    }

    #[test]
    fn one_extension_cannot_read_anothers_rows() {
        let fx = fixture("isolation");
        install(&fx, "cc.alpha", r#""storage""#);
        install(&fx, "cc.beta", r#""storage""#);
        allow_storage(&fx, "cc.alpha");
        allow_storage(&fx, "cc.beta");

        set(&fx.db, "cc.alpha", "secret", "alpha-only").unwrap();
        assert_eq!(get(&fx.db, "cc.beta", "secret").unwrap(), None);
        assert!(keys(&fx.db, "cc.beta").unwrap().is_empty());
        // Same key name in both drawers does not collide.
        set(&fx.db, "cc.beta", "secret", "beta-only").unwrap();
        assert_eq!(get(&fx.db, "cc.alpha", "secret").unwrap().as_deref(), Some("alpha-only"));
        assert_eq!(get(&fx.db, "cc.beta", "secret").unwrap().as_deref(), Some("beta-only"));
    }

    #[test]
    fn quota_rejects_without_clobbering_the_old_value() {
        let fx = fixture("quota");
        install(&fx, "cc.notes", r#""storage""#);
        allow_storage(&fx, "cc.notes");
        set(&fx.db, "cc.notes", "keep", "original").unwrap();

        let too_big = "x".repeat(MAX_VALUE_BYTES + 1);
        let err = set(&fx.db, "cc.notes", "keep", &too_big).unwrap_err();
        assert!(err.contains("over the"), "got: {err}");
        assert_eq!(
            get(&fx.db, "cc.notes", "keep").unwrap().as_deref(),
            Some("original"),
            "a refused write must not damage the stored value"
        );

        let long_key = "k".repeat(MAX_KEY_BYTES + 1);
        assert!(set(&fx.db, "cc.notes", &long_key, "v").unwrap_err().contains("over the"));

        // Fill the key budget one by one; the next one has to be refused.
        for i in 0..MAX_KEYS - 1 {
            let k = format!("k{i}");
            set(&fx.db, "cc.notes", &k, "v").unwrap();
        }
        let err = set(&fx.db, "cc.notes", "overflow", "v").unwrap_err();
        assert!(err.contains("key limit"), "got: {err}");
    }

    #[test]
    fn a_rewrite_only_pays_the_difference() {
        let fx = fixture("rewrite");
        install(&fx, "cc.notes", r#""storage""#);
        allow_storage(&fx, "cc.notes");
        let big = "y".repeat(MAX_VALUE_BYTES - 4);
        set(&fx.db, "cc.notes", "a", &big).unwrap();
        // Same key, same size: total stays the same, so it must succeed.
        set(&fx.db, "cc.notes", "a", &big).unwrap();
        let (count, bytes) = usage(&fx.db, "cc.notes").unwrap();
        assert_eq!(count, 1, "a rewrite adds no key");
        assert!(bytes <= MAX_TOTAL_BYTES);
    }

    #[test]
    fn control_characters_in_keys_are_refused() {
        let fx = fixture("ctrl");
        install(&fx, "cc.notes", r#""storage""#);
        allow_storage(&fx, "cc.notes");
        assert!(set(&fx.db, "cc.notes", "a\u{0}b", "v").unwrap_err().contains("control"));
        assert!(set(&fx.db, "cc.notes", "带\n换行", "v").unwrap_err().contains("control"));
    }
}
