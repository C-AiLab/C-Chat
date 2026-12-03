//! Cards 23 and 24: the files door — `files:read:picked` and `files:write:picked`.
//!
//! "A folder on disk" is the largest thing a package can reach for, so the v2
//! design never hands one over. What a package gets here is a **handle**: the
//! user picks a file in a native dialog, the host keeps the path, and the
//! package is told only a name and a size. Three consequences, all deliberate:
//!
//!   - **The package never learns the path.** No directory listing, no "read
//!     the file next to the one I was given", no way to remember a location and
//!     come back to it later.
//!   - **The pick is the permission.** `files:read:picked` is a plain door (the
//!     user can refuse it up front), but even when allowed, nothing is readable
//!     until a human points at one file in a dialog.
//!   - **Handles die with the package.** Switching the package off, unloading
//!     it, or restarting the app drops every handle. Re-reading costs a new
//!     dialog, which is exactly the friction we want on a repeated read.
//!
//! Text only, ≤ 1 MiB per read. A package that wants images and archives can
//! ask for that door later; it will need its own card and its own limits.
//!
//! Card 24 adds the other direction: `files:write:picked`. The user picks the
//! **destination** in a save dialog (so the operating system itself asks before
//! anything is overwritten), the host writes the text, and the package is told
//! how many bytes landed. Writing is graded exactly like reading here — one
//! file the user named — but the meters are separate: reading a page and
//! overwriting a file are different favours to ask for twice.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use crate::db::Database;
use crate::ext;

/// One read is a page of text, not a disk image.
pub const MAX_READ_BYTES: u64 = 1024 * 1024;
/// Handles per package. A dialog per handle means a user who really picked 17
/// files deserves a "no".
pub const MAX_HANDLES: usize = 16;
/// Reads per minute per package, and the byte ceiling that goes with them.
pub const MAX_READS_PER_MIN: usize = 30;
pub const MAX_BYTES_PER_MIN: u64 = 8 * 1024 * 1024;
/// A picked file's size is checked before the dialog closes, so a 4 GB video
/// is refused with a sentence instead of a hang.
pub const MAX_PICK_BYTES: u64 = 64 * 1024 * 1024;
/// One save writes a page of text, not a database dump.
pub const MAX_WRITE_BYTES: usize = 2 * 1024 * 1024;
/// Saves per minute per package. Lower than reads: a stray save can destroy a
/// file, a stray read cannot.
pub const MAX_WRITES_PER_MIN: usize = 10;

#[derive(Debug, Clone)]
pub struct Picked {
    pub handle: String,
    pub name: String,
    pub size: u64,
    path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReadOut {
    pub name: String,
    pub size: u64,
    pub text: String,
}

#[derive(Default)]
struct Shelf {
    seq: u64,
    by_handle: HashMap<String, Picked>,
}

struct Meter {
    recent: Vec<(Instant, u64)>,
}

fn shelves() -> MutexGuard<'static, HashMap<String, Shelf>> {
    static S: OnceLock<Mutex<HashMap<String, Shelf>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn meters() -> MutexGuard<'static, HashMap<String, Meter>> {
    static M: OnceLock<Mutex<HashMap<String, Meter>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

pub fn forget(ext_id: &str) {
    shelves().remove(ext_id);
    meters().remove(ext_id);
    write_meters().remove(ext_id);
}

pub fn forget_all() {
    shelves().clear();
    meters().clear();
    write_meters().clear();
}

pub fn check_door(db: &Database, ext_id: &str) -> Result<(), String> {
    if ext::state_of(db, ext_id).as_deref() != Some("enabled") {
        return Err(format!("extension `{ext_id}` is not enabled"));
    }
    Ok(())
}

/// What the view is allowed to know about a picked file.
fn describe(picked: &Picked) -> serde_json::Value {
    serde_json::json!({
        "handle": picked.handle,
        "name": picked.name,
        "size": picked.size,
    })
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.chars().take(120).collect())
        .unwrap_or_else(|| "file".to_string())
}

/// Record a file the user just picked. `path` comes from the host's dialog, not
/// from the view — that is the whole point of this door.
pub fn pick(db: &Database, ext_id: &str, path: &Path) -> Result<serde_json::Value, String> {
    check_door(db, ext_id)?;
    // Canonicalize once, here: later reads compare against this, so a symlink
    // swapped underneath cannot point the handle somewhere else.
    let real = path
        .canonicalize()
        .map_err(|e| format!("cannot open the picked file: {e}"))?;
    let meta = std::fs::metadata(&real).map_err(|e| format!("cannot read the picked file: {e}"))?;
    if !meta.is_file() {
        return Err("that is not a file".into());
    }
    if meta.len() > MAX_PICK_BYTES {
        return Err(format!(
            "too large: {} bytes, limit is {MAX_PICK_BYTES}",
            meta.len()
        ));
    }

    let mut shelves = shelves();
    let shelf = shelves.entry(ext_id.to_string()).or_default();
    if shelf.by_handle.len() >= MAX_HANDLES {
        return Err(format!(
            "too many picked files at once: {MAX_HANDLES}. Switch the extension off and on to start over."
        ));
    }
    shelf.seq += 1;
    let picked = Picked {
        handle: format!("f{}", shelf.seq),
        name: file_name(&real),
        size: meta.len(),
        path: real,
    };
    let body = describe(&picked);
    shelf.by_handle.insert(picked.handle.clone(), picked);
    Ok(body)
}

/// The file behind a handle, for the one caller that may use it as bytes rather
/// than text: sending it as a picture. The path never leaves the host.
pub(crate) fn path_of(
    ext_id: &str,
    handle: &str,
) -> Result<(PathBuf, String, u64), String> {
    let shelves = shelves();
    let shelf = shelves.get(ext_id).ok_or("no files were picked")?;
    let picked = shelf
        .by_handle
        .get(handle)
        .ok_or_else(|| format!("unknown handle `{handle}`"))?;
    let meta = std::fs::metadata(&picked.path)
        .map_err(|_| "that file is no longer there; pick it again".to_string())?;
    if !meta.is_file() {
        return Err("that file is no longer there; pick it again".into());
    }
    Ok((picked.path.clone(), picked.name.clone(), meta.len()))
}

/// Shared read meter. `ext::folders` spends from the same minute as a picked
/// file: reading is reading, wherever the bytes came from.
pub(crate) fn meter_read(ext_id: &str, bytes: u64) -> Result<(), String> {
    mint_read(ext_id, bytes)
}

fn mint_read(ext_id: &str, bytes: u64) -> Result<(), String> {
    let now = Instant::now();
    let mut meters = meters();
    let m = meters_guard(&mut meters, ext_id);
    m.recent
        .retain(|(at, _)| now.duration_since(*at) < Duration::from_secs(60));
    if m.recent.len() >= MAX_READS_PER_MIN {
        return Err(format!("rate limit: {MAX_READS_PER_MIN} reads per minute"));
    }
    let total: u64 = m.recent.iter().map(|(_, b)| *b).sum();
    if total + bytes > MAX_BYTES_PER_MIN {
        return Err(format!("rate limit: {MAX_BYTES_PER_MIN} bytes per minute"));
    }
    m.recent.push((now, bytes));
    Ok(())
}

/// Shared write meter for `ext::folders`: a save is a save, wherever the
/// destination came from.
pub(crate) fn meter_write(ext_id: &str, bytes: u64) -> Result<(), String> {
    mint_write(ext_id, bytes)
}

fn mint_write(ext_id: &str, bytes: u64) -> Result<(), String> {
    let now = Instant::now();
    let mut meters = write_meters();
    let m = write_meters_guard(&mut meters, ext_id);
    m.recent
        .retain(|(at, _)| now.duration_since(*at) < Duration::from_secs(60));
    if m.recent.len() >= MAX_WRITES_PER_MIN {
        return Err(format!("rate limit: {MAX_WRITES_PER_MIN} saves per minute"));
    }
    m.recent.push((now, bytes));
    Ok(())
}

fn write_meters() -> MutexGuard<'static, HashMap<String, Meter>> {
    static M: OnceLock<Mutex<HashMap<String, Meter>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn write_meters_guard<'a>(
    meters: &'a mut HashMap<String, Meter>,
    ext_id: &str,
) -> &'a mut Meter {
    meters.entry(ext_id.to_string()).or_insert_with(|| Meter { recent: Vec::new() })
}

fn meters_guard<'a>(
    meters: &'a mut HashMap<String, Meter>,
    ext_id: &str,
) -> &'a mut Meter {
    meters.entry(ext_id.to_string()).or_insert_with(|| Meter { recent: Vec::new() })
}

/// Read one picked file as text.
pub fn read(db: &Database, ext_id: &str, handle: &str) -> Result<ReadOut, String> {
    check_door(db, ext_id)?;
    let picked = {
        let shelves = shelves();
        shelves
            .get(ext_id)
            .and_then(|s| s.by_handle.get(handle))
            .cloned()
            .ok_or_else(|| format!("unknown handle `{handle}` — pick the file again"))?
    };

    // The file may have grown, shrunk or been replaced since it was picked.
    let meta = std::fs::metadata(&picked.path)
        .map_err(|e| format!("the file is gone or unreadable: {e}"))?;
    if !meta.is_file() {
        return Err("that is no longer a file".into());
    }
    if meta.len() > MAX_READ_BYTES {
        return Err(format!(
            "too large: {} bytes, one read is at most {MAX_READ_BYTES}",
            meta.len()
        ));
    }
    mint_read(ext_id, meta.len())?;
    ext::guard(
        db,
        ext_id,
        "files:read:picked",
        &format!("读你选中的文件「{}」（{} KB）", picked.name, (meta.len() / 1024).max(1)),
    )?;

    let bytes = std::fs::read(&picked.path).map_err(|e| format!("cannot read the file: {e}"))?;
    if bytes.len() as u64 > MAX_READ_BYTES {
        return Err(format!("too large: one read is at most {MAX_READ_BYTES} bytes"));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| "not a text file (invalid UTF-8) — only text can be read here".to_string())?;

    let _ = db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            ext_id,
            "files:read:picked",
            format!("{} bytes from `{}`", text.len(), picked.name)
        ],
    );

    Ok(ReadOut {
        name: picked.name,
        size: text.len() as u64,
        text,
    })
}

/// Card 24: the write door. The destination comes from the host's **save**
/// dialog, so overwriting an existing file is the operating system's question,
/// not ours — the user has already said yes by the time we get here.
pub fn check_write_door(db: &Database, ext_id: &str) -> Result<(), String> {
    if ext::state_of(db, ext_id).as_deref() != Some("enabled") {
        return Err(format!("extension `{ext_id}` is not enabled"));
    }
    Ok(())
}

/// Write `text` to a path the user just chose in a save dialog.
///
/// The bytes go to a sibling temp file first and are then renamed over the
/// destination: a crash mid-write leaves the old file intact rather than a
/// half-written one. Returns what the view may know — name and size, never the
/// path.
pub fn save(db: &Database, ext_id: &str, path: &Path, text: &str) -> Result<serde_json::Value, String> {
    check_write_door(db, ext_id)?;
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
        "files:write:picked",
        &format!(
            "把 {} 字节写进你刚选的文件「{}」",
            bytes.len(),
            file_name(path)
        ),
    )?;
    if path.is_dir() {
        return Err("that is a directory".into());
    }
    let meta = std::fs::symlink_metadata(path);
    if let Ok(m) = &meta {
        if m.file_type().is_symlink() {
            // A symlink would redirect the write somewhere the user did not pick.
            return Err("refusing to write through a symbolic link".into());
        }
        if m.permissions().readonly() {
            return Err("the file is read-only".into());
        }
    }
    mint_write(ext_id, bytes.len() as u64)?;

    let parent = path.parent().ok_or_else(|| "the path has no folder".to_string())?;
    let name = file_name(path);
    let tmp = parent.join(format!(".{}.cc-tmp-{}", name, std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| format!("cannot write the file: {e}"))?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("cannot replace the file: {e}"));
    }

    let _ = db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            ext_id,
            "files:write:picked",
            format!("{} bytes into `{}`", bytes.len(), name)
        ],
    );

    Ok(serde_json::json!({ "name": name, "size": bytes.len() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every test gets its own package id: handles and meters live in process
    /// globals, so sharing an id would let one test wipe another's shelf.
    struct Fx {
        root: PathBuf,
        db: Database,
        id: String,
    }

    impl Drop for Fx {
        fn drop(&mut self) {
            forget(&self.id);
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn fixture(tag: &str) -> Fx {
        let id = format!("cc.files.{tag}");
        let root = std::env::temp_dir().join(format!(
            "cchat-files-{}-{}-{}",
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
                r#"{{"manifest_version":2,"id":"{id}","name":"Reader","version":"1.0.0",
                    "views":[{{"id":"panel","title":"P","container":"sidebar","entry":"panel.html"}}],
                    "permissions":["files:read:picked","files:write:picked"]}}"#
            ),
        )
        .unwrap();
        std::fs::write(dir.join("panel.html"), "<html></html>").unwrap();
        Fx { root: root.join("ext"), db, id }
    }

    fn enabled(fx: &Fx) {
        ext::scan_at(&fx.db, &fx.root);
        ext::set_permission(&fx.db, &fx.id, "files:read:picked", "allow").unwrap();
        ext::set_permission(&fx.db, &fx.id, "files:write:picked", "allow").unwrap();
        ext::set_enabled_at(&fx.db, &fx.root, &fx.id, true).unwrap();
    }

    fn doc(root: &Path, name: &str, body: &str) -> PathBuf {
        let p = root.join(name);
        std::fs::write(&p, body).unwrap();
        p
    }

    #[test]
    fn a_pick_is_a_handle_and_the_path_stays_home() {
        let fx = fixture("handle");
        enabled(&fx);
        let p = doc(&fx.root, "notes.txt", "hello");
        let info = pick(&fx.db, &fx.id, &p).unwrap();
        assert_eq!(info["name"], "notes.txt");
        assert_eq!(info["size"], 5);
        assert_eq!(info["handle"], "f1");
        // The serialized answer must not leak where the file lives.
        let wire = info.to_string();
        assert!(!wire.contains("cchat-files"), "path leaked: {wire}");

        let out = read(&fx.db, &fx.id, "f1").unwrap();
        assert_eq!(out.text, "hello");
        let detail: String = fx
            .db
            .query_row(
                "SELECT detail FROM plugin_audit WHERE action = 'files:read:picked'",
                rusqlite::params![],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(detail, "5 bytes from `notes.txt`");
    }

    #[test]
    fn the_switch_comes_before_the_pick_and_the_grant_before_the_read() {
        let fx = fixture("gates");
        ext::scan_at(&fx.db, &fx.root);
        let p = doc(&fx.root, "a.txt", "x");
        let err = pick(&fx.db, &fx.id, &p).unwrap_err();
        assert!(err.contains("not enabled"), "{err}");

        ext::set_permission(&fx.db, &fx.id, "files:read:picked", "deny").unwrap();
        ext::set_permission(&fx.db, &fx.id, "files:write:picked", "deny").unwrap();
        ext::set_enabled_at(&fx.db, &fx.root, &fx.id, true).unwrap();

        // Picking is the user's own act in a dialog they opened, so the switch
        // is what has to be on — the door is asked when the file is read.
        let picked = pick(&fx.db, &fx.id, &p).unwrap();
        let handle = picked["handle"].as_str().unwrap().to_string();
        assert!(read(&fx.db, &fx.id, &handle)
            .unwrap_err()
            .contains("is denied"));
        assert!(save(&fx.db, &fx.id, &p, "x")
            .unwrap_err()
            .contains("is denied"));
    }

    #[test]
    fn unknown_handles_and_directories_are_refused() {
        let fx = fixture("shape");
        enabled(&fx);
        let err = read(&fx.db, &fx.id, "f99").unwrap_err();
        assert!(err.contains("pick the file again"), "{err}");

        let err = pick(&fx.db, &fx.id, &fx.root).unwrap_err();
        assert!(err.contains("not a file"), "{err}");
    }

    #[test]
    fn only_text_is_text() {
        let fx = fixture("utf8");
        enabled(&fx);
        let p = fx.root.join("blob.bin");
        std::fs::write(&p, [0xff, 0xfe, 0x00, 0x01]).unwrap();
        pick(&fx.db, &fx.id, &p).unwrap();
        let err = read(&fx.db, &fx.id, "f1").unwrap_err();
        assert!(err.contains("not a text file"), "{err}");
    }

    #[test]
    fn handles_are_dropped_with_the_package() {
        let fx = fixture("forget");
        enabled(&fx);
        let p = doc(&fx.root, "b.txt", "bye");
        pick(&fx.db, &fx.id, &p).unwrap();
        forget(&fx.id);
        assert!(read(&fx.db, &fx.id, "f1").is_err());
    }

    #[test]
    fn the_shelf_has_a_bottom() {
        let fx = fixture("shelf");
        enabled(&fx);
        for i in 0..MAX_HANDLES {
            let p = doc(&fx.root, &format!("n{i}.txt"), "x");
            pick(&fx.db, &fx.id, &p).unwrap();
        }
        let p = doc(&fx.root, "extra.txt", "x");
        let err = pick(&fx.db, &fx.id, &p).unwrap_err();
        assert!(err.starts_with("too many picked files"), "{err}");
    }

    #[test]
    fn a_save_lands_and_leaves_no_temp_behind() {
        let fx = fixture("save");
        enabled(&fx);
        let target = fx.root.join("out.txt");
        let info = save(&fx.db, &fx.id, &target, "写了一行\n").unwrap();
        assert_eq!(info["name"], "out.txt");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "写了一行\n");
        // The rename must not leave the scratch file sitting next to it.
        let leftovers: Vec<_> = std::fs::read_dir(&fx.root)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("cc-tmp"))
            .collect();
        assert!(leftovers.is_empty(), "temp file left behind");
        let detail: String = fx
            .db
            .query_row(
                "SELECT detail FROM plugin_audit WHERE action = 'files:write:picked'",
                rusqlite::params![],
                |r| r.get(0),
            )
            .unwrap();
        assert!(detail.ends_with("bytes into `out.txt`"), "{detail}");
    }

    #[test]
    fn a_save_can_replace_an_existing_file() {
        let fx = fixture("replace");
        enabled(&fx);
        let target = doc(&fx.root, "old.txt", "old contents");
        save(&fx.db, &fx.id, &target, "new").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
    }

    #[test]
    fn a_save_refuses_directories_and_overlong_text() {
        let fx = fixture("savegates");
        enabled(&fx);
        assert!(save(&fx.db, &fx.id, &fx.root, "x")
            .unwrap_err()
            .contains("directory"));
        let huge = "a".repeat(MAX_WRITE_BYTES + 1);
        assert!(save(&fx.db, &fx.id, &fx.root.join("big.txt"), &huge)
            .unwrap_err()
            .starts_with("too long"));
        assert!(!fx.root.join("big.txt").exists(), "an overlong save must write nothing");
    }

    #[test]
    fn saves_are_metered_more_tightly_than_reads() {
        let fx = fixture("savemeter");
        enabled(&fx);
        let target = fx.root.join("m.txt");
        for _ in 0..MAX_WRITES_PER_MIN {
            save(&fx.db, &fx.id, &target, "x").unwrap();
        }
        let err = save(&fx.db, &fx.id, &target, "x").unwrap_err();
        assert!(err.starts_with("rate limit"), "{err}");
    }

    #[test]
    fn reads_are_metered() {
        let fx = fixture("meter");
        enabled(&fx);
        let p = doc(&fx.root, "m.txt", "12345");
        pick(&fx.db, &fx.id, &p).unwrap();
        for _ in 0..MAX_READS_PER_MIN {
            read(&fx.db, &fx.id, "f1").unwrap();
        }
        let err = read(&fx.db, &fx.id, "f1").unwrap_err();
        assert!(err.starts_with("rate limit"), "{err}");
    }
}
