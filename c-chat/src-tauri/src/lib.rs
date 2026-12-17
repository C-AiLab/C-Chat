mod account;
mod assistant;
// 托盘是桌面 affordance;手机上没有托盘,用空实现顶替。
#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod tray;
#[cfg(any(target_os = "ios", target_os = "android"))]
#[path = "tray_mobile.rs"]
mod tray;
mod backup;
mod commands;
mod config_portability;
mod crypto;
mod db;
mod events;
mod ext;
mod files;
mod friends;
mod groups;
mod launch;
mod logging;
mod messaging;
mod network;
// Generic permission tri-state, extracted from the removed plugin
// subsystem (docs/PLUGIN_EXCISION.md).
mod permissions;
mod search;
mod telemetry;
mod user;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use iroh::{PublicKey, SecretKey};
use tauri::Manager;
use tokio::sync::mpsc;
use tracing::{error, info};
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret};

use crypto::e2e::E2eSession;

// ---------------------------------------------------------------------------
// Shared application state
// ---------------------------------------------------------------------------

pub struct AppState {
    pub db: db::Database,
    pub identity: crypto::Identity,
    pub iroh_secret: SecretKey,
    pub iroh_public: PublicKey,
    pub x_secret: StaticSecret,
    pub x_pub: X25519PublicKey,
    pub peer_id_str: String,
    pub net_tx: mpsc::UnboundedSender<network::NetCommand>,
    /// Message pipelines (former Hyper-Extension seams, bomb 1): the direct
    /// send/receive paths cross them. The outbound pipeline ships a
    /// passthrough stage; the inbound pipeline's first real stage is the
    /// telemetry capture (see `telemetry::TelemetryStage`).
    pub outbound_pipeline: messaging::MessagePipeline,
    pub inbound_pipeline: messaging::InboundPipeline,
    /// Id of the account this state belongs to (see `account::AccountManager`).
    pub account_id: String,
    /// Data directory of the account this state belongs to.
    pub data_dir: PathBuf,

    /// Current logged-in username (None until login)
    pub username: Mutex<Option<String>>,
    /// Current avatar (type, data)
    pub avatar: Mutex<(String, String)>,
    /// E2E sessions keyed by peer id string
    pub sessions: Mutex<HashMap<String, Arc<E2eSession>>>,
    /// LAN-discovered peers (Hello exchanged), keyed by peer id
    pub discovered: Mutex<HashMap<String, events::DiscoveredPeer>>,
    /// Currently connected peer ids
    pub online: Mutex<HashSet<String>>,
    /// Per-peer link quality while connected (and the last failure after one).
    pub links: Mutex<HashMap<String, network::LinkKind>>,
    /// Peers that had a live connection in this session. A dial that fails for
    /// one of them is a real failure; for anyone else it just means "offline".
    pub live_ever: Mutex<HashSet<String>>,
    /// In-progress file receives
    pub transfers: files::TransferRegistry,
    /// Pending group join handshakes keyed by invite code
    pub pending_joins: Mutex<HashMap<String, tokio::sync::oneshot::Sender<network::JoinOfferData>>>,
    pub logged_in: AtomicBool,
    /// Cheap mirror of the network loop's active-relay state, readable from
    /// the messaging/files layers without borrowing the network loop.
    pub relay_active: AtomicBool,
    /// Set just before the network loop tears the endpoint down, so background
    /// monitors stop touching it.
    pub shutting_down: AtomicBool,
    /// One-shot notice when a user-configured custom relay fell back to the
    /// N0 default relay (consumed by the GUI via `get_relay_fallback_notice`).
    pub relay_fallback_notice: Mutex<Option<network::RelayFallbackNotice>>,
    /// Privacy-mode setting captured when the endpoint is bound. Messaging
    /// uses this snapshot so its delivery policy matches the active relay mode
    /// (the setting only takes effect after a restart).
    pub privacy_mode_active: AtomicBool,
    /// Real network status (P2-2): "connecting" | "online" | "offline" as
    /// decided by the network loop's endpoint watcher. Written there, read by
    /// the `get_net_status` command (GUI catch-up) and mirrored to the
    /// frontend via the `net-status` event.
    pub net_status: Mutex<String>,
    /// Dev-mode message telemetry (bounded FIFO cache, see `telemetry`).
    /// Shared with the inbound pipeline's `TelemetryStage`, hence the Arc.
    pub telemetry: std::sync::Arc<telemetry::TelemetryCache>,
}

impl AppState {
    pub fn iroh_keypair(&self) -> (SecretKey, PublicKey) {
        (self.iroh_secret.clone(), self.iroh_public)
    }

    pub fn session_for(&self, peer: String) -> Option<Arc<E2eSession>> {
        self.sessions.lock().expect("sessions mutex").get(&peer).cloned()
    }

    /// Derive and cache an E2E session from the peer's X25519 public key.
    pub fn create_session(&self, peer: String, their_x_pub: X25519PublicKey) -> Arc<E2eSession> {
        let session = Arc::new(E2eSession::new(&self.x_secret, &their_x_pub));
        self.sessions
            .lock()
            .expect("sessions mutex")
            .insert(peer, session.clone());
        session
    }

    /// Update/create a session from a received profile (carries x_pub).
    pub fn update_session(&self, peer: String, profile: &network::Profile) -> Arc<E2eSession> {
        let mut key_bytes = [0u8; 32];
        let decoded = B64.decode(profile.x_pub.as_bytes()).unwrap_or_default();
        if decoded.len() == 32 {
            key_bytes.copy_from_slice(&decoded);
            self.create_session(peer, X25519PublicKey::from(key_bytes))
        } else {
            // Invalid key — return existing session if any, else create a
            // placeholder that will fail closed on decrypt.
            self.session_for(peer.clone()).unwrap_or_else(|| {
                self.create_session(peer, X25519PublicKey::from([0u8; 32]))
            })
        }
    }

    pub fn register_peer_profile(&self, peer: String, profile: network::Profile) {
        self.discovered.lock().expect("discovered mutex").insert(
            peer.clone(),
            events::DiscoveredPeer {
                peer_id: peer,
                username: profile.username,
                avatar_type: profile.avatar_type,
                avatar_data: profile.avatar_data,
            },
        );
    }

    pub fn set_online(&self, peer: String, online: bool) {
        let mut set = self.online.lock().expect("online mutex");
        if online {
            set.insert(peer);
        } else {
            set.remove(&peer);
        }
    }

    /// Record (or clear) how the peer is reachable. Returns whether the
    /// verdict changed, so callers only emit an event on a real transition.
    pub fn set_link(&self, peer: String, kind: Option<network::LinkKind>) -> bool {
        let mut links = self.links.lock().expect("links mutex");
        match kind {
            Some(kind) => links.insert(peer, kind) != Some(kind),
            None => links.remove(&peer).is_some(),
        }
    }

    pub fn link_of(&self, peer: &str) -> Option<network::LinkKind> {
        self.links.lock().expect("links mutex").get(peer).copied()
    }

    pub fn mark_live(&self, peer: &str) {
        self.live_ever
            .lock()
            .expect("live_ever mutex")
            .insert(peer.to_string());
    }

    /// Had a live connection at some point in this session.
    pub fn was_live(&self, peer: &str) -> bool {
        self.live_ever.lock().expect("live_ever mutex").contains(peer)
    }

    pub fn is_online(&self, peer: &str) -> bool {
        self.online.lock().expect("online mutex").contains(peer)
    }

    pub fn set_relay_active(&self, active: bool) {
        self.relay_active.store(active, std::sync::atomic::Ordering::Relaxed)
    }

    pub fn relay_active(&self) -> bool {
        self.relay_active.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Whether the watcher currently considers the transport reachable
    /// (string model: the lamp is green).
    pub fn is_network_online(&self) -> bool {
      self.net_status
          .lock()
          .map(|s| s.as_str() == "online")
          .unwrap_or(false)
    }

    /// Whether the running endpoint was bound with privacy mode enabled.
    /// Direct sends use strict delivery in this mode because N0 relays cannot
    /// provide a fallback.
    pub fn is_privacy_mode(&self) -> bool {
        self.privacy_mode_active.load(Ordering::Relaxed)
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Identifier of the built-in single account. Multi-account support will add
/// more ids here, each backed by its own folder under `profiles/`.
pub const DEFAULT_ACCOUNT_ID: &str = "default";

/// Layout of the data root:
///
///   <root>/                  (the hidden `.cchat-data` folder)
///     profiles.json          profile registry
///     .active                id of the currently active account
///     profiles/              one folder per account
///       default/
///         data.db  identity.key  x25519.key  logs/  received/
///
/// Releases before the multi-account layout put the single account's files
/// directly in the data root; `migrate_legacy_layout` rehomes that data on
/// first launch.
const PROFILES_DIR_NAME: &str = "profiles";
pub(crate) const PROFILES_REGISTRY: &str = "profiles.json";
const ACTIVE_PROFILE_FILE: &str = ".active";
const LEGACY_BACKUP_PREFIX: &str = ".migration-backup-";
const PROFILE_ID_MAX_LEN: usize = 64;

/// Root data directory of C-Chat.
/// Lives in a hidden `.cchat-data` folder next to the executable, so the
/// whole installation stays self-contained and portable. The `CCHAT_HOME`
/// environment variable still overrides it for fully isolated instances
/// (separate identity, account and history on the same machine).
pub(crate) fn data_dir_root() -> PathBuf {
    if let Ok(custom) = std::env::var("CCHAT_HOME") {
        let custom = custom.trim().to_string();
        if !custom.is_empty() {
            return PathBuf::from(custom);
        }
    }
    // Mobile: the executable sits in a read-only app bundle. The writable home
    // is the sandbox container; app data belongs in its Application Support
    // folder (iOS) — the same place the platform expects app state to live.
    #[cfg(target_os = "ios")]
    {
        let home = std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."));
        return home
            .join("Library")
            .join("Application Support")
            .join("com.cchat.app")
            .join(".cchat-data");
    }
    #[cfg(target_os = "android")]
    {
        let home = std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."));
        return home.join(".cchat-data");
    }
    // Desktop: resolve against the executable's own directory, never the CWD.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|p| p.join(".cchat-data")))
            .unwrap_or_else(|| PathBuf::from(".cchat-data"))
    }
}

/// Directory holding one folder per account (`<root>/profiles`).
fn profiles_dir() -> PathBuf {
    data_dir_root().join(PROFILES_DIR_NAME)
}

/// Path of the active-profile marker (`<root>/.active`).
fn active_profile_path() -> PathBuf {
    data_dir_root().join(ACTIVE_PROFILE_FILE)
}

/// Atomically switch the active-account marker. All global path helpers
/// (`current_data_dir()` and friends) resolve against the new account
/// immediately after this returns.
pub fn set_active_account(account_id: &str) -> anyhow::Result<()> {
    if !is_valid_account_id(account_id) {
        anyhow::bail!("invalid account id");
    }
    write_atomic(&active_profile_path(), account_id.as_bytes())
}

/// Serializes tests that mutate the process-global CCHAT_HOME variable
/// (data-dir tests and account tests must never run concurrently).
#[cfg(test)]
pub(crate) static CCHAT_HOME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Acquire [`CCHAT_HOME_LOCK`], tolerating a poisoned mutex: one failing test
/// must not turn every other home-directory test into a confusing
/// `PoisonError` (that is what the old `.lock().unwrap()` call sites did).
#[cfg(test)]
pub(crate) fn lock_cchat_home() -> std::sync::MutexGuard<'static, ()> {
    CCHAT_HOME_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// Account ids are short path-safe tokens (`[A-Za-z0-9_-]`, no dots).
pub(crate) fn is_valid_account_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= PROFILE_ID_MAX_LEN
        && id != "."
        && id != ".."
        && !id.chars().any(|c| c == '/' || c == '\\')
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// Data directory of a specific account, always under `<root>/profiles/`.
/// Invalid ids fall back to the built-in default account.
pub fn data_dir(account_id: &str) -> PathBuf {
    if is_valid_account_id(account_id) {
        profiles_dir().join(account_id)
    } else {
        profiles_dir().join(DEFAULT_ACCOUNT_ID)
    }
}

/// Identifier of the currently active account, read from the `.active`
/// marker. Falls back to the built-in default account.
pub fn current_account_id() -> String {
    std::fs::read_to_string(active_profile_path())
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|id| is_valid_account_id(id))
        .unwrap_or_else(|| DEFAULT_ACCOUNT_ID.to_string())
}

/// Data directory of the currently active account.
pub fn current_data_dir() -> PathBuf {
    data_dir(&current_account_id())
}

/// Profile registry persisted at `<root>/profiles.json`.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct ProfilesRegistry {
    scheme: u32,
    #[serde(default)]
    pub(crate) profiles: BTreeMap<String, ProfileEntry>,
}

/// Per-profile metadata stored in the registry.
#[derive(Debug, serde::Serialize, serde::Deserialize, Clone)]
pub(crate) struct ProfileEntry {
    #[serde(default)]
    pub(crate) created_at: String,
}

/// Read the profile registry, tolerating a missing/corrupt file (an empty
/// registry is returned and re-created by `ensure_layout`).
pub(crate) fn read_profiles_registry() -> ProfilesRegistry {
    read_profiles_registry_at(&data_dir_root())
}

/// Same, against an explicit root (tests and the delete path build their own).
pub(crate) fn read_profiles_registry_at(root: &Path) -> ProfilesRegistry {
    std::fs::read(root.join(PROFILES_REGISTRY))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<ProfilesRegistry>(&bytes).ok())
        .unwrap_or(ProfilesRegistry {
            scheme: 1,
            profiles: BTreeMap::new(),
        })
}

/// Persist the profile registry atomically.
pub(crate) fn write_profiles_registry(registry: &ProfilesRegistry) -> anyhow::Result<()> {
    write_profiles_registry_at(&data_dir_root(), registry)
}

pub(crate) fn write_profiles_registry_at(root: &Path, registry: &ProfilesRegistry) -> anyhow::Result<()> {
    std::fs::create_dir_all(root)?;
    write_atomic(&root.join(PROFILES_REGISTRY), &serde_json::to_vec_pretty(registry)?)
}

pub(crate) fn now_string() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs().to_string())
        .unwrap_or_else(|_| "0".to_string())
}

/// Atomically write `bytes` to `path` (temp file + rename).
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Ensure the profile registry exists and the `.active` marker is present.
///
/// The built-in `default` account is seeded **only when the registry is
/// completely empty** — i.e. a fresh install. Seeding it unconditionally would
/// resurrect a deleted account on the next launch, which is exactly the kind of
/// "delete didn't delete" behaviour this feature exists to avoid.
/// Idempotent.
fn ensure_layout(root: &Path) -> anyhow::Result<()> {
    let mut registry = std::fs::read(root.join(PROFILES_REGISTRY))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<ProfilesRegistry>(&bytes).ok())
        .unwrap_or(ProfilesRegistry {
            scheme: 1,
            profiles: BTreeMap::new(),
        });
    if registry.profiles.is_empty() {
        registry
            .profiles
            .entry(DEFAULT_ACCOUNT_ID.to_string())
            .or_insert_with(|| ProfileEntry {
                created_at: now_string(),
            });
    }
    write_atomic(
        &root.join(PROFILES_REGISTRY),
        &serde_json::to_vec_pretty(&registry)?,
    )?;

    let active = root.join(ACTIVE_PROFILE_FILE);
    // Fallback targets: `default` if it still exists, else any registered account.
    let fallback = if registry.profiles.contains_key(DEFAULT_ACCOUNT_ID) {
        DEFAULT_ACCOUNT_ID.to_string()
    } else {
        registry
            .profiles
            .keys()
            .next()
            .cloned()
            .unwrap_or_else(|| DEFAULT_ACCOUNT_ID.to_string())
    };
    let current = std::fs::read_to_string(&active).ok().map(|s| s.trim().to_string());
    let stale = match current {
        None => true,
        // A marker pointing at a deleted account would make the next start
        // silently generate a brand-new identity under that id — the opposite
        // of what "deleted" means.
        Some(id) => {
            !registry.profiles.contains_key(&id)
                || !root.join(PROFILES_DIR_NAME).join(&id).join("data.db").exists()
        }
    };
    if stale {
        write_atomic(&active, fallback.as_bytes())?;
    }
    Ok(())
}

/// Recursively copy a file or directory into `dst`.
fn copy_path(src: &Path, dst: &Path) -> anyhow::Result<()> {
    if src.is_dir() {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            copy_path(&entry.path(), &dst.join(entry.file_name()))?;
        }
    } else {
        std::fs::create_dir_all(dst.parent().expect("copy target has a parent"))?;
        std::fs::copy(src, dst)?;
    }
    Ok(())
}

/// One-time migration from the legacy single-account layout. Old releases
/// put the account's files directly in the data root; on first launch with no
/// `profiles/` folder yet, everything is copied into a timestamped backup
/// folder first and only then moved into `profiles/default/`, so no data is
/// lost if the process dies mid-migration. Returns true when a legacy layout
/// was migrated.
pub fn migrate_legacy_layout() -> anyhow::Result<bool> {
    let root = data_dir_root();
    if !root.exists() || profiles_dir().exists() {
        return Ok(false);
    }
    migrate_root_into_default(&root, &profiles_dir())
}

fn migrate_root_into_default(root: &Path, profiles: &Path) -> anyhow::Result<bool> {
    // Everything in the root except the multi-account bookkeeping and any
    // leftover backup folders is treated as legacy account data.
    let mut children = Vec::new();
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) => return Err(e.into()),
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let n = name.to_string_lossy();
        if n == PROFILES_DIR_NAME
            || n == PROFILES_REGISTRY
            || n == ACTIVE_PROFILE_FILE
            || n.starts_with(LEGACY_BACKUP_PREFIX)
        {
            continue;
        }
        children.push(entry.path());
    }

    // Only migrate when the root actually holds app data; a stray file alone
    // is not a reason to rehome anything.
    let looks_like_app_data = children.iter().any(|p| {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        name == "data.db"
            || name == "identity.key"
            || name == "x25519.key"
            || ((name == "logs" || name == "received") && p.is_dir())
    });
    if !looks_like_app_data {
        return Ok(false);
    }

    let default_dir = profiles.join(DEFAULT_ACCOUNT_ID);
    std::fs::create_dir_all(&default_dir)?;

    // 1) Backup: copy every legacy entry before moving anything.
    let backup = root.join(format!(
        "{}{}-{}",
        LEGACY_BACKUP_PREFIX,
        now_string(),
        std::process::id()
    ));
    std::fs::create_dir_all(&backup)?;
    for child in &children {
        copy_path(child, &backup.join(child.file_name().expect("child has a name")))?;
    }
    // 2) Move each entry into the profile dir (same volume, so a rename).
    for child in &children {
        let dest = default_dir.join(child.file_name().expect("child has a name"));
        if !dest.exists() {
            std::fs::rename(child, &dest)?;
        } else if child.exists() {
            // A previous attempt may have left a duplicate; drop the stray one.
            std::fs::remove_dir_all(child).or_else(|_| std::fs::remove_file(child))?;
        }
    }
    // 3) The move succeeded, so the safety copy is no longer needed.
    let _ = std::fs::remove_dir_all(&backup);
    Ok(true)
}

/// Ensure the data directory exists — creating and hiding it on first run,
/// re-using it as-is afterwards. Returns the canonical directory.
pub fn ensure_data_dir() -> anyhow::Result<PathBuf> {
    let root = data_dir_root();
    std::fs::create_dir_all(&root)?;
    #[cfg(windows)]
    mark_data_dir_hidden(&root);
    std::fs::create_dir_all(&profiles_dir())?;
    ensure_layout(&root)?;
    let dir = current_data_dir();
    std::fs::create_dir_all(&dir)?;
    // Fail fast with a readable error when the location is read-only (e.g. the
    // app sits in Program Files without write permission) instead of exiting
    // silently later when the database or identity key is created.
    let probe = dir.join(".write-probe");
    std::fs::write(&probe, b"cchat")
        .map_err(|e| anyhow::anyhow!("无法写入数据目录 {}: {e}", dir.display()))?;
    let _ = std::fs::remove_file(&probe);
    Ok(dir)
}

// ---------------------------------------------------------------------------
// Native startup error reporting
// ---------------------------------------------------------------------------

/// Show a native message box. Startup failures must never look like a silent
/// exit when the release build has no console attached.
fn show_native_error(title: &str, message: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "user32")]
        extern "system" {
            fn MessageBoxW(
                hwnd: *mut core::ffi::c_void,
                text: *const u16,
                caption: *const u16,
                u_type: u32,
            ) -> i32;
        }

        let wide = |s: &str| -> Vec<u16> {
            std::ffi::OsStr::new(s)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        };
        let text = wide(message);
        let caption = wide(title);
        // MB_OK | MB_ICONERROR | MB_SETFOREGROUND
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                caption.as_ptr(),
                0x0000_0010 | 0x0001_0000,
            );
        }
    }
    #[cfg(not(windows))]
    {
        eprintln!("{title}: {message}");
    }
}

/// Verify that the WebView2 runtime is available before Tauri tries to create
/// the window. Without it Tauri fails during startup and, in a release build
/// with no console, the process would otherwise disappear silently.
#[cfg(windows)]
fn check_webview2() -> Result<(), String> {
    match tauri::webview_version() {
        Ok(version) if !version.trim().is_empty() => Ok(()),
        _ => Err(
            "未检测到 Microsoft Edge WebView2 运行时，C-Chat 无法启动。\n\n\
             请安装 WebView2 后重新运行：\n\
             https://go.microsoft.com/fwlink/p/?LinkId=2124703"
                .to_string(),
        ),
    }
}

#[cfg(not(windows))]
fn check_webview2() -> Result<(), String> {
    Ok(())
}

// ---------------------------------------------------------------------------
// Path helpers
//
// Every on-disk location is derived from `current_data_dir()`. Switching the
// storage strategy (e.g. to AppData or a cloud-synced folder) only requires
// touching `data_dir()` below — nothing else hardcodes a concrete path.
// ---------------------------------------------------------------------------

/// Path of the SQLite database file (`<data dir>/data.db`).
pub fn db_path() -> PathBuf {
    current_data_dir().join("data.db")
}

/// Path of the ed25519 identity key (`<data dir>/identity.key`).
pub fn identity_key_path() -> PathBuf {
    current_data_dir().join("identity.key")
}

/// Path of the persisted X25519 secret key (`<data dir>/x25519.key`).
pub fn x25519_key_path() -> PathBuf {
    current_data_dir().join("x25519.key")
}

/// Directory for rotated application logs. Logs are process-level (the
/// tracing subscriber is initialized once per process), so they live at the
/// data ROOT rather than inside any single account folder — switching
/// accounts must not redirect the log stream into another profile.
pub fn logs_dir() -> PathBuf {
    data_dir_root().join("logs")
}

/// Directory for received files (`<data dir>/received`). No runtime consumer
/// remains since the pending-offer flow switched to user-chosen destinations
/// (P2-4 removed the last wrapper); the storage-strategy path test still
/// asserts the contract, so the helper is test-only now.
#[cfg(test)]
pub fn files_dir() -> PathBuf {
    current_data_dir().join("received")
}

/// Mark the data folder with FILE_ATTRIBUTE_HIDDEN on Windows.
#[cfg(windows)]
pub(crate) fn mark_data_dir_hidden(dir: &std::path::Path) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x0000_0002;

    #[link(name = "kernel32")]
    extern "system" {
        fn SetFileAttributesW(lp_file_name: *const u16, dw_file_attributes: u32) -> i32;
    }

    let wide: Vec<u16> = OsStr::new(dir)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let _ = SetFileAttributesW(wide.as_ptr(), FILE_ATTRIBUTE_HIDDEN);
    }
}

#[cfg(test)]
mod live_tests;

/// The one entry the UI starts through. On iOS/Android the OS calls this via
/// the exported `start_app` symbol (`mobile_entry_point`); on desktop the
/// `main` binary calls [`run_desktop`], which adds the CLI switch on top.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    if let Err(message) = run_app() {
        show_native_error("C-Chat 启动失败", &message);
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        std::process::exit(1);
    }
}

/// Desktop binary entry: answers the headless `--validate-extension` switch
/// before any window, database or single-instance lock exists. Nothing else
/// runs for it, so a CI job can check a package on a headless machine — or
/// while the app is already open. See docs/BRIDGE.md §11.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn run_desktop() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = ext::check::run_cli(&args) {
        std::process::exit(code);
    }
    run();
}

fn run_app() -> Result<(), String> {
    // The restore swap replaces the data directory during startup. On Windows,
    // a directory that is the current working directory is held by the process
    // and cannot be removed, which would make the swap fail if a launcher or
    // shortcut started the app with CWD set to the data directory. Always run
    // from the executable's own directory instead of inheriting the CWD.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            let _ = std::env::set_current_dir(exe_dir);
        }
    }

    // A missing WebView2 runtime makes Tauri abort window creation. Check it
    // up front so the user gets an actionable native dialog.
    check_webview2()?;

    // One-time rehoming of pre multi-account installs: their files sit in the
    // data root instead of `profiles/default/`. Must run before the restore
    // swap and before any other data-dir access.
    if let Err(e) = migrate_legacy_layout() {
        return Err(format!("无法迁移旧版数据目录：{e}"));
    }

    // Startup: the hidden .cchat-data folder must exist before anything else
    // touches the database, identity keys or logs.
    if let Err(e) = ensure_data_dir() {
        return Err(format!("无法初始化数据目录：{e}"));
    }

    // Initialize logging with file rotation and sensitive data redaction
    if let Err(e) = logging::init_logging() {
        eprintln!("Failed to initialize logging: {e}");
    }
    info!(data_dir = %crate::current_data_dir().display(), "Data directory resolved");

    // Apply a staged backup restore before the database is reopened (the data
    // folder is locked while the app runs, so the swap happens here).
    match backup::apply_pending_restore() {
        Ok(true) => info!("Staged backup restore applied"),
        Ok(false) => {}
        Err(e) => error!(error = %e, "Failed to apply pending restore"),
    }
    // Storage & identity of the ACTIVE account (the `.active` marker decides
    // which one that is; account switching swaps it at runtime — see
    // `account::switch_account`).
    let (state, net_rx) =
        account::build_account_state(&crate::current_data_dir())
            .expect("failed to open the active account");
    info!(
        account = %state.account_id,
        peer_id = %state.peer_id_str,
        "Identity ready"
    );

    // All commands observe the *currently active* account through the
    // manager; a switch replaces the snapshot underneath them.
    let mgr = account::AccountManager::new(state.clone());

    let state_for_setup = state.clone();

    let mut builder = tauri::Builder::default();
    // A deep link opens a new process on Windows; forward it to the running
    // instance instead. `CCHAT_HOME` explicitly asks for an isolated second
    // instance, so single-instance is disabled in that mode.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if std::env::var_os("CCHAT_HOME").is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }));
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let builder = builder.on_window_event(tray::on_window_event);
    let app = builder
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        // The active account snapshot, registered under the type commands and
        // the asset protocol actually ask for. `AccountManager` alone is not
        // enough: `try_state::<Arc<AppState>>()` would come back empty, and the
        // protocol would answer 403 `disabled` to every extension view — a
        // package that is enabled in the database, refused on the wire.
        .manage(state.clone())
        .manage(mgr)
        // Card 5: extension views load through one scoped protocol. It is the
        // only path by which third-party HTML reaches a webview, and it refuses
        // disabled packages, path traversal and the manifest itself.
        .register_uri_scheme_protocol("ccasset", |ctx, request| {
            use tauri::Manager;
            let path = request.uri().path().to_string();
            let root = ext::serve::root();
            let handle = ctx.app_handle();
            let enabled = |id: &str| {
                let Some(st) = handle.try_state::<std::sync::Arc<AppState>>() else {
                    // Not a refusal a package can fix: saying it once in the log
                    // is better than every view showing a bare JSON error.
                    tracing::error!(
                        "ccasset: application state is not managed; every view will read `disabled`"
                    );
                    return false;
                };
                ext::state_of(&st.db, id).as_deref() == Some("enabled")
            };
            // Card 12: only documents of packages that asked get the compat
            // shim, and only while the user's `storage` grant is in place.
            let compat = |id: &str| {
                handle
                    .try_state::<std::sync::Arc<AppState>>()
                    .and_then(|st| ext::web_compat(&st.db, id))
            };
            let served = ext::serve::serve(&root, enabled, compat, &path);
            if !served.ok() {
                tracing::debug!(
                    path = %path,
                    status = served.status,
                    reason = served.reason,
                    "extension asset refused"
                );
            }
            tauri::http::Response::builder()
                .status(served.status)
                .header("Content-Type", served.content_type)
                .header("X-Content-Type-Options", "nosniff")
                .header("Cache-Control", "no-store")
                // Card 18: the frame may not open its own socket. The only way
                // out is the host proxy, where the allowlist is enforced.
                .header("Content-Security-Policy", ext::serve::CSP)
                .body(std::borrow::Cow::<'static, [u8]>::Owned(served.body))
                .expect("protocol response builds")
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            let handle_for_network = handle.clone();
            // Card 37: `ask` doors ask the window they were called from.
            ext::attach_ask_window(&handle);
            // Tray menu — owned by the OS shell (desktop only; the mobile
            // stub returns Ok and draws nothing).
            if let Err(e) = tray::build(&handle) {
                error!(error = %e, "failed to build the tray icon");
            }

            tauri::async_runtime::spawn(async move {
                network::run_network(state_for_setup, handle_for_network, net_rx).await;
                error!("Network loop exited");
            });
            // 定时任务的心跳。它自己读「当前账户状态」，所以切账号不用重启它；
            // 换账户时第一次 tick 会先对新状态做一次冷启动补偿。
            assistant::tasks::spawn(handle.clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_bootstrap,
            commands::accept_compliance,
            commands::setup_user,
            commands::login,
            commands::get_profile,
            commands::update_avatar,
            commands::get_my_peer_id,
            commands::add_friend,
            commands::respond_friend,
            commands::get_friends,
            commands::global_search,
            commands::remove_friend,
            commands::get_discovered_peers,
            commands::assistant_join_group,
            commands::get_assistant_tasks,
            commands::get_assistant_recipients,
            commands::set_assistant_recipients,
            commands::get_assistant_actions,
            commands::get_agent_tools,
            commands::set_agent_tools,
            commands::create_assistant_task,
            commands::assistant_task_action,
            commands::assistant_skip_all_tasks,
            commands::get_assistant_config,
            commands::set_assistant_config,
            commands::clear_assistant_key,
            commands::test_assistant_connection,
            commands::set_close_to_tray,
            commands::copy_text,
            commands::read_clipboard,
            commands::create_group,
            commands::issue_invite_code,
            commands::revoke_invite_code,
            commands::list_invite_codes,
            commands::join_group_by_code,
            commands::get_groups,
            commands::get_group_members,
            commands::set_member_role,
            commands::transfer_ownership,
            commands::update_group_meta,
            commands::remove_member,
            commands::set_history_policy,
            commands::disband_group,
            commands::leave_group,
            commands::get_receipt_counts,
            commands::send_message,
            commands::edit_message,
            commands::export_chat_zip,
            commands::send_pasted_image,
            commands::forward_message,
            commands::retry_message,
            commands::get_messages,
            commands::toggle_fold_messages,
            commands::recall_message,
            commands::read_image_data,
            commands::get_message_telemetry,
            commands::send_file,
            commands::send_group_file,
              commands::abort_file_transfer,
              commands::retry_file_transfer,
            commands::accept_file_transfer,
            commands::decline_file_transfer,
            commands::get_safety_code,
            commands::get_setting_cmd,
            commands::set_setting_cmd,
            commands::get_dev_mode,
            commands::set_dev_mode,
            commands::get_relay_fallback_notice,
            commands::get_net_status,
            commands::export_backup,
            commands::backup_local_now,
            commands::auto_backup_if_due,
            commands::check_update,
            commands::set_tray_unread,
            commands::restore_backup,
            commands::cancel_restore,
            commands::finish_restore,
            commands::pending_restore_env,
            // .ccconfig portable environment packages (B1)
            config_portability::export_config,
            config_portability::preview_config_import,
            config_portability::apply_config_import,
            config_portability::cancel_config_import,
            account::list_accounts,
            account::create_account,
            account::switch_account,
            account::delete_account,
            // Native slash commands: /clear /ping /help (moved out of the
            // removed plugin subsystem; @-mentions ride send_message's
            // mentions arg)
            commands::slash::list_commands,
            commands::slash::execute_command,
            // v2 extension registry (card 2): one manifest, three view
            // containers, per-permission switches, no state machine.
            commands::ext::list_extensions,
            commands::ext::set_extension_enabled,
            commands::ext::set_extension_permission,
            commands::ext::set_extension_scope,
            // card 37: an `ask` door is answered at the moment it is called.
            commands::ext::answer_permission_ask,
            commands::ext::ext_storage_get,
            commands::ext::ext_storage_set,
            commands::ext::ext_storage_delete,
            commands::ext::ext_storage_keys,
            // card 7: the user-facing door (zip install) and its folder.
            commands::ext::install_extension_zip,
            commands::ext::extensions_dir,
            // card 17: removal — off, then gone (folder + rows + drawer).
            commands::ext::uninstall_extension,
            // card 18: the one way out — allowlisted HTTP through the host.
            commands::ext::ext_http_request,
            // card 19: the host's ledger, read back to the person it protects.
            commands::ext::extension_audit,
            commands::ext::ext_report_failure,
            commands::ext::ext_report_ok,
            commands::ext::ext_revoke_all,
            commands::ext::ext_notify,
            commands::ext::ext_clipboard_write,
            commands::ext::ext_file_pick,
            commands::ext::ext_file_read,
            commands::ext::ext_file_save,
            commands::ext::ext_folder_list,
            commands::ext::ext_folder_add,
            commands::ext::ext_folder_remove,
            commands::ext::ext_dir_list,
            commands::ext::ext_dir_read,
            commands::ext::ext_dir_write,
            commands::ext::ext_folder_make_writable,
            // card 8: the realtime band (rooms + frames + presence).
            commands::ext::ext_net_join,
            commands::ext::ext_net_leave,
            commands::ext::ext_net_send,
            commands::ext::ext_chat_send,
            commands::ext::ext_messages_read,
            commands::ext::ext_chat_send_media,
            commands::ext::ext_clipboard_allow_read,
            commands::ext::ext_clipboard_read,
            commands::ext::ext_messages_media,
            // card 13: developer tools — the view's own log, and the package
            // fingerprint behind "save → see".
            commands::ext::ext_log,
            commands::ext::ext_logs,
            commands::ext::ext_logs_clear,
            commands::ext::ext_stamp,
            // 卡 K: the programs the user registered. Host verbs, no plugin door.
            commands::launch::launch_targets,
            commands::launch::launch_pick,
            commands::launch::launch_add,
            commands::launch::launch_remove,
            commands::launch::launch_run,
            commands::launch::launch_stop,
            commands::launch::launch_state,
            commands::launch::launch_log,
            commands::launch::launch_log_dir,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application");

    // Graceful shutdown: close the iroh endpoint and router before the process
    // exits so peers see a clean QUIC close instead of a dropped connection.
    // The network loop performs the actual close and replies when done.
    let shutdown_state = state.clone();
    app.run(move |_handle, event| match event {
      tauri::RunEvent::ExitRequested { .. } => {
          shutdown_state.shutting_down.store(true, Ordering::SeqCst);
          let (tx, rx) = tokio::sync::oneshot::channel();
          if shutdown_state
              .net_tx
              .send(network::NetCommand::Shutdown { reply: tx })
              .is_ok()
          {
              info!("Waiting for network shutdown");
              let _ = tauri::async_runtime::block_on(async move {
                  let _ = tokio::time::timeout(std::time::Duration::from_secs(5), rx).await;
              });
          }
      }
      _ => {}
    });
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests (API-level verification, no UI involved)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod data_dir_tests {
    use super::*;

    // The tests below mutate the process-global CCHAT_HOME variable, so they
    // must never run concurrently (shared with the account tests). Every
    // acquisition goes through `crate::lock_cchat_home()`.

    #[test]
    fn data_dir_resolution_and_ensure() {
        let _guard = crate::lock_cchat_home();
        // Without CCHAT_HOME the data dir is the hidden folder next to the
        // executable, never a CWD-relative path.
        std::env::remove_var("CCHAT_HOME");
        let d = crate::current_data_dir();
        assert!(
            d.components()
                .any(|c| c.as_os_str() == std::ffi::OsStr::new(".cchat-data")),
            "got {d:?}"
        );
        assert!(d.is_absolute(), "must be absolute, got {d:?}");
        assert!(
            d.parent().is_some() && d.file_name().is_some(),
            "must be a child of some executable directory"
        );

        // The CCHAT_HOME override is still honored for isolated instances.
        std::env::set_var("CCHAT_HOME", "Z:/custom-place");
        assert_eq!(
            crate::current_data_dir(),
            PathBuf::from("Z:/custom-place").join("profiles").join("default")
        );
        // The default account maps onto profiles/default…
        assert_eq!(crate::data_dir(crate::DEFAULT_ACCOUNT_ID), crate::current_data_dir());
        // …while future accounts get their own folder under profiles/.
        assert_eq!(
            crate::data_dir("alice"),
            PathBuf::from("Z:/custom-place").join("profiles").join("alice")
        );
        // Invalid ids fall back to the default account folder instead of
        // escaping the data root.
        assert_eq!(
            crate::data_dir("../evil"),
            PathBuf::from("Z:/custom-place").join("profiles").join("default")
        );

        // ensure_data_dir creates a brand-new profile layout and reuses it.
        let base = std::env::temp_dir().join(format!("cchat-data-test-{}", std::process::id()));
        let home = base.join("home");
        std::env::set_var("CCHAT_HOME", &home);
        let created = crate::ensure_data_dir().unwrap();
        assert_eq!(created, home.join("profiles").join("default"));
        assert!(created.is_dir());
        // The registry registers the default account and .active points at it.
        assert!(home.join("profiles.json").is_file());
        let reg: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(home.join("profiles.json")).unwrap(),
        )
        .unwrap();
        assert!(reg["profiles"].get(crate::DEFAULT_ACCOUNT_ID).is_some());
        assert_eq!(
            std::fs::read_to_string(home.join(".active")).unwrap(),
            crate::DEFAULT_ACCOUNT_ID
        );
        crate::ensure_data_dir().unwrap();
        assert!(crate::current_data_dir().is_dir());

        // Every on-disk location must derive from current_data_dir() so a
        // storage strategy switch only ever touches that one function.
        let profile = home.join("profiles").join("default");
        assert_eq!(crate::db_path(), profile.join("data.db"));
        assert_eq!(crate::identity_key_path(), profile.join("identity.key"));
        assert_eq!(crate::x25519_key_path(), profile.join("x25519.key"));
        // Logs are process-level (account-agnostic) and live at the root.
        assert_eq!(crate::logs_dir(), home.join("logs"));
        assert_eq!(crate::files_dir(), profile.join("received"));

        let _ = std::fs::remove_dir_all(&base);

        std::env::remove_var("CCHAT_HOME");
    }

    #[test]
    fn legacy_root_data_migrates_into_default_profile() {
        let _guard = crate::lock_cchat_home();
        let base = std::env::temp_dir().join(format!("cchat-migrate-test-{}", std::process::id()));
        let home = base.join("home");
        // Simulate a legacy install: account files directly in the data root
        // and no profiles/ folder yet.
        std::fs::create_dir_all(home.join("logs")).unwrap();
        std::fs::create_dir_all(home.join("received")).unwrap();
        std::fs::write(home.join("data.db"), b"legacy-db").unwrap();
        std::fs::write(home.join("identity.key"), b"identity").unwrap();
        std::fs::write(home.join("x25519.key"), b"x-key").unwrap();
        std::fs::write(home.join("keepme.txt"), b"stray").unwrap();

        std::env::set_var("CCHAT_HOME", &home);
        assert!(crate::migrate_legacy_layout().unwrap());
        // Startup continues the same way the real app does.
        crate::ensure_data_dir().unwrap();

        let profile = home.join("profiles").join(crate::DEFAULT_ACCOUNT_ID);
        assert!(profile.join("data.db").exists());
        assert!(profile.join("identity.key").exists());
        assert!(profile.join("x25519.key").exists());
        assert!(profile.join("logs").is_dir());
        assert!(profile.join("received").is_dir());
        assert!(profile.join("keepme.txt").exists());
        // Old root is clean (the safety copy is removed after the successful
        // move), keeping only the multi-account bookkeeping.
        assert!(!home.join("data.db").exists());
        assert!(!home.join("identity.key").exists());
        let leftovers: Vec<String> = std::fs::read_dir(&home)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            leftovers
                .iter()
                .all(|s| s == "profiles" || s == "profiles.json" || s == ".active"),
            "unexpected root leftovers: {leftovers:?}"
        );
        assert_eq!(
            std::fs::read_to_string(home.join(".active")).unwrap(),
            crate::DEFAULT_ACCOUNT_ID
        );
        // current_data_dir resolves inside the profile folder.
        assert_eq!(crate::current_data_dir(), profile);

        // A second run is a no-op: profiles/ already exists.
        assert!(!crate::migrate_legacy_layout().unwrap());

        let _ = std::fs::remove_dir_all(&base);
        std::env::remove_var("CCHAT_HOME");
    }
}

