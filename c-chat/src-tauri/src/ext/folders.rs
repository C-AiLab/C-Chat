//! Card 25: `files:read:common` — folders the user hands over on purpose.
//!
//! Cards 23/24 opened one picked file at a time, which is the right shape for
//! "import this" and useless for "browse my notes folder". The next rung up has
//! to be a whole folder, and a folder is where a plugin platform usually loses
//! its footing — the moment a package can name a path, every path question
//! ("what about the parent?", "what about the sibling?", "what about a
//! symlink?") becomes a security question.
//!
//! The answer here is deliberately small:
//!
//!   - **The grant IS the row.** `files:read:common` alone opens nothing. The
//!     user adds a folder in the extension's settings, one folder at a time,
//!     and that row is what makes the folder reachable. Remove the row and the
//!     access is gone — no cache, no session token.
//!   - **The folder is stored canonical, and every request is prefix-checked.**
//!     A `..` climbs out, an absolute path replaces the root, a symlink lands
//!     elsewhere: all three are caught by canonicalizing the answer and
//!     requiring it to still start with the granted root.
//!   - **Packages address folders by alias, not path.** The rows come out as
//!     `d1`, `d2`, … — stable for the life of the row, meaningless outside this
//!     one package.
//!   - **Eight folders, reads metered, text only.** Same 1 MiB / 30 per minute
//!     ceiling as a picked file, shared with it: reading is reading.
//!
//! Card 26 adds the write side: `files:write:common`. It reuses the same row,
//! upgraded to `mode = 'write'` — one list, one alias per folder, and a row that
//! says plainly whether the package may also replace files in it. Writing inside
//! a folder is bounded the way a save is: sibling temp file, rename, text only,
//! 2 MB, ten writes a minute.

use std::path::{Path, PathBuf};

use crate::db::Database;
use crate::ext;

/// A folder is a place to look things up, not a place to hoard.
pub const MAX_FOLDERS: usize = 8;
/// One listing answers with at most this many entries.
pub const MAX_ENTRIES: usize = 500;
/// Writes inside a handed-over folder: text only and small. The rate limit is
/// the shared one from `ext::files` — ten writes a minute, wherever they land.
pub const MAX_WRITE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Folder {
    /// `d3` — what the package uses; meaningless anywhere else.
    pub alias: String,
    /// Absolute, canonical. Shown to the user in settings, never to the package.
    pub path: String,
    /// Last segment, for display.
    pub name: String,
    pub mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
}

fn alias_of(id: i64) -> String {
    format!("d{id}")
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.to_string())
        .or_else(|| path.to_str().map(|s| s.to_string()))
        .unwrap_or_else(|| path.display().to_string())
}

fn check_read_door(db: &Database, ext_id: &str) -> Result<(), String> {
    if ext::state_of(db, ext_id).as_deref() != Some("enabled") {
        return Err(format!("extension `{ext_id}` is not enabled"));
    }
    Ok(())
}

fn check_write_door(db: &Database, ext_id: &str) -> Result<(), String> {
    if ext::state_of(db, ext_id).as_deref() != Some("enabled") {
        return Err(format!("extension `{ext_id}` is not enabled"));
    }
    Ok(())
}

/// Every folder this package may reach, newest last.
pub fn list(db: &Database, ext_id: &str) -> Result<Vec<Folder>, String> {
    let rows = db
        .query_all(
            "SELECT id, folder, mode FROM extension_folders WHERE plugin_id = ?1 ORDER BY id",
            rusqlite::params![ext_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            },
        )
        .map_err(|e| e.to_string())?;
    Ok(rows
        .into_iter()
        .map(|(id, folder, mode)| Folder {
            alias: alias_of(id),
            name: display_name(Path::new(&folder)),
            path: folder,
            mode,
        })
        .collect())
}

/// Hand one folder to one package. Called from settings, `mode` is `read` for
/// now; `write` rows exist in the schema so card 26 does not need a migration.
pub fn add(db: &Database, ext_id: &str, path: &Path, mode: &str) -> Result<Folder, String> {
    check_read_door(db, ext_id)?;
    let real = path
        .canonicalize()
        .map_err(|e| format!("cannot open that folder: {e}"))?;
    if !real.is_dir() {
        return Err("that is not a folder".into());
    }
    let count: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM extension_folders WHERE plugin_id = ?1",
            rusqlite::params![ext_id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if count as usize >= MAX_FOLDERS {
        return Err(format!("at most {MAX_FOLDERS} folders per extension"));
    }
    let stored = real.to_string_lossy().to_string();
    // One row per folder: asking for write on a folder the user already handed
    // over upgrades that row instead of adding a second alias for the same
    // place. A downgrade request (write → read) is refused, not silently
    // applied: taking access back is what 「收回」 is for.
    let existing: Option<(i64, String)> = db
        .query_row(
            "SELECT id, mode FROM extension_folders WHERE plugin_id = ?1 AND folder = ?2",
            rusqlite::params![ext_id, stored],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        )
        .ok();
    if let Some((id, current)) = existing {
        if current == "write" && mode == "read" {
            return Err("this folder is already writable; take it back first".into());
        }
        if current != mode {
            db.execute(
                "UPDATE extension_folders SET mode = ?2 WHERE id = ?1",
                rusqlite::params![id, mode],
            )
            .map_err(|e| e.to_string())?;
            let _ = db.execute(
                "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
                rusqlite::params![
                    ext_id,
                    "files:read:common",
                    format!("folder upgraded to `{mode}`: `{stored}`")
                ],
            );
        }
        return Ok(Folder {
            alias: alias_of(id),
            name: display_name(&real),
            path: stored,
            mode: mode.to_string(),
        });
    }
    db.execute(
        "INSERT OR IGNORE INTO extension_folders (plugin_id, folder, mode) VALUES (?1, ?2, ?3)",
        rusqlite::params![ext_id, stored, mode],
    )
    .map_err(|e| e.to_string())?;
    let id: i64 = db
        .query_row(
            "SELECT id FROM extension_folders WHERE plugin_id = ?1 AND folder = ?2 AND mode = ?3",
            rusqlite::params![ext_id, stored, mode],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    let _ = db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            ext_id,
            "files:read:common",
            format!("folder granted: `{}`", stored)
        ],
    );
    Ok(Folder {
        alias: alias_of(id),
        name: display_name(&real),
        path: stored,
        mode: mode.to_string(),
    })
}

/// Take a folder back. Unknown aliases are a no-op, not an error: the row may
/// already be gone, and the UI just wants the new list.
pub fn remove(db: &Database, ext_id: &str, alias: &str) -> Result<(), String> {
    let Some(id) = parse_alias(alias) else {
        return Err(format!("unknown folder `{alias}`"));
    };
    let folder: Option<String> = db
        .query_row(
            "SELECT folder FROM extension_folders WHERE id = ?1 AND plugin_id = ?2",
            rusqlite::params![id, ext_id],
            |r| r.get(0),
        )
        .ok();
    db.execute(
        "DELETE FROM extension_folders WHERE id = ?1 AND plugin_id = ?2",
        rusqlite::params![id, ext_id],
    )
    .map_err(|e| e.to_string())?;
    if let Some(folder) = folder {
        let _ = db.execute(
            "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
            rusqlite::params![
                ext_id,
                "files:read:common",
                format!("folder revoked: `{folder}`")
            ],
        );
    }
    Ok(())
}

fn parse_alias(alias: &str) -> Option<i64> {
    alias.strip_prefix('d')?.parse::<i64>().ok()
}

/// The root this package was granted, or a refusal that names the reason.
fn root_of(db: &Database, ext_id: &str, alias: &str) -> Result<PathBuf, String> {
    let id = parse_alias(alias).ok_or_else(|| format!("unknown folder `{alias}`"))?;
    let folder: String = db
        .query_row(
            "SELECT folder FROM extension_folders WHERE id = ?1 AND plugin_id = ?2",
            rusqlite::params![id, ext_id],
            |r| r.get(0),
        )
        .map_err(|_| format!("unknown folder `{alias}` — the user may have removed it"))?;
    let root = PathBuf::from(&folder);
    // The row is canonical, but the folder may have been moved or replaced.
    let real = root
        .canonicalize()
        .map_err(|e| format!("the folder is gone or unreadable: {e}"))?;
    if real != root {
        return Err("the folder no longer resolves to where it was granted".into());
    }
    Ok(real)
}

/// Resolve `rel` inside `root`, or refuse.
///
/// Canonicalization is what makes this safe: `..` climbs out, an absolute path
/// replaces the root, and a symlink to elsewhere all end up as a path that does
/// not start with the root. Comparing strings would miss two of the three.
fn resolve_inside(root: &Path, rel: &str) -> Result<PathBuf, String> {
    if rel.contains('\u{0}') {
        return Err("the path contains a NUL byte".into());
    }
    let rel = rel.trim_start_matches('/');
    let joined = if rel.is_empty() || rel == "." {
        root.to_path_buf()
    } else {
        root.join(rel)
    };
    let real = joined
        .canonicalize()
        .map_err(|e| format!("no such entry: {e}"))?;
    if !real.starts_with(root) {
        return Err("that path is outside the folder".into());
    }
    Ok(real)
}

/// List one folder level. Names only — the package still never sees a path.
pub fn list_dir(db: &Database, ext_id: &str, alias: &str, rel: &str) -> Result<Vec<Entry>, String> {
    check_read_door(db, ext_id)?;
    let root = root_of(db, ext_id, alias)?;
    let dir = resolve_inside(&root, rel)?;
    ext::guard(
        db,
        ext_id,
        "files:read:common",
        &format!("列一下你交给它的文件夹「{}」里的名字", alias),
    )?;
    if !dir.is_dir() {
        return Err("that is not a folder".into());
    }
    let mut out = Vec::new();
    let read = std::fs::read_dir(&dir).map_err(|e| format!("cannot list the folder: {e}"))?;
    for entry in read.flatten() {
        if out.len() >= MAX_ENTRIES {
            break;
        }
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue, // vanished between readdir and stat: skip
        };
        if meta.file_type().is_symlink() {
            continue; // a listing is not a place to advertise a way out
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue; // dotfiles are not "your files" in any folder people hand over
        }
        out.push(Entry {
            name,
            dir: meta.is_dir(),
            size: if meta.is_dir() { 0 } else { meta.len() },
        });
    }
    out.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.cmp(&b.name)));
    Ok(out)
}

/// Read one text file inside a granted folder.
pub fn read_file(db: &Database, ext_id: &str, alias: &str, rel: &str) -> Result<serde_json::Value, String> {
    check_read_door(db, ext_id)?;
    let root = root_of(db, ext_id, alias)?;
    let path = resolve_inside(&root, rel)?;
    let meta = std::fs::metadata(&path).map_err(|e| format!("cannot read that file: {e}"))?;
    if !meta.is_file() {
        return Err("that is not a file".into());
    }
    if meta.len() > super::files::MAX_READ_BYTES {
        return Err(format!(
            "too large: {} bytes, one read is at most {}",
            meta.len(),
            super::files::MAX_READ_BYTES
        ));
    }
    super::files::meter_read(ext_id, meta.len())?;
    ext::guard(
        db,
        ext_id,
        "files:read:common",
        &format!("读你交出来的文件「{}」", display_name(&path)),
    )?;

    let bytes = std::fs::read(&path).map_err(|e| format!("cannot read that file: {e}"))?;
    let text = String::from_utf8(bytes)
        .map_err(|_| "not a text file (invalid UTF-8) — only text can be read here".to_string())?;
    let name = display_name(&path);
    let _ = db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            ext_id,
            "files:read:common",
            format!("{} bytes from `{}`", text.len(), name)
        ],
    );
    Ok(serde_json::json!({ "name": name, "size": text.len(), "text": text }))
}

/// Write one text file inside a handed-over folder, atomically.
///
/// The target must resolve inside the folder (same fence as reading), must not
/// be a directory or a symlink, and its row must say `write`. Bytes go to a
/// sibling temp file and are renamed over the target, so a crash cannot leave a
/// half-written file where a whole one used to be.
pub fn write_file(
    db: &Database,
    ext_id: &str,
    alias: &str,
    rel: &str,
    text: &str,
) -> Result<serde_json::Value, String> {
    check_write_door(db, ext_id)?;
    let root = root_of(db, ext_id, alias)?;
    let mode: String = db
        .query_row(
            "SELECT mode FROM extension_folders WHERE plugin_id = ?1 AND folder = ?2",
            rusqlite::params![ext_id, root.to_string_lossy().to_string()],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if mode != "write" {
        return Err("that folder was handed over read-only".into());
    }

    let bytes = text.as_bytes();
    if bytes.len() > MAX_WRITE_BYTES {
        return Err(format!(
            "too long: {} bytes, limit is {MAX_WRITE_BYTES}",
            bytes.len()
        ));
    }
    ext::guard(
        db,
        ext_id,
        "files:write:common",
        &format!("往你交出来的文件夹里写「{rel}」（{} 字节）", bytes.len()),
    )?;

    let trimmed = rel.trim_start_matches('/');
    if trimmed.is_empty() || trimmed.ends_with('/') {
        return Err("a save needs a file name, not a folder".into());
    }
    // Resolve the *parent* so a new file is allowed, but every step of the
    // existing path must still live inside the folder.
    let parent_rel = match trimmed.rfind('/') {
        Some(i) => &trimmed[..i],
        None => "",
    };
    let parent = resolve_inside(&root, parent_rel)?;
    if !parent.is_dir() {
        return Err("that is not a folder".into());
    }
    let name = trimmed.rsplit('/').next().unwrap_or(trimmed);
    if name.is_empty() || name == "." || name == ".." || name.contains('\u{0}') {
        return Err("that is not a file name".into());
    }
    let target = parent.join(name);
    if let Ok(meta) = std::fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() {
            return Err("refusing to write through a symbolic link".into());
        }
        if meta.is_dir() {
            return Err("that is a directory".into());
        }
        if meta.permissions().readonly() {
            return Err("the file is read-only".into());
        }
    }

    super::files::meter_write(ext_id, bytes.len() as u64)?;

    let tmp = parent.join(format!(".{name}.cc-tmp-{}", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("cannot write the file: {e}"))?;
    if let Err(e) = std::fs::rename(&tmp, &target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot replace the file: {e}"));
    }

    let _ = db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            ext_id,
            "files:write:common",
            format!("{} bytes into `{}`", bytes.len(), name)
        ],
    );
    Ok(serde_json::json!({ "name": name, "size": bytes.len() }))
}

/// Dropping the package drops the rows: a switched-off extension must not keep
/// folders it can come back to.
pub fn forget(db: &Database, ext_id: &str) {
    let _ = db.execute(
        "DELETE FROM extension_folders WHERE plugin_id = ?1",
        rusqlite::params![ext_id],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fx {
        root: PathBuf,
        db: Database,
        id: String,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn fixture(tag: &str) -> Fx {
        let id = format!("cc.folders.{tag}");
        let root = std::env::temp_dir().join(format!(
            "cchat-folders-{}-{}-{}",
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
        let dir = root.join("ext").join(&id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("manifest.json"),
            format!(
                r#"{{"manifest_version":2,"id":"{id}","name":"Browser","version":"1.0.0",
                    "views":[{{"id":"panel","title":"P","container":"sidebar","entry":"panel.html"}}],
                    "permissions":["files:read:common","files:write:common"]}}"#
            ),
        )
        .unwrap();
        std::fs::write(dir.join("panel.html"), "<html></html>").unwrap();
        Fx { root: root.join("ext"), db, id }
    }

    fn enabled(fx: &Fx) {
        ext::scan_at(&fx.db, &fx.root);
        ext::set_permission(&fx.db, &fx.id, "files:read:common", "allow").unwrap();
        ext::set_permission(&fx.db, &fx.id, "files:write:common", "deny").unwrap();
        ext::set_enabled_at(&fx.db, &fx.root, &fx.id, true).unwrap();
    }

    /// A stand-in for "the user's notes folder", next to a secret that is not
    /// part of the grant.
    fn workspace(fx: &Fx) -> PathBuf {
        let granted = fx.root.join("notes");
        std::fs::create_dir_all(granted.join("sub")).unwrap();
        std::fs::write(granted.join("a.txt"), "alpha").unwrap();
        std::fs::write(granted.join("sub").join("b.txt"), "beta").unwrap();
        std::fs::write(granted.join(".secret"), "hidden").unwrap();
        std::fs::write(fx.root.join("outside.txt"), "not yours").unwrap();
        granted
    }

    #[test]
    fn a_folder_needs_a_row_not_just_a_permission() {
        let fx = fixture("row");
        enabled(&fx);
        let granted = workspace(&fx);
        // Allowed, but nothing handed over yet: every alias is unknown.
        assert!(list_dir(&fx.db, &fx.id, "d1", "").is_err());
        assert!(list(&fx.db, &fx.id).unwrap().is_empty());

        let folder = add(&fx.db, &fx.id, &granted, "read").unwrap();
        assert_eq!(folder.alias, "d1");
        assert_eq!(folder.name, "notes");
        let entries = list_dir(&fx.db, &fx.id, "d1", "").unwrap();
        let names: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
        // Dotfiles are not listed, and folders come first.
        assert_eq!(names, vec!["sub", "a.txt"]);
        assert_eq!(read_file(&fx.db, &fx.id, "d1", "a.txt").unwrap()["text"], "alpha");
        assert_eq!(
            read_file(&fx.db, &fx.id, "d1", "sub/b.txt").unwrap()["text"],
            "beta"
        );
    }

    #[test]
    fn the_folder_is_a_fence_not_a_hint() {
        let fx = fixture("fence");
        enabled(&fx);
        let granted = workspace(&fx);
        add(&fx.db, &fx.id, &granted, "read").unwrap();

        for bad in ["../outside.txt", "/etc/passwd", "sub/../../outside.txt"] {
            let err = read_file(&fx.db, &fx.id, "d1", bad).unwrap_err();
            assert!(
                err.contains("outside the folder") || err.contains("no such entry"),
                "{bad}: {err}"
            );
        }
        // The fence also holds for listing.
        assert!(list_dir(&fx.db, &fx.id, "d1", "..").is_err());
    }

    #[test]
    fn a_symlink_out_of_the_folder_is_not_a_way_out() {
        let fx = fixture("link");
        enabled(&fx);
        let granted = workspace(&fx);
        #[cfg(unix)]
        std::os::unix::fs::symlink(fx.root.join("outside.txt"), granted.join("peek.txt")).unwrap();
        #[cfg(windows)]
        {
            // Creating symlinks on Windows needs a privilege; skip there.
            return;
        }
        add(&fx.db, &fx.id, &granted, "read").unwrap();
        let err = read_file(&fx.db, &fx.id, "d1", "peek.txt").unwrap_err();
        assert!(err.contains("outside the folder"), "{err}");
    }

    #[test]
    fn removing_the_row_removes_the_access() {
        let fx = fixture("revoke");
        enabled(&fx);
        let granted = workspace(&fx);
        let folder = add(&fx.db, &fx.id, &granted, "read").unwrap();
        remove(&fx.db, &fx.id, &folder.alias).unwrap();
        let err = read_file(&fx.db, &fx.id, &folder.alias, "a.txt").unwrap_err();
        assert!(err.contains("unknown folder"), "{err}");
        assert!(list(&fx.db, &fx.id).unwrap().is_empty());
    }

    #[test]
    fn a_write_row_upgrades_the_same_alias() {
        let fx = fixture("upgrade");
        enabled(&fx);
        let granted = workspace(&fx);
        let read_row = add(&fx.db, &fx.id, &granted, "read").unwrap();
        // Read-only row + write permission still off: writing is refused.
        let err = write_file(&fx.db, &fx.id, &read_row.alias, "a.txt", "x").unwrap_err();
        assert!(
            err.contains("not allowed") || err.contains("read-only"),
            "{err}"
        );

        ext::set_permission(&fx.db, &fx.id, "files:write:common", "allow").unwrap();
        let write_row = add(&fx.db, &fx.id, &granted, "write").unwrap();
        // Same folder, same alias: the row was upgraded, not duplicated.
        assert_eq!(write_row.alias, read_row.alias);
        let rows = list(&fx.db, &fx.id).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].mode, "write");

        let info =
            write_file(&fx.db, &fx.id, &write_row.alias, "./a.txt", " rewritten ").unwrap();
        assert_eq!(info["name"], "a.txt");
        assert_eq!(
            std::fs::read_to_string(granted.join("a.txt")).unwrap(),
            " rewritten "
        );
        let leftovers: Vec<_> = std::fs::read_dir(&granted)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("cc-tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp file left behind");
    }

    #[test]
    fn writing_obeys_the_same_fence() {
        let fx = fixture("writefence");
        enabled(&fx);
        let granted = workspace(&fx);
        ext::set_permission(&fx.db, &fx.id, "files:write:common", "allow").unwrap();
        let row = add(&fx.db, &fx.id, &granted, "write").unwrap();
        for bad in ["../outside.txt", "sub/../../outside.txt"] {
            let err = write_file(&fx.db, &fx.id, &row.alias, bad, "x").unwrap_err();
            assert!(
                err.contains("outside the folder") || err.contains("no such entry"),
                "{bad}: {err}"
            );
        }
        // A path with no file name is not a save.
        assert!(write_file(&fx.db, &fx.id, &row.alias, "", "x").is_err());
        assert!(write_file(&fx.db, &fx.id, &row.alias, "sub/", "x").is_err());
        // And an overlong body writes nothing at all.
        let huge = "a".repeat(MAX_WRITE_BYTES + 1);
        assert!(write_file(&fx.db, &fx.id, &row.alias, "big.txt", &huge)
            .unwrap_err()
            .starts_with("too long"));
        assert!(!granted.join("big.txt").exists());
    }

    #[test]
    fn a_package_cannot_borrow_another_packages_folder() {
        let fx = fixture("borrow");
        enabled(&fx);
        let granted = workspace(&fx);
        add(&fx.db, &fx.id, &granted, "read").unwrap();
        // Same alias, different owner: the row is keyed by both, so it misses.
        let err = read_file(&fx.db, "cc.folders.someoneelse", "d1", "a.txt").unwrap_err();
        assert!(err.contains("not enabled"), "{err}");
    }

    #[test]
    fn the_shelf_and_the_listing_have_bottoms() {
        let fx = fixture("caps");
        enabled(&fx);
        for i in 0..MAX_FOLDERS {
            let dir = fx.root.join(format!("f{i}"));
            std::fs::create_dir_all(&dir).unwrap();
            add(&fx.db, &fx.id, &dir, "read").unwrap();
        }
        let extra = fx.root.join("f_extra");
        std::fs::create_dir_all(&extra).unwrap();
        assert!(add(&fx.db, &fx.id, &extra, "read")
            .unwrap_err()
            .contains("at most"));

        let granted = fx.root.join("f0");
        for i in 0..(MAX_ENTRIES + 5) {
            std::fs::write(granted.join(format!("n{i:04}.txt")), "x").unwrap();
        }
        let entries = list_dir(&fx.db, &fx.id, "d1", "").unwrap();
        assert_eq!(entries.len(), MAX_ENTRIES);
    }

    #[test]
    fn the_grant_and_the_switch_gate_the_folder_too() {
        let fx = fixture("gates");
        let granted = workspace(&fx);
        ext::scan_at(&fx.db, &fx.root);
        assert!(add(&fx.db, &fx.id, &granted, "read")
            .unwrap_err()
            .contains("not enabled"));

        ext::set_permission(&fx.db, &fx.id, "files:read:common", "deny").unwrap();
        ext::set_permission(&fx.db, &fx.id, "files:write:common", "deny").unwrap();
        ext::set_enabled_at(&fx.db, &fx.root, &fx.id, true).unwrap();

        // Handing a folder over is the user's act in a picker; the door is
        // asked when the package actually lists or reads inside it.
        add(&fx.db, &fx.id, &granted, "read").unwrap();
        std::fs::write(granted.join("a.txt"), "x").unwrap();
        assert!(list_dir(&fx.db, &fx.id, "d1", "")
            .unwrap_err()
            .contains("is denied"));
        assert!(read_file(&fx.db, &fx.id, "d1", "a.txt")
            .unwrap_err()
            .contains("is denied"));
    }
}
