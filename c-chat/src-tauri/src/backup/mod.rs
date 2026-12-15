// Backup & restore for the portable data folder.
//
// A `.ccdata` backup is an encrypted zip archive of the data directory:
//
//   header                        ciphertext
//   magic | ver | salt | nonce | len ──▶ AES-256-GCM( argon2id(pw,salt), zip )
//
// The zip contains every file under the data directory (including -wal/-shm
// so a running instance snapshots coherently). Restore decrypts and unpacks
// into a staging folder first, validates it, and only then stages an atomic
// swap that is applied on the next launch (the live data.db connection holds
// the file open on Windows, so the swap happens before the db is reopened).

use aes_gcm::{aead::Aead, Aes256Gcm, KeyInit, Nonce};
use argon2::Argon2;
use rand::RngCore;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use tracing::{info, warn};
use zip::write::SimpleFileOptions;
use zip::CompressionMethod;

use crate::db;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

const MAGIC: &[u8; 6] = b"CCDATA";
/// Legacy single-account format: the header carries no account metadata.
/// Backups written before account support are still readable (their payload
/// is treated as belonging to the current account).
const FORMAT_VERSION: u8 = 1;
/// Current format: the header also carries the backup's account id.
const FORMAT_VERSION_WITH_ACCOUNT: u8 = 2;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const HEADER_LEN: usize = MAGIC.len() + 1 + SALT_LEN + NONCE_LEN + 8;

/// Marker file written after a restore swap completes; consumed (and removed)
/// by the bootstrap command so the UI can show a one-shot "restore success".
pub const RESTORED_OK_FILE: &str = ".restored-ok";

/// Optional member of the encrypted zip: a plaintext `.ccconfig` environment
/// package riding inside a `.ccdata` container (card 1).
///
/// Presence is detected by *membership*, not by a header flag, so the header
/// format is untouched (still v2) and builds that predate this feature can
/// still read these backups — they simply restore the data folder and drop
/// the member. The reverse (old backup into new app) is trivially fine.
///
/// The name lives in a reserved namespace: `env/` is never part of the data
/// folder. Restore parks the file outside the staging tree (see
/// [`pending_restore_env`]) so it never becomes a stray file in the live
/// profile.
pub const ENV_MEMBER: &str = "env/config.ccconfig";
/// Cap on the embedded package, mirroring `config_portability::MAX_FILE`.
const MAX_ENV_BYTES: u64 = 24 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Staging / swap locations (temp dir, stable across restarts)
// ---------------------------------------------------------------------------

fn restore_staging_dir() -> PathBuf {
    std::env::temp_dir().join("cchat-restore-staging")
}

fn restore_flag_path() -> PathBuf {
    std::env::temp_dir().join("cchat-restore-flag")
}

/// Where a restored backup's embedded environment package is parked until the
/// user decides whether to import it. Outside the staging tree on purpose: it
/// must never be swapped into the live profile as a stray file.
fn restore_env_path() -> PathBuf {
    std::env::temp_dir().join("cchat-restore-env.ccconfig")
}

/// The `.ccconfig` carried by the last staged restore, if any. The UI shows
/// it as an optional second step ("this backup also contains an environment
/// package — import it?") and feeds the path to the normal import preview.
pub fn pending_restore_env() -> Option<PathBuf> {
    let p = restore_env_path();
    p.exists().then_some(p)
}

/// Move `ENV_MEMBER` out of the staged tree into `dest`. Returns whether a
/// package was found. The reserved `env/` directory is dropped once empty so
/// the swap cannot resurrect it in the live folder.
fn park_staged_env(staging: &Path, dest: &Path) -> Result<bool, String> {
    let staged = staging.join(ENV_MEMBER);
    if !staged.exists() {
        return Ok(false);
    }
    let len = std::fs::metadata(&staged).map_err(|e| e.to_string())?.len();
    if len == 0 {
        return Err("embedded environment package is empty".into());
    }
    if len > MAX_ENV_BYTES {
        return Err("embedded environment package is too large".into());
    }
    let bytes = std::fs::read(&staged).map_err(|e| e.to_string())?;
    crate::write_atomic(dest, &bytes).map_err(|e| e.to_string())?;
    std::fs::remove_file(&staged).map_err(|e| e.to_string())?;

    let env_dir = staging.join("env");
    if let Ok(mut entries) = std::fs::read_dir(&env_dir) {
        if entries.next().is_none() {
            let _ = std::fs::remove_dir(&env_dir);
        }
    }
    info!(bytes = len, "Restored backup carried an environment package");
    Ok(true)
}

// ---------------------------------------------------------------------------
// Key derivation & encryption
// ---------------------------------------------------------------------------

fn derive_key(password: &str, salt: &[u8]) -> [u8; 32] {
    let mut key = [0u8; 32];
    Argon2::default()
        .hash_password_into(password.as_bytes(), salt, &mut key)
        .expect("argon2 derive failed");
    key
}

/// Re-exported for sibling modules (.ccconfig uses the same Argon2id
/// parameters as .ccdata — CONFIG_PORTABILITY_DESIGN.md D2 "复用原语").
pub(crate) fn derive_config_key(password: &str, salt: &[u8]) -> [u8; 32] {
    derive_key(password, salt)
}

fn random_nonce() -> [u8; NONCE_LEN] {
    let mut n = [0u8; NONCE_LEN];
    rand::thread_rng().fill_bytes(&mut n);
    n
}

/// Metadata carried by a `.ccdata` header, before the ciphertext.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupMeta {
    /// Account the backup was created for. `None` on legacy backups that
    /// predate account metadata; those are treated as belonging to the
    /// current account.
    pub account_id: Option<String>,
}

/// Encrypt a payload (the zip bytes) into a `.ccdata` blob. The header
/// records which account produced the backup; the ciphertext itself is
/// untouched by the account concept.
pub fn encrypt_payload(
    password: &str,
    payload: &[u8],
    account_id: &str,
) -> Result<Vec<u8>, String> {
    let mut salt = [0u8; SALT_LEN];
    rand::thread_rng().fill_bytes(&mut salt);
    let nonce = random_nonce();
    let key = derive_key(password, &salt);

    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| format!("cipher init: {e}"))?;
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce), payload)
        .map_err(|_| "encryption failed".to_string())?;

    let account = account_id.as_bytes();
    let mut out = Vec::with_capacity(HEADER_LEN + 1 + account.len() + ct.len());
    out.extend_from_slice(MAGIC);
    out.push(FORMAT_VERSION_WITH_ACCOUNT);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    // Account id is a length-prefixed UTF-8 string appended to the header.
    let account_len = u8::try_from(account.len()).map_err(|_| "account id too long".to_string())?;
    out.push(account_len);
    out.extend_from_slice(account);
    out.extend_from_slice(&ct);
    Ok(out)
}

/// Parse a `.ccdata` header. Returns `(version, salt, nonce, payload_len,
/// account_id, ct_start)` — the account id is `None` on legacy backups.
fn parse_header(file: &[u8]) -> Result<(u8, &[u8], &[u8], usize, Option<&str>, usize), String> {
    if file.len() < HEADER_LEN || &file[..MAGIC.len()] != MAGIC {
        return Err("not a C-Chat backup (.ccdata)".to_string());
    }
    let version = file[MAGIC.len()];
    let mut off = MAGIC.len() + 1;
    let salt = &file[off..off + SALT_LEN];
    off += SALT_LEN;
    let nonce = &file[off..off + NONCE_LEN];
    off += NONCE_LEN;
    let payload_len = u64::from_le_bytes(
        file[off..off + 8]
            .try_into()
            .map_err(|_| "corrupt backup header".to_string())?,
    ) as usize;
    off += 8;

    let account_id = match version {
        FORMAT_VERSION => None,
        FORMAT_VERSION_WITH_ACCOUNT => {
            let Some(&len) = file.get(off) else {
                return Err("corrupt backup header".to_string());
            };
            let len = len as usize;
            off += 1;
            let raw = file
                .get(off..off + len)
                .ok_or_else(|| "corrupt backup header".to_string())?;
            off += len;
            Some(
                std::str::from_utf8(raw)
                    .map_err(|_| "corrupt backup metadata".to_string())?,
            )
        }
        _ => return Err("unsupported backup version".to_string()),
    };
    Ok((version, salt, nonce, payload_len, account_id, off))
}

/// Decrypt a `.ccdata` blob; returns the original zip bytes.
/// Distinguishes "not a backup" from "wrong password / corrupt data".
/// (Test-only convenience: production restore paths go through
/// [`decrypt_payload_with_meta`] to also obtain the header metadata.)
#[cfg(test)]
pub fn decrypt_payload(password: &str, file: &[u8]) -> Result<Vec<u8>, String> {
    decrypt_payload_with_meta(password, file).map(|(plain, _)| plain)
}

/// Like [`decrypt_payload`], but also returns the account metadata embedded
/// in the header (used to validate a restore against the current account).
pub fn decrypt_payload_with_meta(
    password: &str,
    file: &[u8],
) -> Result<(Vec<u8>, BackupMeta), String> {
    let (_, salt, nonce, payload_len, account_id, ct_start) = parse_header(file)?;
    let ct = &file[ct_start..];
    if ct.len() < payload_len + 16 {
        return Err("corrupt backup data".to_string());
    }
    let ct = &ct[..payload_len + 16];

    let key = derive_key(password, salt);
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| format!("cipher init: {e}"))?;
    let plain = cipher
        .decrypt(Nonce::from_slice(nonce), ct)
        .map_err(|_| "wrong password or corrupt backup".to_string())?;
    Ok((
        plain,
        BackupMeta {
            account_id: account_id.map(str::to_string),
        },
    ))
}

// ---------------------------------------------------------------------------
// Zip archive packing / extraction
// ---------------------------------------------------------------------------

/// Zip every file under `dir` (paths stored relative to `dir`).
/// Convenience wrapper for callers that carry no environment package (tests,
/// and any future plain data export); production export passes the option.
#[allow(dead_code)]
pub fn create_backup_bytes(dir: &Path) -> Result<Vec<u8>, String> {
    create_backup_with_env(dir, None)
}

/// Zip every file under `dir`, plus an optional `.ccconfig` environment
/// package at [`ENV_MEMBER`]. The package travels *inside* the container's
/// ciphertext, so it is written plaintext: one AES-256-GCM layer over the
/// whole zip is strictly better than two layers that need the same password
/// to unlock either one.
pub fn create_backup_with_env(
    dir: &Path,
    env_package: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    if let Some(env) = env_package {
        if env.is_empty() {
            return Err("environment package is empty".into());
        }
        if env.len() as u64 > MAX_ENV_BYTES {
            return Err("environment package is too large".into());
        }
    }

    let mut files: Vec<PathBuf> = Vec::new();
    collect_files(dir, &mut files)?;

    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut out);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for abs in &files {
            let rel = abs.strip_prefix(dir).map_err(|e| e.to_string())?;
            let name = rel
                .components()
                .filter_map(|c| match c {
                    Component::Normal(s) => s.to_str().map(|s| s.replace('\\', "/")),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("/");
            if name.is_empty() {
                continue;
            }
            // Reserved namespace: a stray env package already sitting in the
            // data folder must never shadow the one we are about to embed.
            if name == ENV_MEMBER {
                warn!("skipping {} from the data folder (reserved member)", ENV_MEMBER);
                continue;
            }
            let data = std::fs::read(abs).map_err(|e| e.to_string())?;
            zip.start_file(name, options).map_err(|e| e.to_string())?;
            zip.write_all(&data).map_err(|e| e.to_string())?;
        }
        if let Some(env) = env_package {
            zip.start_file(ENV_MEMBER, options).map_err(|e| e.to_string())?;
            zip.write_all(env).map_err(|e| e.to_string())?;
        }
        zip.finish().map_err(|e| e.to_string())?;
    }
    Ok(out.into_inner())
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("can't read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name == RESTORED_OK_FILE {
            continue;
        }
        if path.is_dir() {
            collect_files(&path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

/// Unpack a zip archive into `dest`, guarding against path traversal.
pub fn extract_archive(zip_bytes: &[u8], dest: &Path) -> Result<usize, String> {
    let reader = std::io::Cursor::new(zip_bytes);
    let mut archive =
        zip::ZipArchive::new(reader).map_err(|_| "invalid zip archive".to_string())?;
    let mut count = 0usize;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|_| "corrupt zip entry".to_string())?;
        // zip 9 returns the name as a checked value: a malformed header is an
        // error here rather than a string we would have to trust.
        let name = entry
            .name()
            .map_err(|e| format!("corrupt zip entry name: {e}"))?
            .to_string();
        let clean = sanitize_zip_name(&name).ok_or_else(|| format!("unsafe path in backup: {name}"))?;
        let target = dest.join(&clean);
        if entry.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut f = std::fs::File::create(&target).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut f).map_err(|e| e.to_string())?;
        count += 1;
    }
    Ok(count)
}

fn sanitize_zip_name(name: &str) -> Option<PathBuf> {
    let cleaned = name.replace('\\', "/");
    let mut out = PathBuf::new();
    for comp in cleaned.split('/') {
        if comp.is_empty() || comp == "." {
            continue;
        }
        if comp == ".." || comp.contains(':') {
            return None;
        }
        out.push(comp);
    }
    if out.as_os_str().is_empty() {
        None
    } else {
        Some(out)
    }
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

/// Append the `.ccdata` extension when missing.
pub fn ensure_extension(path: &str) -> String {
    let path = path.trim().trim_matches('"').to_string();
    if Path::new(&path).extension().map(|e| e.to_string_lossy().to_lowercase()) == Some("ccdata".into()) {
        path
    } else {
        format!("{path}.ccdata")
    }
}

// ---------------------------------------------------------------------------
// Restore
// ---------------------------------------------------------------------------

/// Stage a restored archive and decide whether an overwrite confirmation is
/// needed. The existing data folder is untouched until the staged swap is
/// applied on next launch.
pub fn restore_backup(path: &Path, password: &str, overwrite: bool) -> Result<String, String> {
    let file = std::fs::read(path).map_err(|e| format!("can't read backup: {e}"))?;
    let (zip_bytes, meta) = decrypt_payload_with_meta(password, &file)?;

    // The backup must belong to the currently active account. Legacy backups
    // without account metadata carry `None` and are accepted as-is (in the
    // single-account build the current account is always the default).
    if let Some(account) = &meta.account_id {
        if account.as_str() != crate::current_account_id() {
            return Err(format!(
                "this backup belongs to account '{account}', not the current account"
            ));
        }
    }

    // Stage into a clean temp folder, then validate before touching anything.
    let staging = restore_staging_dir();
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    if let Err(e) = extract_archive(&zip_bytes, &staging) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(e);
    }
    // Card 1: a container may carry a `.ccconfig` member. It is a side
    // channel, so it leaves the staging tree before the swap is armed.
    if let Err(e) = park_staged_env(&staging, &restore_env_path()) {
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_file(restore_env_path());
        return Err(e);
    }
    if !staging.join("data.db").exists() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err("not a C-Chat backup (missing data.db)".to_string());
    }
    // Open the staged database to verify it is structurally sound.
    if let Err(e) = db::Database::new(&staging.join("data.db")) {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("backup database is corrupt: {e}"));
    }

    let target_has_data = crate::current_data_dir().join("data.db").exists();
    if target_has_data && !overwrite {
        // Keep staging until the user confirms; data untouched.
        return Ok("confirm".to_string());
    }

    // Overwrite confirmed (or clean target): mark a pending swap.
    std::fs::write(restore_flag_path(), chrono::Utc::now().to_rfc3339())
        .map_err(|e| e.to_string())?;
    Ok("ready".to_string())
}

/// Cancel a staged restore and drop the staging folder. The parked
/// environment package goes with it: declining the restore declines its
/// environment too, otherwise a later import could apply settings from a
/// backup the user just refused.
pub fn cancel_restore() {
    let _ = std::fs::remove_dir_all(restore_staging_dir());
    let _ = std::fs::remove_file(restore_flag_path());
    let _ = std::fs::remove_file(restore_env_path());
}

/// Apply a staged restore during early startup (no live db connection yet).
/// Returns Ok(true) when a restore was applied, Ok(false) when nothing was
/// pending. Errors surface but never block startup.
pub fn apply_pending_restore() -> Result<bool, String> {
    let flag = restore_flag_path();
    if !flag.exists() {
        return Ok(false);
    }
    let staging = restore_staging_dir();
    info!("Pending restore detected (flag present)");
    if !staging.join("data.db").exists() {
        warn!("Pending restore present but staging missing; discarding");
        let _ = std::fs::remove_file(&flag);
        return Ok(false);
    }
    apply_swap(&staging, &crate::current_data_dir(), true)?;
    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_file(&flag);
    info!("Backup restore applied successfully");
    Ok(true)
}

/// Replace `target` with the contents of `staging`. Used both by the
/// restart-time pending swap and directly by tests (isolated working dir).
fn apply_swap(staging: &Path, target: &Path, write_marker: bool) -> Result<(), String> {
    // The swap runs right after the previous instance exited, but Tauri's
    // restart() spawns the new process before the old one fully releases its
    // SQLite file handles. On Windows a busy file makes remove_dir_all fail
    // instantly, so retry briefly to let the old process finish shutting down.
    let mut applied = false;
    for attempt in 1..=20 {
        if target.exists() {
            match std::fs::remove_dir_all(target) {
                Ok(()) => applied = true,
                Err(e) => {
                    if attempt == 20 {
                        return Err(format!(
                            "can't clear data dir (files still locked after retries): {e}"
                        ));
                    }
                    warn!(attempt, err = %e, "data dir locked, retrying");
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    continue;
                }
            }
        } else {
            applied = true;
        }
        break;
    }
    debug_assert!(applied);
    std::fs::create_dir_all(target).map_err(|e| e.to_string())?;
    copy_tree(staging, target)?;

    // Leave a one-shot success marker for the UI.
    if write_marker {
        std::fs::write(
            target.join(RESTORED_OK_FILE),
            chrono::Utc::now().to_rfc3339(),
        )
        .map_err(|e| e.to_string())?;
    }

    #[cfg(windows)]
    crate::mark_data_dir_hidden(target);

    Ok(())
}

pub fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    let entries =
        std::fs::read_dir(from).map_err(|e| format!("read {}: {e}", from.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let src = entry.path();
        let dst = to.join(entry.file_name());
        if src.is_dir() {
            std::fs::create_dir_all(&dst).map_err(|e| e.to_string())?;
            copy_tree(&src, &dst)?;
        } else {
            std::fs::copy(&src, &dst).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// One-shot success flag consumed by get_bootstrap.
pub fn consume_restored_ok_marker() -> bool {
    let p = crate::current_data_dir().join(RESTORED_OK_FILE);
    if p.exists() {
        let _ = std::fs::remove_file(&p);
        info!("Restore success marker consumed");
        true
    } else {
        false
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn seed_dir(dir: &Path) {
        std::fs::create_dir_all(dir.join("received/nested")).unwrap();
        std::fs::create_dir_all(dir.join("logs")).unwrap();
        std::fs::write(dir.join("data.db"), b"abcd").unwrap();
        std::fs::write(dir.join("data.db-wal"), b"wally").unwrap();
        std::fs::write(dir.join("identity.key"), [7u8; 32]).unwrap();
        std::fs::write(dir.join("received/nested/hello.txt"), b"hello").unwrap();
        std::fs::write(dir.join("x25519.key"), [9u8; 32]).unwrap();
        std::fs::write(dir.join("data.db-shm"), b"shm").unwrap();
    }

    #[test]
    fn encryption_roundtrip_and_wrong_password() {
        let salt_dir = std::env::temp_dir().join(format!("cchat-bak-round-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&salt_dir);
        std::fs::create_dir_all(&salt_dir).unwrap();
        seed_dir(&salt_dir);

        let zip = create_backup_bytes(&salt_dir).expect("pack");
        let blob = encrypt_payload("hunter2", &zip, "default").unwrap();

        // Roundtrip decrypt restores identical zip bytes.
        let decrypted = decrypt_payload("hunter2", &blob).expect("decrypt");
        assert_eq!(decrypted, zip);

        // The header records the account the backup belongs to.
        let (_, meta) = decrypt_payload_with_meta("hunter2", &blob).unwrap();
        assert_eq!(meta.account_id.as_deref(), Some("default"));

        // Wrong password must fail (and not be confused with a format error).
        assert!(decrypt_payload("wrong", &blob).is_err());

        // Header format detection.
        assert!(decrypt_payload("pw", b"steve").unwrap_err().contains(".ccdata"));
        let _ = std::fs::remove_dir_all(&salt_dir);
    }

    #[test]
    fn corrupt_ciphertext_is_rejected() {
        let data = b"some bytes".to_vec();
        let mut blob = encrypt_payload("pw", &data, "default").unwrap();
        let n = blob.len();
        blob[n - 5] ^= 0xff; // flip a byte inside the tag/cipher
        assert!(decrypt_payload("pw", &blob).is_err());
        assert!(decrypt_payload("other", &blob).is_err());
    }

    #[test]
    fn legacy_backup_without_account_meta_still_decrypts() {
        // A v1 backup written before account metadata must remain readable;
        // its header reports no account (treated as the current account).
        let data = b"legacy zip bytes".to_vec();
        let mut salt = [0u8; SALT_LEN];
        rand::thread_rng().fill_bytes(&mut salt);
        let nonce = random_nonce();
        let key = derive_key("pw", &salt);
        let cipher = Aes256Gcm::new_from_slice(&key).expect("cipher");
        let ct = cipher
            .encrypt(Nonce::from_slice(&nonce), &*data)
            .expect("encrypt");

        let mut blob = Vec::with_capacity(HEADER_LEN + ct.len());
        blob.extend_from_slice(MAGIC);
        blob.push(FORMAT_VERSION);
        blob.extend_from_slice(&salt);
        blob.extend_from_slice(&nonce);
        blob.extend_from_slice(&(data.len() as u64).to_le_bytes());
        blob.extend_from_slice(&ct);

        let (plain, meta) = decrypt_payload_with_meta("pw", &blob).unwrap();
        assert_eq!(plain, data);
        assert_eq!(meta.account_id, None);
        assert!(decrypt_payload("wrong", &blob).is_err());
    }

    #[test]
    fn archive_extraction_rejects_traversal() {
        assert!(sanitize_zip_name("../evil.txt").is_none());
        assert!(sanitize_zip_name("a/../../b").is_none());
        assert!(sanitize_zip_name("c:\\windows\\x").is_none());
        assert_eq!(
            sanitize_zip_name("folder/a b.txt"),
            Some(PathBuf::from("folder/a b.txt"))
        );
    }

    #[test]
    fn extract_matches_packed_tree() {
        let src = std::env::temp_dir().join(format!("cchat-bak-pack-{}", std::process::id()));
        let dst = std::env::temp_dir().join(format!("cchat-bak-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
        std::fs::create_dir_all(&src).unwrap();
        seed_dir(&src);

        let zip = create_backup_bytes(&src).unwrap();
        let count = extract_archive(&zip, &dst).unwrap();
        assert!(count >= 6);
        assert_eq!(std::fs::read(dst.join("received/nested/hello.txt")).unwrap(), b"hello");
        assert_eq!(std::fs::read(dst.join("identity.key")).unwrap(), [7u8; 32]);
        // Traversal entries must never surface in the destination.
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
    }

    #[test]
    fn end_to_end_restore_replaces_target() {
        let tid = std::process::id();
        let home = std::env::temp_dir().join(format!("cchat-bak-e2e-{}", tid));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();

        // Seed the "old" account data that we want to replace.
        let old_db = home.join("data.db");
        std::fs::write(&old_db, b"OLD-ACCOUNT-DATA").unwrap();

        // Build a backup from a *different* folder representing the backup author.
        let src_dir = std::env::temp_dir().join(format!("cchat-bak-e2e-src-{}", tid));
        let _ = std::fs::remove_dir_all(&src_dir);
        std::fs::create_dir_all(&src_dir).unwrap();
        // Use a real, structurally valid SQLite database so the restore-time
        // validation accepts it (mimicking a genuine backup).
        let _ = db::Database::new(&src_dir.join("data.db")).unwrap();
        std::fs::write(src_dir.join("identity.key"), [7u8; 32]).unwrap();
        let backup_bytes = {
            let zip = create_backup_bytes(&src_dir).unwrap();
            encrypt_payload("pw123", &zip, "default").unwrap()
        };
        let backup_path = std::env::temp_dir().join(format!("cchat-bak-e2e-file-{}.ccdata", tid));
        std::fs::write(&backup_path, &backup_bytes).unwrap();

        // The restore staging dir mirrors exactly what the app would stage.
        let staging = std::env::temp_dir().join(format!("cchat-bak-e2e-staging-{}", tid));
        let _ = std::fs::remove_dir_all(&staging);
        let zip = decrypt_payload("pw123", &backup_bytes).unwrap();
        extract_archive(&zip, &staging).unwrap();

        // Swap staging into the target via the same code path used at restart.
        apply_swap(&staging, &home, true).unwrap();
        assert!(home.join(RESTORED_OK_FILE).exists(), "success marker written");
        // The old account data must now be gone, replaced by the backup content.
        assert_ne!(std::fs::read(&old_db).unwrap(), b"OLD-ACCOUNT-DATA");
        assert_eq!(
            std::fs::read(home.join("identity.key")).unwrap(),
            [7u8; 32]
        );
        // The restored data.db must open as a real database (WAL pragma applied).
        assert!(db::Database::new(&home.join("data.db")).is_ok());

        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&src_dir);
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_file(&backup_path);
    }

    #[test]
    fn env_package_rides_inside_backup_and_never_lands_in_the_data_folder() {
        let tid = std::process::id();
        let src = std::env::temp_dir().join(format!("cchat-bak-env-src-{tid}"));
        let dst = std::env::temp_dir().join(format!("cchat-bak-env-dst-{tid}"));
        let parked = std::env::temp_dir().join(format!("cchat-bak-env-parked-{tid}.ccconfig"));
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
        let _ = std::fs::remove_file(&parked);
        std::fs::create_dir_all(&src).unwrap();
        seed_dir(&src);
        // A stray package already in the data folder must not shadow the
        // embedded one (reserved member, skipped at pack time).
        std::fs::create_dir_all(src.join("env")).unwrap();
        std::fs::write(src.join(ENV_MEMBER), b"STRAY").unwrap();

        let env = b"PK\x03\x04embedded-ccconfig".to_vec();
        let zip = create_backup_with_env(&src, Some(&env)).unwrap();
        extract_archive(&zip, &dst).unwrap();

        // Exactly the embedded bytes, and the rest of the tree is intact.
        assert_eq!(std::fs::read(dst.join(ENV_MEMBER)).unwrap(), env);
        assert_eq!(
            std::fs::read(dst.join("received/nested/hello.txt")).unwrap(),
            b"hello"
        );

        // Restore-time parking: the member leaves the staging tree ...
        assert!(park_staged_env(&dst, &parked).unwrap());
        assert!(!dst.join(ENV_MEMBER).exists());
        assert!(!dst.join("env").exists(), "empty reserved dir is removed");
        // ... and is byte-identical where the import step will find it.
        assert_eq!(std::fs::read(&parked).unwrap(), env);

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
        let _ = std::fs::remove_file(&parked);
    }

    #[test]
    fn backup_without_env_carries_no_member_and_parks_nothing() {
        let tid = std::process::id();
        let src = std::env::temp_dir().join(format!("cchat-bak-noenv-src-{tid}"));
        let dst = std::env::temp_dir().join(format!("cchat-bak-noenv-dst-{tid}"));
        let parked = std::env::temp_dir().join(format!("cchat-bak-noenv-parked-{tid}.ccconfig"));
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
        let _ = std::fs::remove_file(&parked);
        std::fs::create_dir_all(&src).unwrap();
        seed_dir(&src);

        let zip = create_backup_bytes(&src).unwrap();
        extract_archive(&zip, &dst).unwrap();
        assert!(!dst.join(ENV_MEMBER).exists());
        assert!(!park_staged_env(&dst, &parked).unwrap());
        assert!(!parked.exists());

        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_dir_all(&dst);
    }

    #[test]
    fn oversized_env_package_is_refused_at_pack_time() {
        let tid = std::process::id();
        let src = std::env::temp_dir().join(format!("cchat-bak-bigenv-{tid}"));
        let _ = std::fs::remove_dir_all(&src);
        std::fs::create_dir_all(&src).unwrap();
        seed_dir(&src);

        assert!(create_backup_with_env(&src, Some(b"")).is_err());
        let huge = vec![0u8; MAX_ENV_BYTES as usize + 1];
        assert!(create_backup_with_env(&src, Some(&huge)).is_err());

        let _ = std::fs::remove_dir_all(&src);
    }
}