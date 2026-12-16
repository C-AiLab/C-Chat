//! `.ccconfig` — portable environment packages (B0 design → B1 implementation).
//!
//! Scope (CONFIG_PORTABILITY_DESIGN.md): migrate the *environment* — settings,
//! plugin manifest + three-state grants, UI preferences — never identity or
//! content (keys / messages / fingerprints / audit stay behind; `.ccdata` is
//! and remains the channel for those).
//!
//! Format (D1-D5):
//!   `*.ccconfig` = ZIP with a strict entry whitelist — `manifest.json` plus
//!   exactly one of `payload.json` (plaintext) / `payload.bin` (encrypted
//!   envelope). One extra entry ⇒ the whole package is rejected.
//!   * `manifest.json` — strict (`deny_unknown_fields`): format_version,
//!     generator, encrypted, sections[{name, schema_version, sha256}],
//!     payload_sha256. It is always plaintext so the UI can ask for a
//!     password before decryption.
//!   * payload — tolerant read / strict write (D5): section structs do NOT
//!     use `deny_unknown_fields`, so a newer writer's extra fields are
//!     dropped by an older reader's serde instead of failing the package.
//!     Section hashes are computed over a canonical JSON form (sorted keys)
//!     so they are independent of the writer's field order.
//!   * encrypted envelope (D2): `magic "CCCFG" | ver | salt16 | nonce12 |
//!     payload_len u64 ‖ AES-256-GCM(Argon2id(pw,salt), payload.json)` — the
//!     same primitives as `.ccdata` (crate::backup::derive_config_key).
//!
//! Import (D9): two commands — `preview_config_import` (parse + validate +
//! migration + conflict computation, ZERO writes, one-shot token) and
//! `apply_config_import` (single SQLite transaction, all-or-nothing).
//!
//! Red lines enforced here:
//!   * keys/messages/fingerprints/audit are never read for export (pure
//!     whitelist) and never written on import;
//!   * `compliance_accepted` is not exported and not restored (§9-4);
//!   * tier-4 (L4) rows import as `state=disabled` with a re-authorization
//!     note — the password-ticket + fingerprint ritual cannot be short-
//!     circuited by an import (§4, §7-3);
//!   * nothing from the package is ever executed (data, not code).

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use aes_gcm::{aead::Aead, Aes256Gcm, KeyInit, Nonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::CompressionMethod;

use crate::account::AccountManager;
use crate::db::Database;
use crate::permissions::{effective_tier, risk_of, PermissionState, HOST_VERSION};
use crate::AppState;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Format version this build writes and understands.
pub const FORMAT_VERSION: u32 = 1;

const GENERATOR: &str = concat!("c-chat/", env!("CARGO_PKG_VERSION"));

/// Settings-table whitelist (§3). `compliance_accepted` is deliberately NOT
/// here — legal confirmations happen per machine (§9-4).
pub const SETTING_KEYS: &[&str] = &["privacy_mode", "relay_addr", "language"];

/// WebView localStorage whitelist (§3), collected by the frontend.
/// `cchat-dev-mode` is deliberately NOT here: developer mode is a per-account,
/// per-machine stance and must never travel inside an export package.
pub const UI_PREF_KEYS: &[&str] = &[
    "cchat-lang",
    "cchat-dark",
    "cchat-theme-color",
    "cchat-texture",
    "cchat-notify-content",
    "cchat-muted-chats",
];

/// Sections this host knows how to read. Anything else in a package is
/// skipped (and reported) — forward compatibility for future sections such
/// as the v1.1 `plugin_storage` slot (§9-1).
fn current_section_schemas() -> BTreeMap<&'static str, u32> {
    [("ui_prefs", 1), ("profile_settings", 1), ("plugins", 1)]
        .into_iter()
        .collect()
}

// Package limits — installer-grade, mirroring plugins/mod.rs (§6 "复用面").
const MAX_PACKAGE_TOTAL: u64 = 20 * 1024 * 1024;
const MAX_ENTRY: u64 = 16 * 1024 * 1024;
/// Whole-file cap before reading (zip overhead on top of MAX_PACKAGE_TOTAL).
const MAX_FILE: u64 = 24 * 1024 * 1024;
const MAX_UI_VALUE: usize = 8 * 1024;
const MAX_UI_TOTAL: usize = 64 * 1024;
const MAX_SETTING_VALUE: usize = 4 * 1024;
const MAX_MANIFEST_JSON: usize = 64 * 1024;
const MAX_PLUGINS: usize = 256;
const MAX_PLUGIN_ID_LEN: usize = 128;

// Encrypted envelope (D2).
const ENV_MAGIC: &[u8; 5] = b"CCCFG";
const ENV_VERSION: u8 = 1;
const SALT_LEN: usize = 16;
const NONCE_LEN: usize = 12;
const ENV_HEADER_LEN: usize = ENV_MAGIC.len() + 1 + SALT_LEN + NONCE_LEN + 8;

// fault_note markers (§4).
pub const NOTE_AWAITING_PACKAGE: &str = "config-import: awaiting package";
pub const NOTE_L4_REAUTH: &str = "config-import: re-authorization required (L4)";

/// Preview tokens live in memory only and expire so a forgotten dialog can
/// never accumulate.
const TOKEN_TTL: Duration = Duration::from_secs(15 * 60);

// ---------------------------------------------------------------------------
// Migration machinery (D5): function chains, v1 ships empty
// ---------------------------------------------------------------------------

/// One step of the format migration chain. A step mutates the raw payload
/// JSON (before typed parsing); `from`/`to` are `format_version` values.
/// v1 is the oldest version, so the production chain is empty — the
/// framework exists so v1.1+ can register steps without touching readers.
pub(crate) struct FormatMigration {
    pub from: u32,
    pub to: u32,
    pub transform: fn(&mut Value) -> Result<(), String>,
}

/// One step of a section-level schema migration (e.g. ui_prefs schema 1→2).
pub(crate) struct SectionMigration {
    pub name: &'static str,
    pub from: u32,
    pub to: u32,
    pub transform: fn(&mut Value) -> Result<(), String>,
}

const FORMAT_MIGRATIONS: &[FormatMigration] = &[];
const SECTION_MIGRATIONS: &[SectionMigration] = &[];

fn migrate_format(
    payload: &mut Value,
    from: u32,
    to: u32,
    chain: &[FormatMigration],
) -> Result<(), String> {
    let mut v = from;
    while v < to {
        let Some(step) = chain.iter().find(|s| s.from == v) else {
            return Err(format!("no migration path from format_version {v} to {to}"));
        };
        (step.transform)(payload)?;
        v = step.to;
    }
    Ok(())
}

fn migrate_section(
    name: &str,
    from: u32,
    to: u32,
    value: &mut Value,
    chain: &[SectionMigration],
) -> Result<(), String> {
    let mut v = from;
    while v < to {
        let Some(step) = chain.iter().find(|s| s.name == name && s.from == v) else {
            return Err(format!(
                "no migration path for section {name} from schema {v} to {to}"
            ));
        };
        (step.transform)(value)?;
        if let Some(obj) = value.as_object_mut() {
            obj.insert("schema_version".into(), Value::from(step.to));
        }
        v = step.to;
    }
    Ok(())
}

/// Reader configuration. Production uses [`current_read_params`]; tests
/// inject hypothetical future readers (e.g. a v2 host reading a v1 package)
/// to prove the migration machinery.
struct ReadParams<'a> {
    max_format: u32,
    format_chain: &'a [FormatMigration],
    section_chain: &'a [SectionMigration],
    section_current: BTreeMap<&'a str, u32>,
}

fn current_read_params() -> ReadParams<'static> {
    ReadParams {
        max_format: FORMAT_VERSION,
        format_chain: FORMAT_MIGRATIONS,
        section_chain: SECTION_MIGRATIONS,
        section_current: current_section_schemas(),
    }
}

// ---------------------------------------------------------------------------
// Schema
// ---------------------------------------------------------------------------

/// `manifest.json` — STRICT envelope (`deny_unknown_fields`). It is the
/// structural trust anchor of the package: unknown fields, missing fields or
/// wrong types reject the whole archive (D5). Section payloads are the
/// tolerant side (see module docs).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageManifest {
    pub format_version: u32,
    pub generator: String,
    pub encrypted: bool,
    pub sections: Vec<SectionRef>,
    pub payload_sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SectionRef {
    pub name: String,
    pub schema_version: u32,
    pub sha256: String,
}

/// `payload.json` — tolerant read (no `deny_unknown_fields` on sections),
/// strict write (only the fields defined below are ever emitted).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Payload {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_prefs: Option<UiPrefsSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_settings: Option<ProfileSettingsSection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugins: Option<PluginsSection>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UiPrefsSection {
    pub schema_version: u32,
    pub prefs: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProfileSettingsSection {
    pub schema_version: u32,
    pub settings: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PluginsSection {
    pub schema_version: u32,
    pub plugins: Vec<PluginEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PluginEntry {
    pub id: String,
    pub version: String,
    pub tier: u32,
    pub ext_kind: String,
    /// As recorded on the source machine ("enabled" | "disabled" |
    /// "quarantined"). Import maps it through [`import_state_for`] — it is
    /// never written verbatim.
    pub state: String,
    /// Verbatim plugin.json from the source machine (carried as data; the
    /// manifest schema validator was removed with the plugin subsystem —
    /// the import side now does structural checks only, see
    /// `validate_plugin_entry`).
    pub manifest_json: String,
    /// permission → "allow" | "ask" | "deny" (three-state, migration 008).
    pub grants: BTreeMap<String, String>,
}

// ---------------------------------------------------------------------------
// Canonical JSON + hashing
// ---------------------------------------------------------------------------

/// Deterministic JSON form: object keys sorted, compact separators, arrays
/// keep order (order is semantic). Used for section hashing so integrity is
/// independent of the writer's field order (§6 / D3).
fn canonical_json(v: &Value) -> Vec<u8> {
    let mut out = String::new();
    write_canonical(v, &mut out);
    out.into_bytes()
}

fn write_canonical(v: &Value, out: &mut String) {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).expect("key serializes"));
                out.push(':');
                write_canonical(&map[*k], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        prim => out.push_str(&serde_json::to_string(prim).expect("primitive serializes")),
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

fn section_hash<T: Serialize>(section: &T) -> Result<String, String> {
    let v = serde_json::to_value(section).map_err(|e| e.to_string())?;
    Ok(sha256_hex(&canonical_json(&v)))
}

// ---------------------------------------------------------------------------
// Encrypted envelope (D2 — same primitives as .ccdata)
// ---------------------------------------------------------------------------

fn encrypt_envelope(password: &str, plain: &[u8]) -> Result<Vec<u8>, String> {
    let mut salt = [0u8; SALT_LEN];
    rand::thread_rng().fill_bytes(&mut salt);
    let mut nonce = [0u8; NONCE_LEN];
    rand::thread_rng().fill_bytes(&mut nonce);
    let key = crate::backup::derive_config_key(password, &salt);
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| format!("cipher init: {e}"))?;
    let ct = cipher
        .encrypt(Nonce::from_slice(&nonce), plain)
        .map_err(|_| "encryption failed".to_string())?;

    let mut out = Vec::with_capacity(ENV_HEADER_LEN + ct.len());
    out.extend_from_slice(ENV_MAGIC);
    out.push(ENV_VERSION);
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&(plain.len() as u64).to_le_bytes());
    out.extend_from_slice(&ct);
    Ok(out)
}

fn decrypt_envelope(password: &str, blob: &[u8]) -> Result<Vec<u8>, String> {
    if blob.len() < ENV_HEADER_LEN || &blob[..ENV_MAGIC.len()] != ENV_MAGIC {
        return Err("not an encrypted C-Chat config payload".into());
    }
    if blob[ENV_MAGIC.len()] != ENV_VERSION {
        return Err(format!(
            "unsupported config envelope version {}",
            blob[ENV_MAGIC.len()]
        ));
    }
    let mut off = ENV_MAGIC.len() + 1;
    let salt = &blob[off..off + SALT_LEN];
    off += SALT_LEN;
    let nonce = &blob[off..off + NONCE_LEN];
    off += NONCE_LEN;
    let payload_len = u64::from_le_bytes(
        blob[off..off + 8]
            .try_into()
            .map_err(|_| "corrupt config envelope".to_string())?,
    ) as usize;
    off += 8;
    let ct = &blob[off..];
    if ct.len() < payload_len + 16 {
        return Err("corrupt config payload".into());
    }
    let ct = &ct[..payload_len + 16];
    let key = crate::backup::derive_config_key(password, salt);
    let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| format!("cipher init: {e}"))?;
    cipher
        .decrypt(Nonce::from_slice(nonce), ct)
        .map_err(|_| "wrong password or corrupt package".to_string())
}

// ---------------------------------------------------------------------------
// Export (D10)
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
pub struct ExportOutcome {
    pub settings_count: usize,
    pub plugins_count: usize,
    pub ui_prefs_count: usize,
    /// Non-whitelist (or non-string) keys the frontend tried to smuggle in;
    /// dropped, not exported.
    pub dropped_ui_keys: usize,
    pub encrypted: bool,
    pub path: String,
}

/// Collect the ui_prefs the frontend gathered, filtered to the whitelist.
/// Values must be strings (localStorage semantics); everything else drops.
fn collect_ui_prefs(json: &str) -> Result<(BTreeMap<String, String>, usize), String> {
    let v: Value =
        serde_json::from_str(json).map_err(|_| "ui_prefs is not valid JSON".to_string())?;
    let Value::Object(map) = v else {
        return Err("ui_prefs must be a JSON object".into());
    };
    let mut out = BTreeMap::new();
    let mut total = 0usize;
    for key in UI_PREF_KEYS {
        if let Some(val) = map.get(*key) {
            match val {
                Value::String(s) if s.len() <= MAX_UI_VALUE => {
                    total += s.len();
                    out.insert(key.to_string(), s.clone());
                }
                Value::String(_) => {
                    return Err(format!(
                        "ui pref {key} is too large (max {MAX_UI_VALUE} bytes)"
                    ))
                }
                _ => {}
            }
        }
    }
    if total > MAX_UI_TOTAL {
        return Err(format!("ui prefs exceed {MAX_UI_TOTAL} bytes in total"));
    }
    let dropped = map.len() - out.len();
    Ok((out, dropped))
}

/// Settings whitelist read. Only [`SETTING_KEYS`] is ever selected —
/// `compliance_accepted` and anything else stays behind by construction.
fn collect_settings(db: &Database) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for key in SETTING_KEYS {
        if let Some(v) = crate::user::get_setting(db, key) {
            if v.len() > MAX_SETTING_VALUE {
                return Err(format!("setting {key} is too large"));
            }
            out.insert(key.to_string(), v);
        }
    }
    Ok(out)
}

fn collect_plugins(db: &Database) -> Result<Vec<PluginEntry>, String> {
    // Column-driven since the plugin-subsystem excision: `version`, `tier`
    // and `ext_kind` are read from the legacy registry columns (they were
    // written by the installer from the parsed manifest, so for every row
    // the old code ever produced this yields the same entry — the
    // manifest_json itself is carried verbatim, no longer re-parsed).
    let rows = db
        .query_all(
            "SELECT id, version, manifest_json, state, tier, ext_kind FROM plugins ORDER BY id",
            &[],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<i64>>(4)?.unwrap_or(1) as u32,
                    r.get::<_, Option<String>>(5)?.unwrap_or_else(|| "plugin".into()),
                ))
            },
        )
        .map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    for (id, version, manifest_json, state, tier, ext_kind) in rows {
        if id.len() > MAX_PLUGIN_ID_LEN || manifest_json.len() > MAX_MANIFEST_JSON {
            // Defensive: rows were validated at install time; anything odd
            // here is skipped rather than blocking the export.
            continue;
        }
        let grants = db
            .query_all(
                "SELECT permission, state FROM plugin_grants WHERE plugin_id = ?1 ORDER BY permission",
                &[&id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .map_err(|e| e.to_string())?
            .into_iter()
            .collect();
        out.push(PluginEntry {
            id,
            version,
            tier: effective_tier(tier),
            ext_kind,
            state,
            manifest_json,
            grants,
        });
    }
    if out.len() > MAX_PLUGINS {
        return Err(format!("too many installed plugins (max {MAX_PLUGINS})"));
    }
    Ok(out)
}

/// Append the `.ccconfig` extension when missing (mirrors backup::ensure_extension).
fn ensure_ccconfig_extension(path: &str) -> String {
    let path = path.trim().trim_matches('"').to_string();
    if Path::new(&path)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        == Some("ccconfig".into())
    {
        path
    } else {
        format!("{path}.ccconfig")
    }
}

/// Core export: read the two DB sections of `db`, merge the frontend's
/// ui_prefs, pack deterministically (BTreeMap keys, struct field order) and
/// write atomically. `password` switches the package to the encrypted
/// envelope; it exists in memory only.
pub(crate) fn export_to(
    db: &Database,
    ui_prefs_json: &str,
    dest: &Path,
    password: Option<&str>,
) -> Result<ExportOutcome, String> {
    let packed = pack_package(db, ui_prefs_json, password)?;
    crate::write_atomic(dest, &packed.bytes).map_err(|e| e.to_string())?;

    Ok(ExportOutcome {
        settings_count: packed.settings_count,
        plugins_count: packed.plugins_count,
        ui_prefs_count: packed.ui_prefs_count,
        dropped_ui_keys: packed.dropped_ui_keys,
        encrypted: packed.encrypted,
        path: dest.display().to_string(),
    })
}

/// A packed package: the zip bytes plus the counts the outcome reports.
struct PackedPackage {
    bytes: Vec<u8>,
    settings_count: usize,
    plugins_count: usize,
    ui_prefs_count: usize,
    dropped_ui_keys: usize,
    encrypted: bool,
}

/// Build a `.ccconfig` package in memory for embedding inside a `.ccdata`
/// backup (card 1). Always the plaintext payload: the container encrypts the
/// whole zip with the account password, and a second Argon2id envelope with
/// the same password would only add work without adding a boundary.
pub(crate) fn build_env_package(db: &Database, ui_prefs_json: &str) -> Result<Vec<u8>, String> {
    pack_package(db, ui_prefs_json, None).map(|p| p.bytes)
}

/// Core export: read the two DB sections of `db`, merge the frontend's
/// ui_prefs, pack deterministically (BTreeMap keys, struct field order).
/// `password` switches the package to the encrypted envelope; it exists in
/// memory only.
fn pack_package(
    db: &Database,
    ui_prefs_json: &str,
    password: Option<&str>,
) -> Result<PackedPackage, String> {
    let (ui_prefs, dropped_ui_keys) = collect_ui_prefs(ui_prefs_json)?;
    let settings = collect_settings(db)?;
    let plugins = collect_plugins(db)?;

    let ui_sec = UiPrefsSection {
        schema_version: 1,
        prefs: ui_prefs.clone(),
    };
    let st_sec = ProfileSettingsSection {
        schema_version: 1,
        settings: settings.clone(),
    };
    let pl_sec = PluginsSection {
        schema_version: 1,
        plugins: plugins.clone(),
    };
    let payload = Payload {
        ui_prefs: Some(ui_sec),
        profile_settings: Some(st_sec),
        plugins: Some(pl_sec),
    };
    let payload_bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;

    let manifest = PackageManifest {
        format_version: FORMAT_VERSION,
        generator: GENERATOR.to_string(),
        encrypted: password.is_some(),
        sections: vec![
            SectionRef {
                name: "ui_prefs".into(),
                schema_version: 1,
                sha256: section_hash(&payload.ui_prefs)?,
            },
            SectionRef {
                name: "profile_settings".into(),
                schema_version: 1,
                sha256: section_hash(&payload.profile_settings)?,
            },
            SectionRef {
                name: "plugins".into(),
                schema_version: 1,
                sha256: section_hash(&payload.plugins)?,
            },
        ],
        payload_sha256: sha256_hex(&payload_bytes),
    };
    let manifest_bytes = serde_json::to_vec(&manifest).map_err(|e| e.to_string())?;

    let mut zip_buf = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut zip_buf);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.start_file("manifest.json", options)
            .map_err(|e| e.to_string())?;
        zip.write_all(&manifest_bytes).map_err(|e| e.to_string())?;
        match password {
            Some(pw) => {
                let env = encrypt_envelope(pw, &payload_bytes)?;
                zip.start_file("payload.bin", options)
                    .map_err(|e| e.to_string())?;
                zip.write_all(&env).map_err(|e| e.to_string())?;
            }
            None => {
                zip.start_file("payload.json", options)
                    .map_err(|e| e.to_string())?;
                zip.write_all(&payload_bytes).map_err(|e| e.to_string())?;
            }
        }
        zip.finish().map_err(|e| e.to_string())?;
    }
    Ok(PackedPackage {
        bytes: zip_buf.into_inner(),
        settings_count: settings.len(),
        plugins_count: plugins.len(),
        ui_prefs_count: ui_prefs.len(),
        dropped_ui_keys,
        encrypted: password.is_some(),
    })
}

// ---------------------------------------------------------------------------
// Package reading: zip whitelist → manifest gate → decrypt → hashes →
// migration chains → tolerant typed parse → row validation
// ---------------------------------------------------------------------------

struct ParsedPackage {
    manifest: PackageManifest,
    payload: Payload,
    skipped: Vec<SkippedSection>,
    warnings: Vec<String>,
}

impl std::fmt::Debug for ParsedPackage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParsedPackage")
            .field("manifest", &self.manifest)
            .field("skipped", &self.skipped)
            .field("warnings", &self.warnings)
            .finish_non_exhaustive()
    }
}

/// Read the three-entry-whitelisted zip. Returns
/// (manifest bytes, payload blob, payload was `payload.bin`).
fn read_zip_entries(bytes: &[u8]) -> Result<(Vec<u8>, Vec<u8>, bool), String> {
    let reader = std::io::Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(reader)
        .map_err(|_| "invalid .ccconfig package (not a zip)".to_string())?;
    if archive.len() == 0 {
        return Err("package is empty".into());
    }
    if archive.len() > 3 {
        return Err(format!(
            "unexpected entries in package ({} > 3)",
            archive.len()
        ));
    }
    let mut manifest: Option<Vec<u8>> = None;
    let mut payload_json: Option<Vec<u8>> = None;
    let mut payload_bin: Option<Vec<u8>> = None;
    let mut seen = BTreeSet::new();
    let mut total: u64 = 0;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("corrupt zip entry: {e}"))?;
        if entry.is_dir() {
            return Err("unexpected directory entry in package".into());
        }
        let name = entry
            .name()
            .map_err(|e| format!("corrupt zip entry name: {e}"))?
            .to_string();
        if !seen.insert(name.clone()) {
            return Err(format!("duplicate entry in package: {name}"));
        }
        let size = entry.size();
        total += size;
        if total > MAX_PACKAGE_TOTAL {
            return Err("package too large".into());
        }
        if size > MAX_ENTRY {
            return Err(format!("package entry {name} is too large"));
        }
        let mut buf = Vec::with_capacity(size as usize);
        entry
            .read_to_end(&mut buf)
            .map_err(|e| format!("read {name}: {e}"))?; // CRC failures surface here
        match name.as_str() {
            "manifest.json" => manifest = Some(buf),
            "payload.json" => payload_json = Some(buf),
            "payload.bin" => payload_bin = Some(buf),
            _ => return Err(format!("unexpected entry in package: {name}")),
        }
    }
    let manifest = manifest.ok_or("package is missing manifest.json")?;
    if payload_json.is_some() && payload_bin.is_some() {
        return Err("package carries both payload.json and payload.bin".into());
    }
    let was_bin = payload_bin.is_some();
    let payload = payload_json
        .or(payload_bin)
        .ok_or("package is missing its payload (payload.json / payload.bin)")?;
    Ok((manifest, payload, was_bin))
}

/// Parse and fully validate a package. Zero writes; pure given the bytes.
fn parse_package(
    bytes: &[u8],
    password: Option<&str>,
    params: &ReadParams,
) -> Result<ParsedPackage, String> {
    let (manifest_bytes, payload_blob, was_bin) = read_zip_entries(bytes)?;
    let manifest: PackageManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| format!("invalid manifest.json: {e}"))?;

    if manifest.format_version == 0 {
        return Err("invalid format_version 0".into());
    }
    if manifest.format_version > params.max_format {
        return Err(format!(
            "package format_version {} is newer than this C-Chat supports ({}) — upgrade C-Chat first",
            manifest.format_version, params.max_format
        ));
    }
    if manifest.encrypted && !was_bin {
        return Err("manifest says encrypted but the payload entry is payload.json".into());
    }
    if !manifest.encrypted && was_bin {
        return Err("manifest says plaintext but the payload entry is payload.bin".into());
    }
    // A password offered for a plaintext package is simply unused.
    let payload_bytes = if manifest.encrypted {
        let pw = password.ok_or("password required: this package is password-encrypted")?;
        decrypt_envelope(pw, &payload_blob)?
    } else {
        payload_blob
    };
    if sha256_hex(&payload_bytes) != manifest.payload_sha256 {
        return Err("payload integrity check failed (sha256 mismatch)".into());
    }

    let mut value: Value =
        serde_json::from_slice(&payload_bytes).map_err(|e| format!("invalid payload: {e}"))?;

    // Section cross-check + hash verification + schema gates. This runs on
    // the payload AS WRITTEN: integrity is proven before any migration
    // transforms the sections (a migrated section would no longer match its
    // as-written hash, by design).
    let mut skipped: Vec<SkippedSection> = Vec::new();
    let declared: BTreeMap<&str, &SectionRef> = manifest
        .sections
        .iter()
        .map(|s| (s.name.as_str(), s))
        .collect();
    let Value::Object(map) = &mut value else {
        return Err("payload must be a JSON object".into());
    };

    // Payload sections the manifest does not declare.
    let keys: Vec<String> = map.keys().cloned().collect();
    for k in keys {
        if declared.contains_key(k.as_str()) {
            continue;
        }
        if params.section_current.contains_key(k.as_str()) {
            // A section we understand but cannot verify — reject.
            return Err(format!(
                "section {k} is present in the payload but not declared in manifest.json"
            ));
        }
        // Future writer's section we do not know: drop it, keep going (D5).
        map.remove(&k);
        skipped.push(SkippedSection {
            name: k,
            reason: "unknown_section".into(),
        });
    }

    // Declared sections: verify + gate. Kept sections STAY in the map
    // (their hash was verified already) so format-migration steps can see
    // and rewrite them; the section-schema migration runs afterwards.
    let mut kept: Vec<(String, u32)> = Vec::new();
    let names: Vec<String> = declared.keys().map(|s| s.to_string()).collect();
    for name in names {
        let sec_ref = declared[name.as_str()];
        let Some(current) = params.section_current.get(name.as_str()).copied() else {
            // Declared but unknown to this host (future section slot).
            map.remove(&name);
            skipped.push(SkippedSection {
                name: name.clone(),
                reason: "unknown_section".into(),
            });
            continue;
        };
        let Some(section_value) = map.get(&name) else {
            skipped.push(SkippedSection {
                name: name.clone(),
                reason: "missing_from_payload".into(),
            });
            continue;
        };
        // Integrity of the section AS WRITTEN (canonical form, unknown
        // fields included — tampering anywhere inside shows up here).
        if sha256_hex(&canonical_json(section_value)) != sec_ref.sha256 {
            return Err(format!("section {name}: sha256 mismatch"));
        }
        let schema = section_value
            .get("schema_version")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("section {name}: missing schema_version"))?
            as u32;
        if schema != sec_ref.schema_version {
            return Err(format!(
                "section {name}: manifest/payload schema_version mismatch ({schema} vs {})",
                sec_ref.schema_version
            ));
        }
        if schema > current {
            // Newer section schema: skip + report (partial import, D5).
            map.remove(&name);
            skipped.push(SkippedSection {
                name: name.clone(),
                reason: "schema_too_new".into(),
            });
            continue;
        }
        kept.push((name, schema));
    }

    // Format migration chain (old package, newer reader) — sections were
    // already integrity-verified above, so transforms are free to rewrite.
    if manifest.format_version < params.max_format {
        migrate_format(
            &mut value,
            manifest.format_version,
            params.max_format,
            params.format_chain,
        )?;
    }

    // Section schema migration for older sections.
    for (name, schema) in kept {
        let current = params
            .section_current
            .get(name.as_str())
            .copied()
            .expect("kept sections are known");
        if schema < current {
            if let Some(section) = value.get_mut(&name) {
                migrate_section(&name, schema, current, section, params.section_chain)?;
            }
        }
    }

    if let Some(p) = value
        .get("plugins")
        .and_then(|v| v.get("plugins"))
        .and_then(Value::as_array)
    {
        if p.len() > MAX_PLUGINS {
            return Err(format!("too many plugin entries (max {MAX_PLUGINS})"));
        }
    }

    // Tolerant typed parse (unknown fields inside sections are dropped).
    let mut payload: Payload =
        serde_json::from_value(value).map_err(|e| format!("invalid payload sections: {e}"))?;

    let mut warnings = Vec::new();
    sanitize_sections(&mut payload, &mut warnings);
    validate_plugins(&mut payload, &mut warnings);
    Ok(ParsedPackage {
        manifest,
        payload,
        skipped,
        warnings,
    })
}

/// Whitelist enforcement on the untrusted payload: settings/ui-pref keys are
/// dropped (with a warning) instead of ever reaching the apply path.
fn sanitize_sections(payload: &mut Payload, warnings: &mut Vec<String>) {
    if let Some(sec) = &mut payload.profile_settings {
        let before = sec.settings.len();
        sec.settings
            .retain(|k, _| SETTING_KEYS.contains(&k.as_str()));
        if sec.settings.len() != before {
            warnings.push(format!(
                "{} non-whitelisted setting key(s) in the package were ignored",
                before - sec.settings.len()
            ));
        }
    }
    if let Some(sec) = &mut payload.ui_prefs {
        let before = sec.prefs.len();
        sec.prefs.retain(|k, _| UI_PREF_KEYS.contains(&k.as_str()));
        if sec.prefs.len() != before {
            warnings.push(format!(
                "{} non-whitelisted ui pref key(s) in the package were ignored",
                before - sec.prefs.len()
            ));
        }
    }
}

/// Per-row plugin validation. Bad rows are SKIPPED with a warning (§8:
/// "导入侧按 manifest_json 重校验拒绝该插件行"), the package stays importable.
fn validate_plugins(payload: &mut Payload, warnings: &mut Vec<String>) {
    let Some(sec) = payload.plugins.as_mut() else {
        return;
    };
    let mut seen = BTreeSet::new();
    let mut poisoned = BTreeSet::new();
    let mut kept: Vec<PluginEntry> = Vec::new();
    for entry in sec.plugins.drain(..) {
        if poisoned.contains(&entry.id) {
            continue;
        }
        if seen.contains(&entry.id) {
            poisoned.insert(entry.id.clone());
            kept.retain(|e| e.id != entry.id);
            warnings.push(format!(
                "plugin {}: duplicate id in package — all of its entries skipped",
                entry.id
            ));
            continue;
        }
        seen.insert(entry.id.clone());
        match validate_plugin_entry(&entry) {
            Ok(()) => kept.push(entry),
            Err(e) => warnings.push(format!("plugin {} skipped: {e}", entry.id)),
        }
    }
    sec.plugins = kept;
}

fn validate_plugin_entry(e: &PluginEntry) -> Result<(), String> {
    if e.id.len() > MAX_PLUGIN_ID_LEN {
        return Err("id too long".into());
    }
    if e.manifest_json.len() > MAX_MANIFEST_JSON {
        return Err("manifest_json too large".into());
    }
    if !matches!(e.state.as_str(), "enabled" | "disabled" | "quarantined") {
        return Err(format!("invalid state {:?}", e.state));
    }
    // Structural checks only since the plugin-subsystem excision: the
    // plugin.json schema validator (`Manifest::parse` + `validate`) was
    // deleted with the subsystem. What is preserved from the old D4
    // contract: nothing from the package is executed, the manifest_json
    // is carried as inert data, and every grant must be a valid
    // three-state value (fail closed on garbage).
    if e.version.len() > 128 {
        return Err("version too long".into());
    }
    if e.tier != 1 && e.tier != 4 {
        return Err(format!("invalid tier {}", e.tier));
    }
    if !matches!(e.ext_kind.as_str(), "plugin" | "extension") {
        return Err(format!("invalid ext_kind {:?}", e.ext_kind));
    }
    if serde_json::from_str::<serde_json::Value>(&e.manifest_json).is_err() {
        return Err("manifest_json is not valid JSON".into());
    }
    for (perm, state) in &e.grants {
        if perm.len() > MAX_PLUGIN_ID_LEN {
            return Err(format!("grant permission too long: {perm:?}"));
        }
        if PermissionState::parse(state).is_none() {
            return Err(format!("invalid grant state {state:?} for {perm:?}"));
        }
    }
    Ok(())
}

/// State a plugin row gets after import (§4 + red line ③). L4 entries are
/// never auto-enabled; quarantined is a local health fact, not portable.
fn import_state_for(entry: &PluginEntry, has_local_package: bool) -> (&'static str, &'static str) {
    if entry.tier == 4 {
        ("disabled", NOTE_L4_REAUTH)
    } else if !has_local_package {
        ("disabled", NOTE_AWAITING_PACKAGE)
    } else if entry.state == "quarantined" {
        ("disabled", "")
    } else {
        (
            match entry.state.as_str() {
                "enabled" => "enabled",
                _ => "disabled",
            },
            "",
        )
    }
}

fn plugin_package_present(plugin_root: &Path, id: &str) -> bool {
    if id.len() > MAX_PLUGIN_ID_LEN || id.contains('/') || id.contains('\\') {
        return false;
    }
    let dir = plugin_root.join(id);
    // v2 packages carry `manifest.json` (card 2); a folder still using the
    // legacy `plugin.json` name is also "present" — reporting it as awaiting
    // a package would be a lie, and the registry will fault on it anyway.
    dir.join("manifest.json").is_file() || dir.join("plugin.json").is_file()
}

// ---------------------------------------------------------------------------
// Preview: conflict computation (zero writes) + one-shot token
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct SettingDiff {
    pub key: String,
    pub old_value: Option<String>,
    pub new_value: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginPlanItem {
    pub id: String,
    pub version: String,
    pub tier: u32,
    pub ext_kind: String,
    pub package_state: String,
    pub state_after: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginConflict {
    pub id: String,
    pub local_version: String,
    pub package_version: String,
    pub local_state: String,
    pub package_state: String,
    pub version_mismatch: bool,
    pub state_after: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkippedSection {
    pub name: String,
    /// "schema_too_new" | "unknown_section" | "missing_from_payload"
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportSummary {
    pub format_version: u32,
    pub generator: String,
    pub encrypted: bool,
    pub settings: Vec<SettingDiff>,
    pub ui_prefs: Vec<String>,
    pub plugins_new: Vec<PluginPlanItem>,
    pub plugins_conflicts: Vec<PluginConflict>,
    pub l4_reauth: Vec<String>,
    pub awaiting_package: Vec<String>,
    pub skipped_sections: Vec<SkippedSection>,
    pub warnings: Vec<String>,
    pub compliance_reconfirmation: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportPreview {
    pub token: String,
    pub summary: ImportSummary,
}

fn local_plugin_row(db: &Database, id: &str) -> Option<(String, String)> {
    db.query_row(
        "SELECT version, state FROM plugins WHERE id = ?1",
        &[&id],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    )
    .ok()
}

fn build_summary(db: &Database, parsed: &ParsedPackage, plugin_root: &Path) -> ImportSummary {
    let mut settings = Vec::new();
    if let Some(sec) = &parsed.payload.profile_settings {
        for (k, v) in &sec.settings {
            settings.push(SettingDiff {
                key: k.clone(),
                old_value: crate::user::get_setting(db, k),
                new_value: v.clone(),
            });
        }
    }
    let mut ui_prefs = Vec::new();
    if let Some(sec) = &parsed.payload.ui_prefs {
        ui_prefs.extend(sec.prefs.keys().cloned());
    }
    let mut plugins_new = Vec::new();
    let mut plugins_conflicts = Vec::new();
    let mut l4_reauth = Vec::new();
    let mut awaiting_package = Vec::new();
    if let Some(sec) = &parsed.payload.plugins {
        for e in &sec.plugins {
            let has_pkg = plugin_package_present(plugin_root, &e.id);
            let (state_after, note) = import_state_for(e, has_pkg);
            if e.tier == 4 {
                l4_reauth.push(e.id.clone());
            } else if !has_pkg {
                awaiting_package.push(e.id.clone());
            }
            match local_plugin_row(db, &e.id) {
                Some((local_version, local_state)) => plugins_conflicts.push(PluginConflict {
                    id: e.id.clone(),
                    version_mismatch: local_version != e.version,
                    local_version,
                    package_version: e.version.clone(),
                    local_state,
                    package_state: e.state.clone(),
                    state_after: state_after.to_string(),
                    note: note.to_string(),
                }),
                None => plugins_new.push(PluginPlanItem {
                    id: e.id.clone(),
                    version: e.version.clone(),
                    tier: e.tier,
                    ext_kind: e.ext_kind.clone(),
                    package_state: e.state.clone(),
                    state_after: state_after.to_string(),
                    note: note.to_string(),
                }),
            }
        }
    }
    ImportSummary {
        format_version: parsed.manifest.format_version,
        generator: parsed.manifest.generator.clone(),
        encrypted: parsed.manifest.encrypted,
        settings,
        ui_prefs,
        plugins_new,
        plugins_conflicts,
        l4_reauth,
        awaiting_package,
        skipped_sections: parsed.skipped.clone(),
        warnings: parsed.warnings.clone(),
        compliance_reconfirmation: !crate::user::is_compliance_accepted(db),
    }
}

// One-shot token store (memory only — a preview never touches disk state).
struct PendingImport {
    payload: Payload,
    target_account_id: String,
    created_at: Instant,
}

static PENDING: OnceLock<Mutex<BTreeMap<String, PendingImport>>> = OnceLock::new();

fn pending_map() -> &'static Mutex<BTreeMap<String, PendingImport>> {
    PENDING.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn prune_stale(map: &mut BTreeMap<String, PendingImport>) {
    map.retain(|_, v| v.created_at.elapsed() < TOKEN_TTL);
}

// ---------------------------------------------------------------------------
// Apply (D9): single SQLite transaction, all-or-nothing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct ReconfirmItem {
    /// "compliance" | "l4_plugin"
    pub kind: String,
    pub id: String,
}

#[derive(Debug, Serialize)]
pub struct ApplyOutcome {
    pub settings_applied: usize,
    pub plugins_written: Vec<String>,
    pub plugins_skipped: Vec<String>,
    pub l4_reauth: Vec<String>,
    pub awaiting_package: Vec<String>,
    /// Whitelisted ui prefs for the frontend to write back to localStorage
    /// (Rust cannot reach the WebView storage; D9: idempotent, retryable).
    pub ui_prefs: BTreeMap<String, String>,
    pub reconfirm_items: Vec<ReconfirmItem>,
    /// privacy_mode / relay_addr changed — those bind at endpoint start, so
    /// a restart is needed for them to take effect.
    pub restart_hint: bool,
}

fn apply_plan(
    db: &Database,
    payload: &Payload,
    overwrite: &[&str],
    plugin_root: &Path,
) -> Result<ApplyOutcome, String> {
    let overwrite_set: BTreeSet<&str> = overwrite.iter().copied().collect();

    // settings (already whitelist-sanitized at parse time)
    let settings: Vec<(String, String)> = payload
        .profile_settings
        .as_ref()
        .map(|s| {
            s.settings
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default();

    // restart hint: privacy_mode / relay_addr semantics bind at startup
    let restart_hint = settings.iter().any(|(k, new)| {
        matches!(k.as_str(), "privacy_mode" | "relay_addr")
            && crate::user::get_setting(db, k).as_deref() != Some(new.as_str())
    });

    let ui_prefs: BTreeMap<String, String> = payload
        .ui_prefs
        .as_ref()
        .map(|s| s.prefs.clone())
        .unwrap_or_default();

    let (plugins_written, plugins_skipped, l4_reauth, awaiting_package) = db.transaction(|conn| {
        use rusqlite::params;
        let mut written = Vec::new();
        let mut skipped = Vec::new();
        let mut l4 = Vec::new();
        let mut awaiting = Vec::new();

        for (k, v) in &settings {
            conn.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![k, v],
            )
            .map_err(|e| format!("settings upsert {k}: {e}"))?;
        }

        let entries: Vec<PluginEntry> = payload
            .plugins
            .as_ref()
            .map(|s| s.plugins.clone())
            .unwrap_or_default();
        for e in &entries {
            let exists: bool = conn
                .query_row(
                    "SELECT COUNT(*) FROM plugins WHERE id = ?1",
                    params![e.id],
                    |r| r.get::<_, i64>(0),
                )
                .map(|c| c > 0)
                .map_err(|err| format!("plugin lookup {}: {err}", e.id))?;
            if exists && !overwrite_set.contains(e.id.as_str()) {
                skipped.push(e.id.clone());
                continue;
            }
            let has_pkg = plugin_package_present(plugin_root, &e.id);
            let (state, note) = import_state_for(e, has_pkg);
            conn.execute(
                "INSERT INTO plugins (id, version, manifest_json, dir, state, tier, ext_kind, fault_note)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(id) DO UPDATE SET
                    version = excluded.version, manifest_json = excluded.manifest_json,
                    state = excluded.state, tier = excluded.tier,
                    ext_kind = excluded.ext_kind, fault_note = excluded.fault_note",
                params![e.id, e.version, e.manifest_json, e.id, state, e.tier, e.ext_kind, note],
            )
            .map_err(|err| format!("plugin upsert {}: {err}", e.id))?;
            conn.execute(
                "DELETE FROM plugin_grants WHERE plugin_id = ?1",
                params![e.id],
            )
            .map_err(|err| format!("plugin grants clear {}: {err}", e.id))?;
            // The circle a `restricted` grant was held inside is a local
            // decision about local people and local hosts — it is not in the
            // file, so a restricted row arrives as a door that is on but can
            // never act. It lands on `deny` instead: the user re-draws the
            // circle here if they still want it.
            conn.execute(
                "DELETE FROM perm_scopes WHERE plugin_id = ?1",
                params![e.id],
            )
            .map_err(|err| format!("plugin scopes clear {}: {err}", e.id))?;
            let mut demoted_restricted = false;
            for (perm, st) in &e.grants {
                let risk = risk_of(perm).as_str();
                let st = if st == "restricted" {
                    demoted_restricted = true;
                    "deny"
                } else {
                    st.as_str()
                };
                conn.execute(
                    "INSERT INTO plugin_grants (plugin_id, permission, host_version, state, risk_level)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![e.id, perm, HOST_VERSION, st, risk],
                )
                .map_err(|err| format!("plugin grant {}/{}: {err}", e.id, perm))?;
            }
            if demoted_restricted {
                conn.execute(
                    "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, 'config_import', ?2)",
                    params![
                        e.id,
                        "restricted grants imported as denied: the circle is not portable"
                    ],
                )
                .map_err(|err| format!("plugin audit {}: {err}", e.id))?;
            }
            // Audit trail: the import itself is a security-relevant event.
            conn.execute(
                "INSERT INTO plugin_audit (plugin_id, action, detail) VALUES (?1, 'config_import', ?2)",
                params![e.id, note],
            )
            .map_err(|err| format!("plugin audit {}: {err}", e.id))?;

            if e.tier == 4 {
                l4.push(e.id.clone());
            } else if !has_pkg {
                awaiting.push(e.id.clone());
            }
            written.push(e.id.clone());
        }
        Ok((written, skipped, l4, awaiting))
    })?;

    let mut reconfirm_items = Vec::new();
    if !crate::user::is_compliance_accepted(db) {
        reconfirm_items.push(ReconfirmItem {
            kind: "compliance".into(),
            id: "compliance_accepted".into(),
        });
    }
    for id in &l4_reauth {
        reconfirm_items.push(ReconfirmItem {
            kind: "l4_plugin".into(),
            id: id.clone(),
        });
    }

    Ok(ApplyOutcome {
        settings_applied: settings.len(),
        plugins_written,
        plugins_skipped,
        l4_reauth,
        awaiting_package,
        ui_prefs,
        reconfirm_items,
        restart_hint,
    })
}

// ---------------------------------------------------------------------------
// Tauri commands
// ---------------------------------------------------------------------------

/// Global extension package root — the v2 registry's folder
/// (`<data root>/extensions`, `crate::ext::extensions_root`). Keeping this
/// delegated means `.ccconfig` "awaiting package" verdicts describe the same
/// directory the extension list reads.
fn plugin_root() -> PathBuf {
    crate::ext::extensions_root()
}

enum TargetDb {
    Active(std::sync::Arc<AppState>),
    Owned(Database),
}

impl TargetDb {
    fn db(&self) -> &Database {
        match self {
            TargetDb::Active(s) => &s.db,
            TargetDb::Owned(d) => d,
        }
    }
}

/// An import target must be a registered profile (D7) — anything else is
/// rejected, so a crafted token can never point at an arbitrary directory.
fn is_registered_account(account_id: &str) -> bool {
    crate::read_profiles_registry()
        .profiles
        .contains_key(account_id)
}

/// Resolve the import target account. `None` = the currently active account
/// (D7). Non-active targets must be registered profiles; their database is
/// opened directly (the app only ever holds the active account's connection).
fn open_target_db(mgr: &AccountManager, account_id: &str) -> Result<TargetDb, String> {
    if account_id == crate::current_account_id() {
        return Ok(TargetDb::Active(mgr.current()));
    }
    if !is_registered_account(account_id) {
        return Err(format!("unknown account {account_id}"));
    }
    let dir = crate::data_dir(account_id);
    let db = Database::init(&dir.join("data.db"))
        .map_err(|e| format!("can't open target account {account_id}: {e}"))?;
    Ok(TargetDb::Owned(db))
}

#[tauri::command]
pub fn export_config(
    mgr: tauri::State<'_, std::sync::Arc<AccountManager>>,
    ui_prefs_json: String,
    dest_path: String,
    password: Option<String>,
) -> Result<ExportOutcome, String> {
    let state = mgr.current();
    let dest = ensure_ccconfig_extension(&dest_path);
    export_to(
        &state.db,
        &ui_prefs_json,
        Path::new(&dest),
        password.as_deref(),
    )
}

#[tauri::command]
pub fn preview_config_import(
    mgr: tauri::State<'_, std::sync::Arc<AccountManager>>,
    path: String,
    password: Option<String>,
    target_account_id: Option<String>,
) -> Result<ImportPreview, String> {
    let target_id = target_account_id.unwrap_or_else(crate::current_account_id);
    let target = open_target_db(&mgr, &target_id)?;

    let meta = std::fs::metadata(&path).map_err(|e| format!("can't read package: {e}"))?;
    if meta.len() > MAX_FILE {
        return Err("package file too large".into());
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("can't read package: {e}"))?;

    let params = current_read_params();
    let parsed = parse_package(&bytes, password.as_deref(), &params)?;
    let summary = build_summary(target.db(), &parsed, &plugin_root());

    let token = uuid::Uuid::new_v4().to_string();
    let mut map = pending_map().lock().expect("config import pending map");
    prune_stale(&mut map);
    map.insert(
        token.clone(),
        PendingImport {
            payload: parsed.payload,
            target_account_id: target_id,
            created_at: Instant::now(),
        },
    );
    Ok(ImportPreview { token, summary })
}

#[tauri::command]
pub fn apply_config_import(
    mgr: tauri::State<'_, std::sync::Arc<AccountManager>>,
    token: String,
    overwrite_plugin_ids: Vec<String>,
) -> Result<ApplyOutcome, String> {
    let pending = {
        let mut map = pending_map().lock().expect("config import pending map");
        prune_stale(&mut map);
        map.remove(&token)
    }
    .ok_or("unknown or expired import token — run the preview again")?;

    let target = open_target_db(&mgr, &pending.target_account_id)?;
    let overwrite: Vec<&str> = overwrite_plugin_ids.iter().map(|s| s.as_str()).collect();
    let outcome = apply_plan(target.db(), &pending.payload, &overwrite, &plugin_root())?;
    // (The plugin-registry-changed event emission was removed with the
    // plugin subsystem — no plugin UI remains to refresh.)
    Ok(outcome)
}

#[tauri::command]
pub fn cancel_config_import(token: String) {
    let mut map = pending_map().lock().expect("config import pending map");
    prune_stale(&mut map);
    map.remove(&token);
}

// ---------------------------------------------------------------------------
// Tests (B1 §8 acceptance)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    // -- helpers ------------------------------------------------------------

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "cchat-cfg-{}-{}",
            tag,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Pins CCHAT_HOME for the test and un-pins it on exit (the process-
    /// global variable would otherwise leak into parallel tests).
    struct HomeGuard;
    impl HomeGuard {
        fn set(home: &Path) -> Self {
            std::env::set_var("CCHAT_HOME", home);
            HomeGuard
        }
    }
    impl Drop for HomeGuard {
        fn drop(&mut self) {
            std::env::remove_var("CCHAT_HOME");
        }
    }

    /// Minimal manifest-shaped JSON fixture (post-excision: carried as
    /// inert data — no schema validation runs on it anymore; the import side
    /// only requires it to parse as JSON).
    fn manifest_json(id: &str, tier: u32, perms: &[&str]) -> String {
        let perms: Vec<String> = perms.iter().map(|p| format!("\"{p}\"")).collect();
        let extra = if tier == 4 {
            r#","native":{"libs":["test.so"]}"#
        } else {
            ""
        };
        format!(
            r#"{{"id":"{id}","name":{{"en-US":"Test {id}"}},"version":"1.0.0","api":"1","tier":{tier},"entry":"{}","permissions":[{}]{}}}"#,
            if tier == 4 { "" } else { "x.wasm" },
            perms.join(","),
            extra
        )
    }

    fn seed_plugin(db: &Database, id: &str, tier: u32, state: &str, grants: &[(&str, &str)]) {
        let mj = manifest_json(
            id,
            tier,
            &grants.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
        );
        let kind = if tier == 4 { "extension" } else { "plugin" };
        db.execute(
            "INSERT OR REPLACE INTO plugins (id, version, manifest_json, dir, state, tier, ext_kind)
             VALUES (?1, '1.0.0', ?2, ?1, ?3, ?4, ?5)",
            &[&id, &mj, &state, &tier.to_string(), &kind],
        )
        .unwrap();
        for (perm, st) in grants {
            let risk = risk_of(perm).as_str().to_string();
            db.execute(
                "INSERT OR REPLACE INTO plugin_grants (plugin_id, permission, state, risk_level)
                 VALUES (?1, ?2, ?3, ?4)",
                &[&id, &perm, &st, &risk],
            )
            .unwrap();
        }
    }

    fn set_setting(db: &Database, key: &str, value: &str) {
        db.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            &[&key, &value],
        )
        .unwrap();
    }

    fn get_setting(db: &Database, key: &str) -> Option<String> {
        crate::user::get_setting(db, key)
    }

    fn settings_snapshot(db: &Database) -> Vec<(String, String)> {
        db.query_all("SELECT key, value FROM settings ORDER BY key", &[], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap()
    }

    /// (id, version, state, tier, ext_kind, fault_note)
    fn plugins_snapshot(db: &Database) -> Vec<(String, String, String, String, String, String)> {
        db.query_all(
            "SELECT id, version, state, tier, ext_kind, fault_note FROM plugins ORDER BY id",
            &[],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get::<_, i64>(3)?.to_string(),
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )
        .unwrap()
    }

    /// (plugin_id, permission, state)
    fn grants_snapshot(db: &Database) -> Vec<(String, String, String)> {
        db.query_all(
            "SELECT plugin_id, permission, state FROM plugin_grants ORDER BY plugin_id, permission",
            &[],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    }

    /// Build a plaintext package zip from a manifest JSON slice and a payload
    /// JSON slice (corruption tests need byte-level control).
    fn craft_zip(manifest_bytes: &[u8], payload_bytes: &[u8]) -> Vec<u8> {
        craft_zip_extra(manifest_bytes, payload_bytes, &[])
    }

    /// Like [`craft_zip`] but with extra entries appended (multi-entry tests).
    fn craft_zip_extra(
        manifest_bytes: &[u8],
        payload_bytes: &[u8],
        extra: &[(&str, &[u8])],
    ) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(&mut buf);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.start_file("manifest.json", opts).unwrap();
        zip.write_all(manifest_bytes).unwrap();
        zip.start_file("payload.json", opts).unwrap();
        zip.write_all(payload_bytes).unwrap();
        for (name, data) in extra {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
        buf.into_inner()
    }

    /// Manifest JSON matching a payload exactly the way the exporter builds
    /// it (section hashes over canonical JSON, payload hash over raw bytes).
    fn craft_manifest_value(payload: &Value, format_version: u32) -> Vec<u8> {
        let payload_bytes = serde_json::to_vec(payload).unwrap();
        let mut sections = Vec::new();
        for name in ["ui_prefs", "profile_settings", "plugins"] {
            if let Some(sec) = payload.get(name) {
                sections.push(serde_json::json!({
                    "name": name,
                    "schema_version": sec.get("schema_version").and_then(Value::as_u64).unwrap_or(1),
                    "sha256": sha256_hex(&canonical_json(sec)),
                }));
            }
        }
        serde_json::to_vec(&serde_json::json!({
            "format_version": format_version,
            "generator": "c-chat/test",
            "encrypted": false,
            "sections": sections,
            "payload_sha256": sha256_hex(&payload_bytes),
        }))
        .unwrap()
    }

    fn sample_payload_value() -> Value {
        serde_json::json!({
            "ui_prefs": {"schema_version": 1, "prefs": {"cchat-lang": "zh-CN"}},
            "profile_settings": {"schema_version": 1, "settings": {"language": "zh-CN"}},
            "plugins": {"schema_version": 1, "plugins": []}
        })
    }

    fn read_current(bytes: &[u8], password: Option<&str>) -> Result<ParsedPackage, String> {
        parse_package(bytes, password, &current_read_params())
    }

    const UI_PREFS_FULL: &str = r#"{"cchat-lang":"zh-CN","cchat-dark":"1","cchat-theme-color":"blue","cchat-texture":"frosted","cchat-notify-content":"1","cchat-muted-chats":"[\"g1\"]","cchat-dev-mode":"0","cchat-sneaky":"x"}"#;

    // -- 1. roundtrip ---------------------------------------------------------

    #[test]
    fn export_import_roundtrip_restores_state() {
        let dir = temp_dir("round");
        let db = Database::new(&dir.join("data.db")).unwrap();

        set_setting(&db, "privacy_mode", "1");
        set_setting(&db, "relay_addr", "https://relay.example");
        set_setting(&db, "language", "zh-CN");
        set_setting(&db, "compliance_accepted", "1"); // must NOT be exported
        set_setting(&db, "dev_mode", "1"); // personal, per machine — must NOT be exported
        seed_plugin(&db, "cc.a", 1, "enabled", &[("read:messages", "allow")]);
        seed_plugin(&db, "cc.b", 1, "disabled", &[]);
        seed_plugin(&db, "cc.t4", 4, "enabled", &[("native:fs", "ask")]);

        let dest = dir.join("env.ccconfig");
        let out = export_to(&db, UI_PREFS_FULL, &dest, None).unwrap();
        assert_eq!(
            out.settings_count, 3,
            "whitelist only — compliance and dev_mode excluded"
        );
        assert_eq!(out.plugins_count, 3);
        assert_eq!(out.ui_prefs_count, 6);
        assert_eq!(out.dropped_ui_keys, 2, "cchat-dev-mode and cchat-sneaky dropped");
        assert!(!out.encrypted);

        // Package plaintext must not contain keys / secrets / compliance.
        let bytes = std::fs::read(&dest).unwrap();
        let parsed = read_current(&bytes, None).unwrap();
        let st = parsed.payload.profile_settings.as_ref().unwrap();
        assert_eq!(st.settings.len(), 3);
        assert!(!st.settings.contains_key("compliance_accepted"));
        let raw = String::from_utf8_lossy(&bytes);
        assert!(!raw.contains("compliance_accepted"));
        assert!(!raw.contains("dev_mode"));
        assert!(!raw.contains("cchat-dev-mode"));
        assert!(!raw.contains("identity.key"));

        // Wipe the target state (settings whitelist + plugin tables).
        db.execute("DELETE FROM plugins", &[]).unwrap();
        db.execute("DELETE FROM plugin_grants", &[]).unwrap();
        for k in SETTING_KEYS {
            db.execute("DELETE FROM settings WHERE key = ?1", &[&k])
                .unwrap();
        }

        // Local package presence: a and b installed, t4 package also present
        // (an L4 row must STILL import disabled — red line ③).
        let root = dir.join("plugins");
        for id in ["cc.a", "cc.b", "cc.t4"] {
            let p = root.join(id);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("plugin.json"), b"{}").unwrap();
        }

        let applied = apply_plan(&db, &parsed.payload, &["cc.a", "cc.b", "cc.t4"], &root).unwrap();
        assert_eq!(applied.plugins_written.len(), 3);
        assert!(
            applied.restart_hint,
            "privacy_mode/relay_addr were missing → changed"
        );

        // Settings restored verbatim; compliance untouched.
        assert_eq!(get_setting(&db, "privacy_mode").as_deref(), Some("1"));
        assert_eq!(
            get_setting(&db, "relay_addr").as_deref(),
            Some("https://relay.example")
        );
        assert_eq!(get_setting(&db, "language").as_deref(), Some("zh-CN"));
        assert_eq!(
            get_setting(&db, "compliance_accepted").as_deref(),
            Some("1")
        );

        // tier-1 plugins restored exactly (state + grants).
        let plugins = plugins_snapshot(&db);
        assert!(plugins.iter().any(|p| p.0 == "cc.a" && p.2 == "enabled"));
        assert!(plugins.iter().any(|p| p.0 == "cc.b" && p.2 == "disabled"));
        let grants = grants_snapshot(&db);
        assert!(grants.contains(&("cc.a".into(), "read:messages".into(), "allow".into())));

        // tier-4: grants restored as records, but state=disabled + re-auth note.
        let t4 = plugins.iter().find(|p| p.0 == "cc.t4").unwrap();
        assert_eq!(t4.2, "disabled", "L4 must never auto-enable on import");
        assert_eq!(t4.5, NOTE_L4_REAUTH);
        assert!(grants.contains(&("cc.t4".into(), "native:fs".into(), "ask".into())));
        assert_eq!(applied.l4_reauth, vec!["cc.t4"]);
        assert!(applied
            .reconfirm_items
            .iter()
            .any(|r| r.kind == "l4_plugin"));

        // ui prefs handed back to the frontend — whitelist only.
        assert_eq!(applied.ui_prefs.len(), 6);
        assert!(!applied.ui_prefs.contains_key("cchat-sneaky"));
        assert!(!applied.ui_prefs.contains_key("cchat-dev-mode"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    // -- 2. migration machinery -----------------------------------------------

    /// v1 package read by a simulated v2 host: the injected 1→2 chain step
    /// runs (proves the plumbing end-to-end, D5).
    #[test]
    fn format_migration_chain_v1_read_by_v2() {
        let dir = temp_dir("mig");
        let db = Database::new(&dir.join("data.db")).unwrap();
        set_setting(&db, "language", "zh-CN");
        let dest = dir.join("v1.ccconfig");
        export_to(&db, r#"{"cchat-lang":"system"}"#, &dest, None).unwrap();
        let bytes = std::fs::read(&dest).unwrap();

        // v1 host reads it as-is (no migration).
        let v1 = read_current(&bytes, None).unwrap();
        assert_eq!(
            v1.payload
                .ui_prefs
                .as_ref()
                .unwrap()
                .prefs
                .get("cchat-lang")
                .map(String::as_str),
            Some("system")
        );

        // v2 host (simulated): chain step normalizes "system" → "zh-CN".
        let step = FormatMigration {
            from: 1,
            to: 2,
            transform: |v| {
                if let Some(p) = v
                    .get_mut("ui_prefs")
                    .and_then(|s| s.get_mut("prefs"))
                    .and_then(|p| p.get_mut("cchat-lang"))
                {
                    if p == "system" {
                        *p = Value::String("zh-CN".into());
                    }
                }
                Ok(())
            },
        };
        let params = ReadParams {
            max_format: 2,
            format_chain: std::slice::from_ref(&step),
            section_chain: &[],
            section_current: current_section_schemas(),
        };
        let v2 = parse_package(&bytes, None, &params).unwrap();
        assert_eq!(
            v2.payload
                .ui_prefs
                .as_ref()
                .unwrap()
                .prefs
                .get("cchat-lang")
                .map(String::as_str),
            Some("zh-CN"),
            "the injected 1→2 step must have run"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// v2 package read by a v1 host → explicit "newer" error (D5).
    #[test]
    fn newer_format_package_is_rejected() {
        let payload = sample_payload_value();
        let manifest = craft_manifest_value(&payload, 2);
        let bytes = craft_zip(&manifest, &serde_json::to_vec(&payload).unwrap());
        let err = read_current(&bytes, None).unwrap_err();
        assert!(err.contains("newer"), "got: {err}");
    }

    /// Section-level chain: schema 1 section upgraded by a simulated host at
    /// schema 2; a schema-2 section read by a schema-1 host is skipped.
    #[test]
    fn section_schema_migration_and_skip() {
        let payload = sample_payload_value();

        // Old host reading a newer section schema → skip + report.
        let mut newer = payload.clone();
        newer["ui_prefs"]["schema_version"] = Value::from(2);
        let manifest = craft_manifest_value(&newer, 1);
        let bytes = craft_zip(&manifest, &serde_json::to_vec(&newer).unwrap());
        let parsed = read_current(&bytes, None).unwrap();
        assert!(parsed.payload.ui_prefs.is_none(), "too-new section dropped");
        assert_eq!(parsed.skipped.len(), 1);
        assert_eq!(parsed.skipped[0].name, "ui_prefs");
        assert_eq!(parsed.skipped[0].reason, "schema_too_new");

        // Newer host reading a schema-1 section via an injected section step.
        let manifest = craft_manifest_value(&payload, 1);
        let bytes = craft_zip(&manifest, &serde_json::to_vec(&payload).unwrap());
        let step = SectionMigration {
            name: "ui_prefs",
            from: 1,
            to: 2,
            transform: |v| {
                if let Some(p) = v.get_mut("prefs") {
                    p["cchat-dark"] = Value::String("0".into());
                }
                Ok(())
            },
        };
        let mut schemas = current_section_schemas();
        schemas.insert("ui_prefs", 2);
        let params = ReadParams {
            max_format: 1,
            format_chain: &[],
            section_chain: std::slice::from_ref(&step),
            section_current: schemas,
        };
        let parsed = parse_package(&bytes, None, &params).unwrap();
        let ui = parsed.payload.ui_prefs.as_ref().unwrap();
        assert_eq!(
            ui.schema_version, 2,
            "section bumped to the reader's schema"
        );
        assert_eq!(ui.prefs.get("cchat-dark").map(String::as_str), Some("0"));
    }

    // -- 3. corruption matrix --------------------------------------------------

    #[test]
    fn corrupt_packages_are_rejected() {
        let payload = sample_payload_value();
        let payload_bytes = serde_json::to_vec(&payload).unwrap();

        // Truncated zip.
        let good = craft_zip(&craft_manifest_value(&payload, 1), &payload_bytes);
        let err = read_current(&good[..good.len() * 2 / 3], None).unwrap_err();
        assert!(!err.is_empty());

        // Missing manifest field (format_version).
        let mut m = serde_json::from_slice::<Value>(&craft_manifest_value(&payload, 1)).unwrap();
        m.as_object_mut().unwrap().remove("format_version");
        let bytes = craft_zip(&serde_json::to_vec(&m).unwrap(), &payload_bytes);
        assert!(read_current(&bytes, None).is_err());

        // Unknown manifest field (deny_unknown_fields on the envelope).
        let mut m = serde_json::from_slice::<Value>(&craft_manifest_value(&payload, 1)).unwrap();
        m["extra"] = Value::from(1);
        let bytes = craft_zip(&serde_json::to_vec(&m).unwrap(), &payload_bytes);
        let err = read_current(&bytes, None).unwrap_err();
        assert!(err.contains("manifest.json"), "got: {err}");

        // Extra zip entry → reject the whole package (D1).
        let bytes = craft_zip_extra(
            &craft_manifest_value(&payload, 1),
            &payload_bytes,
            &[("evil.txt", b"payload")],
        );
        let err = read_current(&bytes, None).unwrap_err();
        assert!(err.contains("unexpected entry"), "got: {err}");

        // Both payload.json and payload.bin.
        let bytes = craft_zip_extra(
            &craft_manifest_value(&payload, 1),
            &payload_bytes,
            &[("payload.bin", b"not really an envelope")],
        );
        assert!(read_current(&bytes, None).is_err());

        // Section sha256 mismatch: payload tampered, manifest hash stale.
        let mut tampered = payload.clone();
        tampered["ui_prefs"]["prefs"]["cchat-lang"] = Value::String("en-US".into());
        let manifest_of_original = craft_manifest_value(&payload, 1);
        let bytes = craft_zip(
            &manifest_of_original,
            &serde_json::to_vec(&tampered).unwrap(),
        );
        let err = read_current(&bytes, None).unwrap_err();
        assert!(err.contains("sha256"), "got: {err}");

        // Whole-payload sha256 mismatch (manifest refers to other bytes).
        let manifest_of_tampered = craft_manifest_value(&tampered, 1);
        let bytes = craft_zip(&manifest_of_tampered, &payload_bytes);
        assert!(read_current(&bytes, None).is_err());

        // Known section present in payload but undeclared in manifest.
        let mut m = serde_json::from_slice::<Value>(&craft_manifest_value(&payload, 1)).unwrap();
        m["sections"]
            .as_array_mut()
            .unwrap()
            .retain(|s| s["name"] != "plugins");
        let bytes = craft_zip(&serde_json::to_vec(&m).unwrap(), &payload_bytes);
        let err = read_current(&bytes, None).unwrap_err();
        assert!(err.contains("not declared"), "got: {err}");

        // Unknown (future) section declared in manifest → skipped, not fatal.
        let mut m = serde_json::from_slice::<Value>(&craft_manifest_value(&payload, 1)).unwrap();
        m["sections"]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!({
                "name": "plugin_storage",
                "schema_version": 1,
                "sha256": "00",
            }));
        let bytes = craft_zip(&serde_json::to_vec(&m).unwrap(), &payload_bytes);
        let parsed = read_current(&bytes, None).unwrap();
        assert!(parsed.skipped.iter().any(|s| s.name == "plugin_storage"));
    }

    // -- 4. encryption ---------------------------------------------------------

    #[test]
    fn encrypted_package_and_wrong_password() {
        let dir = temp_dir("enc");
        let db = Database::new(&dir.join("data.db")).unwrap();
        set_setting(&db, "privacy_mode", "1");
        let dest = dir.join("enc.ccconfig");
        let out = export_to(&db, r#"{"cchat-lang":"zh-CN"}"#, &dest, Some("hunter2")).unwrap();
        assert!(out.encrypted);

        let bytes = std::fs::read(&dest).unwrap();
        // Wrong password → clear error, wrong-password-flavoured.
        let err = read_current(&bytes, Some("wrong")).unwrap_err();
        assert!(err.contains("wrong password"), "got: {err}");
        // No password → distinct promptable error.
        let err = read_current(&bytes, None).unwrap_err();
        assert!(err.contains("password required"), "got: {err}");
        // Correct password → parses.
        let parsed = read_current(&bytes, Some("hunter2")).unwrap();
        assert_eq!(
            parsed
                .payload
                .profile_settings
                .as_ref()
                .unwrap()
                .settings
                .len(),
            1
        );

        // Zero writes on the failure paths: nothing to apply without a token,
        // and the source state is untouched.
        assert_eq!(settings_snapshot(&db).len(), 1);

        // The plaintext never lands on disk anywhere but inside the envelope.
        let raw = String::from_utf8_lossy(&bytes);
        assert!(!raw.contains("cchat-lang"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // -- 5. cross-profile isolation ---------------------------------------------

    /// B1.1 gap 3 — the POSITIVE half of the cross-profile story: after
    /// importing A's package into B, B's environment must EQUAL the export
    /// source (not merely "A is unchanged"). The reverse assertion is kept
    /// too — both directions in one test.
    #[test]
    fn cross_profile_import_positive_roundtrip() {
        let _g = crate::lock_cchat_home();
        let home = temp_dir("xprof-pos");
        let _guard = HomeGuard::set(&home);

        std::fs::create_dir_all(home.join("profiles/a")).unwrap();
        std::fs::create_dir_all(home.join("profiles/b")).unwrap();
        std::fs::write(
            home.join("profiles.json"),
            r#"{"scheme":1,"profiles":{"a":{"created_at":"1"},"b":{"created_at":"1"}}}"#,
        )
        .unwrap();
        std::fs::write(home.join(".active"), b"a").unwrap();
        let root = home.join("plugins");
        for id in ["cc.a", "cc.b", "cc.t4"] {
            let p = root.join(id);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("plugin.json"), b"{}").unwrap();
        }

        let db_a = Database::new(&home.join("profiles/a/data.db")).unwrap();
        let db_b = Database::new(&home.join("profiles/b/data.db")).unwrap();
        set_setting(&db_a, "privacy_mode", "1");
        set_setting(&db_a, "relay_addr", "https://relay.example");
        set_setting(&db_a, "language", "zh-CN");
        set_setting(&db_a, "compliance_accepted", "1"); // must not travel
        seed_plugin(&db_a, "cc.a", 1, "enabled", &[("read:messages", "allow"), ("storage", "ask")]);
        seed_plugin(&db_a, "cc.b", 1, "disabled", &[]);
        seed_plugin(&db_a, "cc.t4", 4, "enabled", &[("native:fs", "deny")]);
        let source = (
            settings_snapshot(&db_a),
            plugins_snapshot(&db_a),
            grants_snapshot(&db_a),
        );

        let dest = home.join("a.ccconfig");
        export_to(&db_a, UI_PREFS_FULL, &dest, None).unwrap();
        let parsed = read_current(&std::fs::read(&dest).unwrap(), None).unwrap();
        let applied = apply_plan(&db_b, &parsed.payload, &["cc.a", "cc.b", "cc.t4"], &root).unwrap();
        assert_eq!(applied.plugins_written.len(), 3);
        assert!(applied.restart_hint, "privacy/relay missing on B → changed");

        // POSITIVE: B's settings equal the export source's PORTABLE subset
        // (the whitelist is what "the environment" means), and the
        // non-portable compliance key never arrived.
        let b_settings = settings_snapshot(&db_b);
        let expected: Vec<(String, String)> = source
            .0
            .iter()
            .filter(|(k, _)| SETTING_KEYS.contains(&k.as_str()))
            .cloned()
            .collect();
        assert_eq!(
            b_settings, expected,
            "B settings == the portable subset of the export source"
        );
        assert!(
            !b_settings.iter().any(|(k, _)| k == "compliance_accepted"),
            "compliance never travels"
        );

        // POSITIVE: every plugin row on B matches the source row, modulo the
        // documented L4 mapping (state=disabled + re-auth note, red line ③).
        let b_plugins = plugins_snapshot(&db_b);
        assert_eq!(b_plugins.len(), 3, "all three rows landed on B");
        for (id, ver, st, tier, _kind, note) in &b_plugins {
            let src = source.1.iter().find(|p| &p.0 == id).unwrap();
            assert_eq!(ver, &src.1, "{id}: version carried from source");
            if *tier == "4" {
                assert_eq!(st, "disabled", "{id}: L4 never auto-enabled");
                assert_eq!(note, NOTE_L4_REAUTH);
            } else {
                assert_eq!(st, &src.2, "{id}: tier-1 state equals source");
                assert_eq!(note, "", "{id}: tier-1 rows carry no fault note");
            }
        }

        // POSITIVE: grants on B come from the source and cover it fully for
        // tier-1 rows; the L4 grant is restored as a record only.
        let b_grants = grants_snapshot(&db_b);
        assert_eq!(b_grants.len(), source.2.len(), "all source grants restored");
        for row in &b_grants {
            assert!(
                source.2.contains(row),
                "grant {row:?} must come from the export source"
            );
        }
        assert!(b_grants.contains(&("cc.t4".into(), "native:fs".into(), "deny".into())));

        // REVERSE: A is byte-for-byte unchanged by export + import-into-B.
        assert_eq!(
            source,
            (
                settings_snapshot(&db_a),
                plugins_snapshot(&db_a),
                grants_snapshot(&db_a),
            ),
            "export + foreign import left A untouched"
        );

        let _ = std::fs::remove_dir_all(&home);
    }


    #[test]
    fn cross_profile_import_does_not_leak() {
        let _g = crate::lock_cchat_home();
        let home = temp_dir("xprof");
        let _guard = HomeGuard::set(&home);

        // Layout: registry + active marker + a globally-installed extension.
        std::fs::create_dir_all(home.join("profiles/a")).unwrap();
        std::fs::create_dir_all(home.join("profiles/b")).unwrap();
        std::fs::write(
            home.join("profiles.json"),
            r#"{"scheme":1,"profiles":{"a":{"created_at":"1"},"b":{"created_at":"1"}}}"#,
        )
        .unwrap();
        std::fs::write(home.join(".active"), b"a").unwrap();
        let root = home.join("extensions/cc.x");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("manifest.json"), b"{}").unwrap();

        let db_a = Database::new(&home.join("profiles/a/data.db")).unwrap();
        let db_b = Database::new(&home.join("profiles/b/data.db")).unwrap();
        set_setting(&db_a, "privacy_mode", "1");
        set_setting(&db_a, "language", "zh-CN");
        seed_plugin(&db_a, "cc.x", 1, "enabled", &[("storage", "allow")]);
        let before_a = (
            settings_snapshot(&db_a),
            plugins_snapshot(&db_a),
            grants_snapshot(&db_a),
        );

        let dest = home.join("a.ccconfig");
        export_to(&db_a, r#"{"cchat-lang":"zh-CN"}"#, &dest, None).unwrap();

        // Import into profile B (same handle resolution the command uses for
        // a non-active target: open the account's own database directly).
        let bytes = std::fs::read(&dest).unwrap();
        let parsed = read_current(&bytes, None).unwrap();
        let applied = apply_plan(&db_b, &parsed.payload, &[], &plugin_root()).unwrap();
        assert_eq!(applied.plugins_written, vec!["cc.x"]);

        // A is byte-for-byte unchanged (tables untouched).
        assert_eq!(
            before_a,
            (
                settings_snapshot(&db_a),
                plugins_snapshot(&db_a),
                grants_snapshot(&db_a),
            )
        );

        // B received the environment.
        assert_eq!(get_setting(&db_b, "privacy_mode").as_deref(), Some("1"));
        assert_eq!(get_setting(&db_b, "language").as_deref(), Some("zh-CN"));
        let b_plugins = plugins_snapshot(&db_b);
        assert_eq!(b_plugins.len(), 1);
        assert_eq!(b_plugins[0].0, "cc.x");
        assert_eq!(
            b_plugins[0].2, "enabled",
            "tier-1 with local package restores state"
        );
        // Compliance was never accepted on B → reconfirmation reported.
        assert!(applied
            .reconfirm_items
            .iter()
            .any(|r| r.kind == "compliance"));

        // Account resolution honours the registry and rejects unknown ids.
        assert_eq!(crate::current_account_id(), "a");
        assert!(is_registered_account("b"));
        assert!(!is_registered_account("nope"));

        let _ = std::fs::remove_dir_all(&home);
    }

    // -- 6. atomic apply / rollback ----------------------------------------------

    #[test]
    fn apply_failure_rolls_back_everything() {
        let dir = temp_dir("rollback");
        let db = Database::new(&dir.join("data.db")).unwrap();
        set_setting(&db, "language", "en-US");
        seed_plugin(&db, "cc.local", 1, "disabled", &[]);
        let root = dir.join("plugins");

        let payload = Payload {
            ui_prefs: None,
            profile_settings: Some(ProfileSettingsSection {
                schema_version: 1,
                settings: [("language".to_string(), "zh-CN".to_string())]
                    .into_iter()
                    .collect(),
            }),
            plugins: Some(PluginsSection {
                schema_version: 1,
                plugins: vec![PluginEntry {
                    id: "cc.a".into(),
                    version: "1.0.0".into(),
                    tier: 1,
                    ext_kind: "plugin".into(),
                    state: "enabled".into(),
                    manifest_json: manifest_json("cc.a", 1, &["storage"]),
                    grants: [("storage".to_string(), "maybe".to_string())]
                        .into_iter()
                        .collect(),
                }],
            }),
        };

        let before = (
            settings_snapshot(&db),
            plugins_snapshot(&db),
            grants_snapshot(&db),
        );
        // "maybe" violates the plugin_grants CHECK constraint → the whole
        // transaction (settings upsert included) must roll back.
        let err = apply_plan(&db, &payload, &["cc.a"], &root).unwrap_err();
        assert!(err.contains("cc.a"), "got: {err}");
        assert_eq!(
            before,
            (
                settings_snapshot(&db),
                plugins_snapshot(&db),
                grants_snapshot(&db),
            ),
            "failed apply left zero changes behind"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    // -- 7. per-row validation + red lines ----------------------------------------

    #[test]
    fn invalid_plugin_rows_are_skipped_not_fatal() {
        // Post-excision validation is STRUCTURAL (the plugin.json schema
        // validator died with the plugin subsystem): rows are rejected for
        // garbage state / non-JSON manifest_json / garbage grant states,
        // but no manifest cross-checks (version/tier/grant-declaration
        // consistency) remain — the 被测行为已不存在.
        let payload = serde_json::json!({
            "ui_prefs": {"schema_version": 1, "prefs": {"cchat-lang": "zh-CN", "cchat-evil": "1"}},
            "profile_settings": {"schema_version": 1,
                "settings": {"language": "zh-CN", "compliance_accepted": "1"}},
            "plugins": {"schema_version": 1, "plugins": [
                // valid
                {"id":"cc.ok","version":"1.0.0","tier":1,"ext_kind":"plugin","state":"enabled",
                 "manifest_json": manifest_json("cc.ok", 1, &["storage"]),
                 "grants": {"storage": "allow"}},
                // manifest_json is not JSON at all
                {"id":"cc.bad","version":"1.0.0","tier":1,"ext_kind":"plugin","state":"enabled",
                 "manifest_json": "not json",
                 "grants": {}},
                // invalid state
                {"id":"cc.st","version":"1.0.0","tier":1,"ext_kind":"plugin","state":"hacked",
                 "manifest_json": manifest_json("cc.st", 1, &[]),
                 "grants": {}},
                // garbage grant state
                {"id":"cc.gr","version":"1.0.0","tier":1,"ext_kind":"plugin","state":"enabled",
                 "manifest_json": manifest_json("cc.gr", 1, &[]),
                 "grants": {"storage": "maybe"}}
            ]}
        });
        let manifest = craft_manifest_value(&payload, 1);
        let bytes = craft_zip(&manifest, &serde_json::to_vec(&payload).unwrap());
        let parsed = read_current(&bytes, None).unwrap();

        let plugins = &parsed.payload.plugins.as_ref().unwrap().plugins;
        assert_eq!(plugins.len(), 1, "only cc.ok survives");
        assert_eq!(plugins[0].id, "cc.ok");
        // 3 plugin-row rejections + 2 whitelist sanitizations
        // (compliance_accepted in settings, cchat-evil in ui prefs).
        assert_eq!(
            parsed
                .warnings
                .iter()
                .filter(|w| w.starts_with("plugin "))
                .count(),
            3,
            "one warning per rejected row"
        );
        assert!(parsed.warnings.iter().any(|w| w.contains("setting key")));
        assert!(parsed.warnings.iter().any(|w| w.contains("ui pref key")));

        // Red line: compliance_accepted inside the package is ignored.
        let st = parsed.payload.profile_settings.as_ref().unwrap();
        assert!(!st.settings.contains_key("compliance_accepted"));
        let ui = parsed.payload.ui_prefs.as_ref().unwrap();
        assert!(!ui.prefs.contains_key("cchat-evil"));

        // And the apply path really does not write it.
        let dir = temp_dir("rows");
        let db = Database::new(&dir.join("data.db")).unwrap();
        let applied = apply_plan(&db, &parsed.payload, &["cc.ok"], &dir.join("plugins")).unwrap();
        assert_eq!(applied.plugins_written, vec!["cc.ok"]);
        assert_eq!(get_setting(&db, "compliance_accepted"), None);
        assert_eq!(get_setting(&db, "language").as_deref(), Some("zh-CN"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_plugin_ids_reject_all_entries() {
        let entry = |id: &str| PluginEntry {
            id: id.into(),
            version: "1.0.0".into(),
            tier: 1,
            ext_kind: "plugin".into(),
            state: "enabled".into(),
            manifest_json: manifest_json(id, 1, &[]),
            grants: BTreeMap::new(),
        };
        let payload = Payload {
            ui_prefs: None,
            profile_settings: None,
            plugins: Some(PluginsSection {
                schema_version: 1,
                plugins: vec![entry("cc.dup"), entry("cc.dup")],
            }),
        };
        let v = serde_json::to_value(&payload).unwrap();
        let manifest = craft_manifest_value(&v, 1);
        let bytes = craft_zip(&manifest, &serde_json::to_vec(&v).unwrap());
        let parsed = read_current(&bytes, None).unwrap();
        assert!(parsed.payload.plugins.as_ref().unwrap().plugins.is_empty());
        assert!(parsed.warnings.iter().any(|w| w.contains("duplicate")));
    }

    // -- 8. preview summary --------------------------------------------------------

    #[test]
    fn preview_summary_reports_conflicts_and_notes() {
        let dir = temp_dir("preview");
        let db = Database::new(&dir.join("data.db")).unwrap();
        set_setting(&db, "language", "en-US");
        seed_plugin(&db, "cc.a", 1, "disabled", &[]); // local, v1.0.0

        // Package: cc.a at v2.0.0 enabled, cc.b new, cc.t4 L4.
        let mk = |id: &str, ver: &str, tier: u32, state: &str, grants: &[(&str, &str)]| {
            let mj = manifest_json(
                id,
                tier,
                &grants.iter().map(|(p, _)| *p).collect::<Vec<_>>(),
            );
            let mj = mj.replace("\"1.0.0\"", &format!("\"{ver}\""));
            PluginEntry {
                id: id.into(),
                version: ver.into(),
                tier,
                ext_kind: if tier == 4 { "extension" } else { "plugin" }.into(),
                state: state.into(),
                manifest_json: mj,
                grants: grants
                    .iter()
                    .map(|(p, s)| (p.to_string(), s.to_string()))
                    .collect(),
            }
        };
        let payload = Payload {
            ui_prefs: Some(UiPrefsSection {
                schema_version: 1,
                prefs: [("cchat-dark".to_string(), "1".to_string())]
                    .into_iter()
                    .collect(),
            }),
            profile_settings: Some(ProfileSettingsSection {
                schema_version: 1,
                settings: [("language".to_string(), "zh-CN".to_string())]
                    .into_iter()
                    .collect(),
            }),
            plugins: Some(PluginsSection {
                schema_version: 1,
                plugins: vec![
                    mk("cc.a", "2.0.0", 1, "enabled", &[("storage", "allow")]),
                    mk("cc.b", "1.0.0", 1, "enabled", &[]),
                    mk("cc.t4", "1.0.0", 4, "enabled", &[("native:fs", "allow")]),
                ],
            }),
        };
        let v = serde_json::to_value(&payload).unwrap();
        let manifest = craft_manifest_value(&v, 1);
        let bytes = craft_zip(&manifest, &serde_json::to_vec(&v).unwrap());
        let parsed = read_current(&bytes, None).unwrap();

        // No plugin packages on disk at all (empty plugin root).
        let summary = build_summary(&db, &parsed, &dir.join("plugins"));

        // settings diff shown with old → new
        assert_eq!(summary.settings.len(), 1);
        assert_eq!(summary.settings[0].key, "language");
        assert_eq!(summary.settings[0].old_value.as_deref(), Some("en-US"));
        assert_eq!(summary.settings[0].new_value, "zh-CN");

        // conflict vs new split
        assert_eq!(summary.plugins_conflicts.len(), 1);
        let c = &summary.plugins_conflicts[0];
        assert_eq!(c.id, "cc.a");
        assert!(c.version_mismatch, "local 1.0.0 vs package 2.0.0");
        assert_eq!(summary.plugins_new.len(), 2, "cc.b + cc.t4 are new");

        // cc.a and cc.b have no local package → awaiting; cc.t4 is L4 → reauth
        assert_eq!(summary.awaiting_package, vec!["cc.a", "cc.b"]);
        assert_eq!(summary.l4_reauth, vec!["cc.t4"]);

        // compliance never accepted on this db → reconfirmation flagged
        assert!(summary.compliance_reconfirmation);

        // defaults: skip existing (cc.a) unless overwritten
        let applied = apply_plan(&db, &parsed.payload, &[], &dir.join("plugins")).unwrap();
        assert_eq!(applied.plugins_skipped, vec!["cc.a"]);
        assert_eq!(applied.plugins_written.len(), 2);
        // local cc.a untouched by the default-no-overwrite apply
        let a = plugins_snapshot(&db)
            .iter()
            .find(|p| p.0 == "cc.a")
            .unwrap()
            .clone();
        assert_eq!(a.1, "1.0.0");

        let _ = std::fs::remove_dir_all(&dir);
    }

    // -- 9. B1.1 verification gaps ----------------------------------------------

    /// B1.1 gap 4 — export determinism: exporting the SAME state twice must
    /// yield byte-identical `payload.json` entries (BTreeMap key ordering +
    /// fixed struct field order + plugins sorted by id). The manifest is a
    /// pure function of the payload, so it must match too.
    #[test]
    fn export_payload_bytes_are_deterministic() {
        let dir = temp_dir("determ");
        let db = Database::new(&dir.join("data.db")).unwrap();
        set_setting(&db, "privacy_mode", "1");
        set_setting(&db, "relay_addr", "https://relay.example");
        set_setting(&db, "language", "zh-CN");
        seed_plugin(&db, "cc.a", 1, "enabled", &[("read:messages", "allow"), ("storage", "ask")]);
        seed_plugin(&db, "cc.b", 1, "disabled", &[]);
        seed_plugin(&db, "cc.t4", 4, "enabled", &[("native:fs", "deny")]);

        let d1 = dir.join("one.ccconfig");
        let d2 = dir.join("two.ccconfig");
        export_to(&db, UI_PREFS_FULL, &d1, None).unwrap();
        export_to(&db, UI_PREFS_FULL, &d2, None).unwrap();

        let entry = |path: &Path, name: &str| -> Vec<u8> {
            let bytes = std::fs::read(path).unwrap();
            let mut ar = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
            let mut e = ar.by_name(name).unwrap();
            let mut out = Vec::new();
            e.read_to_end(&mut out).unwrap();
            out
        };

        let p1 = entry(&d1, "payload.json");
        let p2 = entry(&d2, "payload.json");
        assert!(!p1.is_empty(), "payload entry extracted");
        assert_eq!(p1, p2, "same state ⇒ byte-identical payload.json");
        assert_eq!(
            entry(&d1, "manifest.json"),
            entry(&d2, "manifest.json"),
            "manifest is a pure function of the payload"
        );
        // Not vacuous: the payload really carries the seeded state.
        let raw = String::from_utf8_lossy(&p1);
        assert!(raw.contains("cc.t4") && raw.contains("privacy_mode"));

        // Contrast (documented, by design): encrypted exports are NOT
        // byte-deterministic — every envelope draws a fresh salt + nonce.
        let e1 = dir.join("enc1.ccconfig");
        let e2 = dir.join("enc2.ccconfig");
        export_to(&db, UI_PREFS_FULL, &e1, Some("pw")).unwrap();
        export_to(&db, UI_PREFS_FULL, &e2, Some("pw")).unwrap();
        assert_ne!(
            entry(&e1, "payload.bin"),
            entry(&e2, "payload.bin"),
            "encrypted envelopes intentionally differ (fresh salt/nonce)"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// B1.1 gap 2 — preview-token lifecycle at the store level: the store is
    /// a process-global in-memory map (nothing ever touches disk), entries
    /// older than the 15-minute TTL are pruned lazily by the same code path
    /// every command entry point runs, and consumption is one-shot.
    #[test]
    fn preview_tokens_live_in_memory_and_expire() {
        // A representable "expired" Instant requires the host to have been
        // up for > TTL; on an absurdly fresh boot skip instead of flaking.
        let Some(stale_created) = Instant::now().checked_sub(TOKEN_TTL + Duration::from_secs(1))
        else {
            return;
        };
        let mk = |created_at: Instant| PendingImport {
            payload: Payload::default(),
            target_account_id: "a".into(),
            created_at,
        };

        let map = pending_map();
        {
            let mut m = map.lock().expect("pending map");
            m.insert("test-fresh".into(), mk(Instant::now()));
            m.insert("test-stale".into(), mk(stale_created));
            prune_stale(&mut m);
            assert!(m.contains_key("test-fresh"), "fresh preview survives");
            assert!(!m.contains_key("test-stale"), "TTL-expired preview pruned");
            // One-shot semantics (what apply_config_import does): consumed
            // tokens are removed whether the apply then succeeds or fails.
            m.remove("test-fresh");
            assert!(!m.contains_key("test-fresh"));
        }
        // The map lives in process memory only — no token file exists
        // anywhere (nothing to clean up at startup; restart wipes it).
        assert!(
            map.lock().expect("pending map").is_empty(),
            "test cleaned up after itself — the shared store is empty again"
        );
    }

    /// Card 1: the package embedded inside a `.ccdata` backup is a plaintext
    /// `.ccconfig` (the container already encrypts the whole zip), and it must
    /// survive the normal package gate — same whitelist, same manifest shape,
    /// same hash checks the import path applies to a user-chosen file.
    #[test]
    fn embedded_env_package_is_plaintext_and_parses() {
        let dir = temp_dir("envpack");
        let db = Database::new(&dir.join("data.db")).unwrap();

        let bytes = build_env_package(&db, r#"{"theme":"dark","lang":"zh"}"#).unwrap();
        let params = current_read_params();
        let parsed = parse_package(&bytes, None, &params).expect("embedded package parses");

        assert!(!parsed.manifest.encrypted, "plaintext payload, not payload.bin");
        assert_eq!(parsed.manifest.format_version, FORMAT_VERSION);
        let names: Vec<&str> = parsed
            .manifest
            .sections
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(names, vec!["ui_prefs", "profile_settings", "plugins"]);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
