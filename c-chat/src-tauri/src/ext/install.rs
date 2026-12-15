//! Package install from a `.zip` (card 7).
//!
//! Until now the only way in was "copy a folder into
//! `<data root>/extensions/`" — a developer affordance, not a user path.
//! This module is the door the user actually walks through, so every rule
//! the rest of the platform relies on has to be enforced *before* a single
//! byte is written:
//!
//!   * **Names are checked, not trusted.** `..`/absolute paths/backslashes/
//!     drive letters/ADS (`a:b`)/`%`/control chars/trailing dots or spaces
//!     (`/cc.probe./` resolves to `cc.probe` on Win32) and device names
//!     (`CON`, `com1.txt`) are refused per member, using the same rules the
//!     asset server and the manifest already enforce.
//!   * **No symlinks, no special files.** A zip is data; zips carry
//!     `lrwxrwxrwx` headers, and an extracted link is the one thing that can
//!     put a package's file outside its own folder.
//!   * **Sizes are capped twice.** Declared header sizes are checked first
//!     (cheap, rejects the obvious bomb), then the bytes actually written are
//!     counted (a lying header cannot beat the second check).
//!   * **The package is validated before it exists.** `manifest.json` must be
//!     at the top (or exactly one wrapper folder down), must parse, and every
//!     declared view/logic entry must be present in the archive. A package
//!     that fails here leaves nothing behind.
//!   * **Atomic landing.** Extract into `<root>/.staging-…` (a dot folder,
//!     invisible to the scanner), then rename into `<root>/<id>`.
//!   * **Content fingerprint.** The SHA-256 of every file is recorded at
//!     install time; a later rescan that finds different bytes says so next
//!     to the extension. A swapped payload is not silent.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::db::Database;

use super::manifest::{Manifest, MANIFEST_FILE};

// ---------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------

/// Caps for one install. Tests shrink these instead of building 64 MiB zips.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_entries: usize,
    pub max_total_bytes: u64,
    pub max_file_bytes: u64,
}

pub const DEFAULT_LIMITS: Limits = Limits {
    max_entries: 4096,
    max_total_bytes: 64 * 1024 * 1024,
    max_file_bytes: 16 * 1024 * 1024,
};

/// A manifest is a small JSON file; 256 KiB is already someone showing off.
/// Shared with the CLI validator (card 20): one cap, two readers.
pub const MAX_MANIFEST_BYTES: u64 = 256 * 1024;
/// Longest relative member path we are willing to create.
const MAX_REL_PATH_BYTES: usize = 512;
/// Windows refuses longer single names; keep it a rule, not an error at write.
const MAX_SEGMENT_BYTES: usize = 255;

/// Sent back to the UI so it can offer "install anyway" instead of matching
/// on prose.
pub const ERR_ALREADY_INSTALLED: &str = "ALREADY_INSTALLED";

#[derive(Debug, Clone, Serialize)]
pub struct Installed {
    pub id: String,
    pub name: String,
    pub files: usize,
    pub bytes: u64,
    pub replaced: bool,
}

// ---------------------------------------------------------------------------
// Member names
// ---------------------------------------------------------------------------

fn is_reserved_segment(seg: &str) -> bool {
    let base = seg.split('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        base.as_str(),
        "con" | "prn" | "aux" | "nul"
    ) || (base.len() == 4
        && (base.starts_with("com") || base.starts_with("lpt"))
        && base.as_bytes()[3].is_ascii_digit()
        && base.as_bytes()[3] != b'0')
}

/// macOS archive junk that every Finder-made zip carries. Skipped rather than
/// refused: it is noise the user did not put there on purpose.
fn is_junk(path: &str) -> bool {
    let mut segs = path.split('/');
    if segs.next() == Some("__MACOSX") {
        return true;
    }
    path.rsplit('/').next() == Some(".DS_Store")
}

/// Validate one archive member name and return a package-relative path.
fn normalize_member(raw: &str) -> Result<(String, bool), String> {
    let fail = |why: &str| Err(format!("unsafe entry `{raw}`: {why}"));

    if raw.is_empty() {
        return Err("zip contains an entry with an empty name".into());
    }
    let is_dir = raw.ends_with('/');
    if raw.contains('\\') {
        return fail("contains a backslash (Windows path separator smuggled into a zip name)");
    }
    if raw.starts_with('/') {
        return fail("is an absolute path");
    }
    if raw.contains(':') {
        return fail("contains `:` (drive letter or an NTFS alternate data stream)");
    }
    if raw.contains('%') {
        return fail("contains `%` (an encoding sign, not a file-name character)");
    }
    if raw.chars().any(|c| (c as u32) < 0x20 || c == '\u{7f}') {
        return fail("contains a control character");
    }
    if raw.chars().any(|c| matches!(c, '<' | '>' | '|' | '*' | '?' | '"')) {
        return fail("contains a character Windows forbids in file names");
    }
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        return fail("is just a slash");
    }
    if trimmed.len() > MAX_REL_PATH_BYTES {
        return fail("path is too long");
    }

    let mut segs = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() {
            return fail("has an empty path segment");
        }
        if seg == "." || seg == ".." {
            return fail("climbs out of the package");
        }
        if seg.len() > MAX_SEGMENT_BYTES {
            return fail("a single name is longer than 255 bytes");
        }
        if seg.ends_with('.') || seg.ends_with(' ') {
            return fail("a name ends with a dot or a space (Win32 silently drops it)");
        }
        if is_reserved_segment(seg) {
            return fail("a segment is a Windows device name");
        }
        segs.push(seg);
    }
    Ok((segs.join("/"), is_dir))
}

fn member_mode_ok(mode: Option<u32>) -> Result<(), String> {
    // No unix mode (Windows-made zip) = regular file, which is what we want.
    let Some(m) = mode else { return Ok(()) };
    match m & 0o170000 {
        0 | 0o100000 | 0o040000 => Ok(()), // unset, regular, directory
        0o120000 => Err("archive contains a symbolic link".into()),
        _ => Err("archive contains a special file (fifo/socket/device)".into()),
    }
}

// ---------------------------------------------------------------------------
// Install
// ---------------------------------------------------------------------------

pub fn install_from_zip(
    db: &Database,
    zip_path: &Path,
    root: &Path,
) -> Result<Installed, String> {
    install_with(db, zip_path, root, DEFAULT_LIMITS, false)
}

pub fn install_with(
    db: &Database,
    zip_path: &Path,
    root: &Path,
    limits: Limits,
    replace: bool,
) -> Result<Installed, String> {
    if !zip_path.is_file() {
        return Err(format!("not a file: {}", zip_path.display()));
    }
    let file = File::open(zip_path).map_err(|e| format!("cannot open {}: {e}", zip_path.display()))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("not a readable zip archive: {e}"))?;

    if archive.len() == 0 {
        return Err("the zip is empty".into());
    }
    if archive.len() > limits.max_entries {
        return Err(format!(
            "the zip holds {} entries (limit {})",
            archive.len(),
            limits.max_entries
        ));
    }

    // Pass 1: names, types, declared sizes. Nothing has touched the disk yet.
    struct Member {
        index: usize,
        path: String,
        dir: bool,
    }
    let mut members: Vec<Member> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut declared_total: u64 = 0;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("entry #{i} cannot be read: {e}"))?;
        // zip 9 hands back a checked name: a header that cannot be decoded is a
        // refusal, not a string we would then sanitize.
        let raw = entry
            .name()
            .map_err(|e| format!("entry #{i} has an unreadable name: {e}"))?;
        let (path, dir) = normalize_member(&raw)?;
        member_mode_ok(entry.unix_mode())?;
        if !dir && !is_junk(&path) {
            if entry.size() > limits.max_file_bytes {
                return Err(format!(
                    "`{path}` declares {} MiB (limit {} MiB per file)",
                    entry.size() / (1024 * 1024),
                    limits.max_file_bytes / (1024 * 1024)
                ));
            }
            declared_total = declared_total.saturating_add(entry.size());
            if declared_total > limits.max_total_bytes {
                return Err(format!(
                    "the package declares more than {} MiB uncompressed",
                    limits.max_total_bytes / (1024 * 1024)
                ));
            }
        }
        if !seen.insert(path.clone()) {
            return Err(format!("the zip declares `{path}` twice"));
        }
        members.push(Member { index: i, path, dir });
    }

    // Where is the manifest? Top level, or exactly one wrapper folder down
    // (that is what "compress this folder" produces in Explorer).
    let mut root_manifest: Option<usize> = None;
    let mut nested: Vec<(String, usize)> = Vec::new();
    for m in &members {
        if m.dir || is_junk(&m.path) {
            continue;
        }
        if m.path == MANIFEST_FILE {
            root_manifest = Some(m.index);
        } else if let Some(prefix) = m.path.strip_suffix(&format!("/{MANIFEST_FILE}")) {
            nested.push((prefix.to_string(), m.index));
        }
    }
    let (prefix, manifest_index) = match root_manifest {
        Some(i) => (String::new(), i),
        None => match nested.len() {
            0 => {
                return Err(format!(
                    "no {MANIFEST_FILE} at the top of the package (zip it from inside the extension folder, not from its parent)"
                ))
            }
            1 => {
                let (p, i) = nested.pop().unwrap();
                if p.contains('/') {
                    return Err(format!(
                        "`{MANIFEST_FILE}` sits under `{p}/` — it must be at the top of the package"
                    ));
                }
                (format!("{p}/"), i)
            }
            _ => {
                return Err(format!(
                    "the zip holds several {MANIFEST_FILE} files ({} candidates) — one zip, one extension",
                    nested.len()
                ))
            }
        },
    };

    // Everything else has to live inside that folder.
    for m in &members {
        if m.dir || is_junk(&m.path) {
            continue;
        }
        if !m.path.starts_with(&prefix) {
            return Err(format!(
                "`{}` is outside `{}`, the folder that holds {MANIFEST_FILE}",
                m.path,
                if prefix.is_empty() { "the package root" } else { prefix.trim_end_matches('/') }
            ));
        }
    }

    // Read + validate the manifest in memory, before extraction.
    let manifest_bytes = read_member(&mut archive, manifest_index, MAX_MANIFEST_BYTES)?;
    let manifest = Manifest::parse(&manifest_bytes)?;
    let id = manifest.id.clone();

    let files: BTreeSet<String> = members
        .iter()
        .filter(|m| !m.dir && !is_junk(&m.path))
        .map(|m| m.path[prefix.len()..].to_string())
        .collect();
    for v in &manifest.views {
        if !files.contains(&v.entry) {
            return Err(format!(
                "view `{}` points at `{}`, which is not in the package",
                v.id, v.entry
            ));
        }
    }
    if let Some(logic) = &manifest.logic {
        if !files.contains(&logic.entry) {
            return Err(format!(
                "logic module `{}` is declared but not in the package",
                logic.entry
            ));
        }
    }

    // Refuse to clobber an existing install unless the user said so.
    let dest = root.join(&id);
    let existed = dest.exists();
    if existed && !replace {
        return Err(format!(
            "{ERR_ALREADY_INSTALLED}: `{id}` is already installed at {} — replace it, or remove the folder first",
            dest.display()
        ));
    }

    fs::create_dir_all(root).map_err(|e| format!("cannot create {}: {e}", root.display()))?;
    let stamp = unique_stamp();
    let staging = root.join(format!(".staging-{stamp}"));
    let trash = root.join(format!(".trash-{stamp}"));
    fs::create_dir_all(&staging).map_err(|e| format!("cannot create staging dir: {e}"))?;

    let extracted = (|| -> Result<(usize, u64), String> {
        let mut bytes_written: u64 = 0;
        let mut files_written = 0usize;
        for m in &members {
            if m.dir || is_junk(&m.path) {
                continue;
            }
            let rel = &m.path[prefix.len()..];
            let mut out_path = staging.clone();
            for seg in rel.split('/') {
                out_path.push(seg);
            }
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
            }
            let entry = archive
                .by_index(m.index)
                .map_err(|e| format!("`{rel}` cannot be read: {e}"))?;
            let mut out = File::create(&out_path)
                .map_err(|e| format!("cannot write `{}`: {e}", out_path.display()))?;
            let mut buf = [0u8; 64 * 1024];
            let mut entry_reader = entry;
            let mut file_bytes: u64 = 0;
            loop {
                let n = entry_reader
                    .read(&mut buf)
                    .map_err(|e| format!("`{rel}` stopped reading: {e}"))?;
                if n == 0 {
                    break;
                }
                file_bytes = file_bytes.saturating_add(n as u64);
                if file_bytes > limits.max_file_bytes {
                    return Err(format!(
                        "`{rel}` unpacks to more than {} MiB (the header lied)",
                        limits.max_file_bytes / (1024 * 1024)
                    ));
                }
                bytes_written = bytes_written.saturating_add(n as u64);
                if bytes_written > limits.max_total_bytes {
                    return Err(format!(
                        "the package unpacks to more than {} MiB (the headers lied)",
                        limits.max_total_bytes / (1024 * 1024)
                    ));
                }
                out.write_all(&buf[..n])
                    .map_err(|e| format!("cannot write `{}`: {e}", out_path.display()))?;
            }
            files_written += 1;
        }
        Ok((files_written, bytes_written))
    })();

    let (files_written, bytes_written) = match extracted {
        Ok(v) => v,
        Err(e) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(e);
        }
    };

    // Landing: old copy aside, staging in, old copy gone.
    let mut moved_aside = false;
    if existed {
        if let Err(e) = fs::rename(&dest, &trash) {
            let _ = fs::remove_dir_all(&staging);
            return Err(format!(
                "cannot move the old copy aside (is it running a view?): {e}"
            ));
        }
        moved_aside = true;
    }
    if let Err(e) = fs::rename(&staging, &dest) {
        let _ = fs::remove_dir_all(&staging);
        if moved_aside {
            let _ = fs::rename(&trash, &dest);
        }
        return Err(format!("cannot move the package into place: {e}"));
    }
    if moved_aside {
        let _ = fs::remove_dir_all(&trash);
    }

    // Record what landed, and say so in the audit log.
    let recorded = record_fingerprint(db, &id, &dest)?;
    let _ = db.execute(
        "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, ?2, ?3)",
        rusqlite::params![
            id,
            "package-install",
            format!(
                "from {}, {} files, {} bytes, replaced={}, fingerprint={} files",
                zip_path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "?".into()),
                files_written,
                bytes_written,
                existed,
                recorded
            )
        ],
    );

    Ok(Installed {
        id,
        name: manifest.name.clone(),
        files: files_written,
        bytes: bytes_written,
        replaced: existed,
    })
}

fn read_member(
    archive: &mut zip::ZipArchive<File>,
    index: usize,
    cap: u64,
) -> Result<Vec<u8>, String> {
    let entry = archive
        .by_index(index)
        .map_err(|e| format!("the manifest entry cannot be read: {e}"))?;
    if entry.size() > cap {
        return Err(format!(
            "{MANIFEST_FILE} is {} bytes — far larger than a manifest should be",
            entry.size()
        ));
    }
    let mut buf = Vec::new();
    entry
        .take(cap + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("{MANIFEST_FILE} stopped reading: {e}"))?;
    if buf.len() as u64 > cap {
        return Err(format!("{MANIFEST_FILE} grows past {cap} bytes"));
    }
    Ok(buf)
}

fn unique_stamp() -> String {
    format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    )
}

// ---------------------------------------------------------------------------
// Content fingerprint
// ---------------------------------------------------------------------------

fn sha256_of(path: &Path) -> Result<(String, u64), String> {
    let mut file = File::open(path).map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut len = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("`{}` stopped reading: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        len += n as u64;
        hasher.update(&buf[..n]);
    }
    Ok((hex::encode(hasher.finalize()), len))
}

/// Every file under `dir`, keyed by package-relative path (sorted).
pub fn fingerprint(dir: &Path) -> Result<BTreeMap<String, (String, u64)>, String> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let read = fs::read_dir(&cur).map_err(|e| format!("cannot read `{}`: {e}", cur.display()))?;
        for entry in read.flatten() {
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| format!("cannot stat `{}`: {e}", path.display()))?;
            if meta.is_symlink() {
                return Err(format!("`{}` is a symlink", path.display()));
            }
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            let rel = path
                .strip_prefix(dir)
                .map_err(|_| "path escaped the package".to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            let (sha, bytes) = sha256_of(&path)?;
            out.insert(rel, (sha, bytes));
        }
    }
    Ok(out)
}

/// Write (or overwrite) the `kind='package'` fingerprint rows for `id`.
pub fn record_fingerprint(db: &Database, id: &str, dir: &Path) -> Result<usize, String> {
    let now = fingerprint(dir)?;
    db.execute(
        "DELETE FROM ext_fingerprints WHERE plugin_id = ?1 AND kind = 'package'",
        rusqlite::params![id],
    )
    .map_err(|e| e.to_string())?;
    for (rel, (sha, bytes)) in &now {
        db.execute(
            "INSERT INTO ext_fingerprints (plugin_id, kind, path, sha256, bytes)
             VALUES (?1, 'package', ?2, ?3, ?4)",
            rusqlite::params![id, rel, sha, *bytes as i64],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(now.len())
}

/// Compare the package on disk with what was recorded at install time.
///
/// `None` means either "no fingerprint was ever recorded" (a folder dropped in
/// by hand — no promise to keep) or "identical". A `Some(note)` is a warning
/// the settings page shows next to the extension; it never flips the switch by
/// itself, because a user updating a package on purpose is not an attack.
pub fn verify_fingerprint(db: &Database, id: &str, dir: &Path) -> Option<String> {
    let stored: Vec<(String, String)> = db
        .query_all(
            "SELECT path, sha256 FROM ext_fingerprints WHERE plugin_id = ?1 AND kind = 'package'",
            rusqlite::params![id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .ok()?;
    if stored.is_empty() {
        return None;
    }
    let now = fingerprint(dir).ok()?;
    let stored_map: BTreeMap<String, String> = stored.into_iter().collect();
    let mut differ = 0usize;
    for (rel, (sha, _)) in &now {
        match stored_map.get(rel) {
            Some(old) if old == sha => {}
            _ => differ += 1,
        }
    }
    let removed = stored_map.keys().filter(|k| !now.contains_key(*k)).count();
    if differ == 0 && removed == 0 {
        return None;
    }
    Some(format!(
        "package contents changed on disk since install ({} file(s) changed, {removed} removed) — if you did not update this extension yourself, remove it",
        differ
    ))
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::{scan_at, set_enabled_at, set_permission};
    use std::path::PathBuf;
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    struct Fixture {
        base: PathBuf,
        root: PathBuf,
        db: Database,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn fixture(tag: &str) -> Fixture {
        let base = std::env::temp_dir().join(format!(
            "cchat-install-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("ext")).unwrap();
        let db = Database::new(&base.join("data.db")).unwrap();
        Fixture { root: base.join("ext"), db, base }
    }

    fn manifest(id: &str, perms: &str) -> String {
        format!(
            r#"{{"manifest_version":2,"id":"{id}","name":"Clock","version":"1.0.0",
                "views":[{{"id":"main","title":"Clock","container":"sidebar","entry":"panel.html"}}],
                "permissions":[{perms}]}}"#
        )
    }

    /// Build a zip from `(name, bytes)` pairs.
    fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut w = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, bytes) in entries {
            if name.ends_with('/') {
                w.add_directory(*name, opts).unwrap();
            } else {
                w.start_file(*name, opts).unwrap();
                w.write_all(bytes).unwrap();
            }
        }
        w.finish().unwrap();
    }

    fn good_entries<'a>(_id: &'a str, m: &'a str) -> Vec<(&'a str, &'a [u8])> {
        // A "compress the folder" zip: one wrapper level.
        vec![
            ("wrapper/", b"" as &[u8]),
            ("wrapper/manifest.json", m.as_bytes()),
            ("wrapper/panel.html", b"<html><body>tick</body></html>"),
        ]
    }

    #[test]
    fn happy_path_installs_inside_the_root_and_stays_disabled() {
        let fx = fixture("ok");
        let m = manifest("cc.clock", r#""storage""#);
        let zip_path = fx.base.join("cc.clock.zip");
        make_zip(&zip_path, &good_entries("cc.clock", &m));

        let done = install_from_zip(&fx.db, &zip_path, &fx.root).unwrap();
        assert_eq!(done.id, "cc.clock");
        assert_eq!(done.files, 2);
        assert!(!done.replaced);

        // Landed at <root>/<id>, not under the wrapper name.
        assert!(fx.root.join("cc.clock/manifest.json").is_file());
        assert!(!fx.root.join("wrapper").exists());
        // Staging is gone.
        let leftovers: Vec<_> = fs::read_dir(&fx.root)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with(".staging"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        // Right away the registry sees one package, off, its layer's defaults
        // in place (storage is local, so usable; nothing else was asked for).
        let list = scan_at(&fx.db, &fx.root);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].state, "disabled");
        assert_eq!(list[0].permissions[0].state, "allow");
        assert_eq!(list[0].permissions[0].layer.as_deref(), Some("l1"));
        assert!(list[0].fault_note.is_empty());

        // The audit log has the install.
        let action: String = fx
            .db
            .query_row(
                "SELECT action FROM plugin_audit WHERE plugin_id='cc.clock' ORDER BY id DESC LIMIT 1",
                &[],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(action, "package-install");
    }

    #[test]
    fn second_install_refuses_until_replaced_and_then_wins() {
        let fx = fixture("replace");
        let m1 = manifest("cc.clock", r#""storage""#);
        let zip1 = fx.base.join("one.zip");
        make_zip(&zip1, &good_entries("cc.clock", &m1));
        install_from_zip(&fx.db, &zip1, &fx.root).unwrap();

        let err = install_from_zip(&fx.db, &zip1, &fx.root).unwrap_err();
        assert!(err.starts_with(ERR_ALREADY_INSTALLED), "{err}");

        // v2 of the same id, different body, installed with consent.
        let v2 = manifest("cc.clock", r#""storage""#).replace("1.0.0", "1.1.0");
        let zip2 = fx.base.join("two.zip");
        make_zip(
            &zip2,
            &[
                ("wrapper/manifest.json", v2.as_bytes()),
                ("wrapper/panel.html", b"<html><body>v2</body></html>"),
            ],
        );
        let done = install_with(&fx.db, &zip2, &fx.root, DEFAULT_LIMITS, true).unwrap();
        assert!(done.replaced);
        let on_disk = fs::read_to_string(fx.root.join("cc.clock/panel.html")).unwrap();
        assert!(on_disk.contains("v2"));
        assert!(!fx.root.join("cc.clock/wrapper").exists());
    }

    #[test]
    fn traversal_absolute_ads_and_device_names_are_refused_before_writing() {
        let fx = fixture("names");
        let m = manifest("cc.clock", r#""storage""#);
        let cases: &[&str] = &[
            "../escape.html",
            "../../evil",
            "/abs.html",
            "wrapper/../../x",
            "wrapper\\panel.html",
            "wrapper/a:b.html",
            "wrapper/panel.html.",
            "wrapper/panel.html ",
            "wrapper/con.txt",
            "wrapper/com1.html",
            "wrapper/%2e%2e/x.html",
            "wrapper/\u{7f}.html",
        ];
        for (n, bad) in cases.iter().enumerate() {
            let zip_path = fx.base.join(format!("bad-{n}.zip"));
            make_zip(
                &zip_path,
                &[
                    ("wrapper/manifest.json", m.as_bytes()),
                    ("wrapper/panel.html", b"ok"),
                    (bad, b"evil"),
                ],
            );
            let err = install_from_zip(&fx.db, &zip_path, &fx.root).unwrap_err();
            assert!(err.contains("unsafe entry") || err.contains("climbs") || err.contains("absolute"), "{bad}: {err}");
            assert!(!fx.root.join("cc.clock").exists(), "{bad} must not create the package");
        }
    }

    #[test]
    fn symlinks_directories_outside_the_wrapper_and_missing_manifest_are_refused() {
        let fx = fixture("shape");
        let m = manifest("cc.clock", r#""storage""#);

        // Symlink member.
        let link = fx.base.join("link.zip");
        {
            let f = File::create(&link).unwrap();
            let mut w = ZipWriter::new(f);
            let opts = SimpleFileOptions::default();
            w.start_file("wrapper/manifest.json", opts).unwrap();
            w.write_all(m.as_bytes()).unwrap();
            w.start_file("wrapper/panel.html", opts).unwrap();
            w.write_all(b"ok").unwrap();
            let o = SimpleFileOptions::default().unix_permissions(0o120777);
            w.add_symlink("wrapper/escape", "../../../etc/passwd", o).unwrap();
            w.finish().unwrap();
        }
        let err = install_from_zip(&fx.db, &link, &fx.root).unwrap_err();
        assert!(err.contains("symbolic link"), "{err}");

        // A file outside the wrapper.
        let outside = fx.base.join("outside.zip");
        make_zip(
            &outside,
            &[
                ("wrapper/manifest.json", m.as_bytes()),
                ("wrapper/panel.html", b"ok"),
                ("loose.html", b"junk"),
            ],
        );
        let err = install_from_zip(&fx.db, &outside, &fx.root).unwrap_err();
        assert!(err.contains("outside"), "{err}");

        // No manifest at all.
        let none = fx.base.join("none.zip");
        make_zip(&none, &[("wrapper/panel.html", b"ok")]);
        let err = install_from_zip(&fx.db, &none, &fx.root).unwrap_err();
        assert!(err.contains("no manifest.json"), "{err}");

        // Manifest too deep.
        let deep = fx.base.join("deep.zip");
        make_zip(
            &deep,
            &[("a/b/manifest.json", m.as_bytes()), ("a/b/panel.html", b"ok")],
        );
        let err = install_from_zip(&fx.db, &deep, &fx.root).unwrap_err();
        assert!(err.contains("must be at the top"), "{err}");

        // Two extensions in one zip.
        let multi = fx.base.join("multi.zip");
        make_zip(
            &multi,
            &[
                ("a/manifest.json", m.as_bytes()),
                ("a/panel.html", b"ok"),
                ("b/manifest.json", m.as_bytes()),
                ("b/panel.html", b"ok"),
            ],
        );
        let err = install_from_zip(&fx.db, &multi, &fx.root).unwrap_err();
        assert!(err.contains("one zip, one extension"), "{err}");
    }

    #[test]
    fn declared_view_entry_must_be_in_the_zip() {
        let fx = fixture("entry");
        let m = manifest("cc.clock", r#""storage""#);
        let zip_path = fx.base.join("missing-entry.zip");
        make_zip(&zip_path, &[("wrapper/manifest.json", m.as_bytes())]);
        let err = install_from_zip(&fx.db, &zip_path, &fx.root).unwrap_err();
        assert!(err.contains("which is not in the package"), "{err}");
        assert!(!fx.root.join("cc.clock").exists());
    }

    #[test]
    fn caps_are_enforced_on_declared_and_actual_sizes() {
        let fx = fixture("caps");
        let m = manifest("cc.clock", r#""storage""#);
        let tight = Limits {
            max_entries: 8,
            max_total_bytes: 4096,
            max_file_bytes: 1024,
        };

        // One file over the per-file cap.
        let big = fx.base.join("big.zip");
        let body = vec![b'x'; 2048];
        make_zip(
            &big,
            &[
                ("wrapper/manifest.json", m.as_bytes()),
                ("wrapper/panel.html", &body),
            ],
        );
        let err = install_with(&fx.db, &big, &fx.root, tight, false).unwrap_err();
        assert!(err.contains("per file"), "{err}");

        // Many tiny files over the entry cap.
        let many = fx.base.join("many.zip");
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        entries.push(("wrapper/manifest.json".into(), m.as_bytes().to_vec()));
        entries.push(("wrapper/panel.html".into(), b"ok".to_vec()));
        for i in 0..20 {
            entries.push((format!("wrapper/f{i}.txt"), b"x".to_vec()));
        }
        let file = File::create(&many).unwrap();
        let mut w = ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        for (n, b) in &entries {
            w.start_file(n.as_str(), opts).unwrap();
            w.write_all(b).unwrap();
        }
        w.finish().unwrap();
        let err = install_with(&fx.db, &many, &fx.root, tight, false).unwrap_err();
        assert!(err.contains("entries"), "{err}");
    }

    #[test]
    fn fingerprint_notices_a_swapped_file_and_reinstall_clears_it() {
        let fx = fixture("fp");
        let m = manifest("cc.clock", r#""storage""#);
        let zip_path = fx.base.join("fp.zip");
        make_zip(&zip_path, &good_entries("cc.clock", &m));
        install_from_zip(&fx.db, &zip_path, &fx.root).unwrap();
        scan_at(&fx.db, &fx.root);
        set_permission(&fx.db, "cc.clock", "storage", "allow").unwrap();
        set_enabled_at(&fx.db, &fx.root, "cc.clock", true).unwrap();

        // Nothing changed yet: no warning.
        assert!(verify_fingerprint(&fx.db, "cc.clock", &fx.root.join("cc.clock")).is_none());

        // Someone edits the view on disk behind our back.
        fs::write(fx.root.join("cc.clock/panel.html"), b"<html>payload</html>").unwrap();
        let list = scan_at(&fx.db, &fx.root);
        assert!(
            list[0].fault_note.contains("changed on disk since install"),
            "{}",
            list[0].fault_note
        );
        // A warning is not a verdict: the user's switch is untouched.
        assert_eq!(list[0].state, "enabled");

        // Installing a fresh copy records the new bytes and clears the note.
        install_with(&fx.db, &zip_path, &fx.root, DEFAULT_LIMITS, true).unwrap();
        let list = scan_at(&fx.db, &fx.root);
        assert!(list[0].fault_note.is_empty(), "{}", list[0].fault_note);
    }

    #[test]
    fn a_hand_dropped_folder_has_no_fingerprint_to_break() {
        let fx = fixture("hand");
        let m = manifest("cc.clock", r#""storage""#);
        fs::create_dir_all(fx.root.join("cc.clock")).unwrap();
        fs::write(fx.root.join("cc.clock/manifest.json"), m.as_bytes()).unwrap();
        fs::write(fx.root.join("cc.clock/panel.html"), b"ok").unwrap();

        let list = scan_at(&fx.db, &fx.root);
        assert_eq!(list.len(), 1);
        assert!(list[0].fault_note.is_empty());
        // Editing it later still produces no warning: no promise was made.
        fs::write(fx.root.join("cc.clock/panel.html"), b"edited").unwrap();
        assert!(verify_fingerprint(&fx.db, "cc.clock", &fx.root.join("cc.clock")).is_none());
    }

    #[test]
    fn the_shipped_example_package_installs_and_comes_up_off() {
        // The sample in `examples/` is what a stranger's first package looks
        // like. If the door refuses it, the door is wrong, not the sample.
        let fx = fixture("example");
        let src = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../examples/cc.sample.notes"); // guard-ok: installs the shipped example on purpose
        assert!(src.is_dir(), "sample missing at {}", src.display());

        let zip_path = fx.base.join("notes.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut w = ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            let mut stack = vec![src.clone()];
            while let Some(dir) = stack.pop() {
                for e in fs::read_dir(&dir).unwrap().flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                        continue;
                    }
                    let rel = p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
                    w.start_file(rel, opts).unwrap();
                    w.write_all(&fs::read(&p).unwrap()).unwrap();
                }
            }
            w.finish().unwrap();
        }

        let done = install_from_zip(&fx.db, &zip_path, &fx.root).unwrap();
        assert_eq!(done.id, "cc.sample.notes"); // guard-ok: the sample's own id is the assertion
        let list = scan_at(&fx.db, &fx.root);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].state, "disabled");
        assert_eq!(list[0].views[0].container, "sidebar");
        assert_eq!(list[0].permissions[0].name, "storage");
    }

    #[test]
    fn the_shipped_lobby_sample_carries_its_room_into_the_registry() {
        // The realtime sample is the first package that needs the door
        // (`access:network`) and a declared room; the install path must keep
        // both facts intact into the registry the UI reads.
        let fx = fixture("lobby");
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/cc.sample.lobby"); // guard-ok: installs the shipped realtime example
        let zip_path = fx.base.join("lobby.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut w = ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            let mut stack = vec![src.clone()];
            while let Some(dir) = stack.pop() {
                for e in fs::read_dir(&dir).unwrap().flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                        continue;
                    }
                    let rel = p.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
                    w.start_file(rel, opts).unwrap();
                    w.write_all(&fs::read(&p).unwrap()).unwrap();
                }
            }
            w.finish().unwrap();
        }

        install_from_zip(&fx.db, &zip_path, &fx.root).unwrap();
        let list = scan_at(&fx.db, &fx.root);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].realtime, vec!["lobby".to_string()]);
        assert_eq!(list[0].permissions[0].name, "access:network");
        assert_eq!(list[0].permissions[0].risk, "high");
        assert_eq!(list[0].state, "disabled");
    }

    #[test]
    fn macos_junk_is_ignored_and_never_lands() {
        let fx = fixture("junk");
        let m = manifest("cc.clock", r#""storage""#);
        let zip_path = fx.base.join("mac.zip");
        make_zip(
            &zip_path,
            &[
                ("__MACOSX/wrapper/._manifest.json", b"junk"),
                ("wrapper/.DS_Store", b"junk"),
                ("wrapper/manifest.json", m.as_bytes()),
                ("wrapper/panel.html", b"ok"),
            ],
        );
        let done = install_from_zip(&fx.db, &zip_path, &fx.root).unwrap();
        assert_eq!(done.files, 2);
        assert!(!fx.root.join("cc.clock/.DS_Store").exists());
        assert!(!fx.root.join("cc.clock/__MACOSX").exists());
    }

    #[test]
    fn published_traversal_corpus_never_escapes_the_root() {
        let fx = fixture("corpus");
        let m = manifest("cc.clock", r#""storage""#);
        let corpus = include_str!("corpus_data/traversal.txt");
        let mut refused = 0usize;
        for (n, raw) in corpus.lines().enumerate() {
            let name = raw.trim();
            if name.is_empty() || name.ends_with('/') {
                continue;
            }
            let zip_path = fx.base.join(format!("vec-{n}.zip"));
            make_zip(
                &zip_path,
                &[
                    ("wrapper/manifest.json", m.as_bytes()),
                    ("wrapper/panel.html", b"ok"),
                    (name, b"evil"),
                ],
            );
            match install_from_zip(&fx.db, &zip_path, &fx.root) {
                Ok(_) => {
                    // Accepting the name is only allowed if it landed *inside*
                    // the package as a plain file.
                    let rel = name.trim_start_matches("wrapper/");
                    let landed = fx.root.join("cc.clock").join(rel);
                    assert!(
                        landed.starts_with(fx.root.join("cc.clock")),
                        "`{name}` escaped the package"
                    );
                    assert!(landed.exists(), "`{name}` was accepted but not written");
                    let _ = install_with(&fx.db, &zip_path, &fx.root, DEFAULT_LIMITS, true);
                }
                Err(e) => {
                    assert!(
                        e.contains("unsafe entry")
                            || e.contains("outside")
                            || e.contains("twice")
                            || e.contains("not in the package")
                            || e.contains("manifest"),
                        "`{name}` refused for an unexpected reason: {e}"
                    );
                    refused += 1;
                }
            }
            let _ = fs::remove_file(&zip_path);
        }
        assert!(refused > 300, "the corpus must mostly be refused, got {refused}");
        // Nothing outside root/extensions was created.
        let strays: Vec<_> = fs::read_dir(&fx.root)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n != "cc.clock")
            .collect();
        assert!(strays.is_empty(), "{strays:?}");
    }

    #[test]
    fn nothing_is_written_when_the_manifest_itself_is_broken() {
        let fx = fixture("broken-manifest");
        let bad = manifest("cc.clock", r#""storage""#).replace("1.0.0", "1.0");
        let zip_path = fx.base.join("badmanifest.zip");
        make_zip(&zip_path, &good_entries("cc.clock", &bad));
        let err = install_from_zip(&fx.db, &zip_path, &fx.root).unwrap_err();
        assert!(err.contains("semver"), "{err}");
        let entries: Vec<_> = fs::read_dir(&fx.root).unwrap().flatten().collect();
        assert!(entries.is_empty(), "root must stay empty after a rejected install");
    }
}
