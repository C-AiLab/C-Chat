// Multi-account management
//
// C-Chat keeps one folder per account under `<root>/profiles/<account id>/`
// (own database, own ed25519/X25519 keys — i.e. own node id and own social
// graph). The `AccountManager` owns the AppState of the *currently active*
// account behind an `ArcSwap`: every Tauri command takes a cheap snapshot via
// `current()`, and `switch_account` swaps the whole state underneath them.
//
// Switching at runtime (no process restart):
//   1. verify the target account's Argon2 password,
//   2. stop the old network loop and wait for full teardown (ports released),
//   3. build a fresh AppState from the target account's folder,
//   4. flip the `.active` marker, swap the ArcSwap, respawn the network,
//   5. emit `account-switched` so the frontend resets and re-routes.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwap;
use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::{mpsc, oneshot};
use tracing::{info, warn};

use crate::network::{self, NetCommand};
use crate::{events, AppState};

/// How long a switch waits for the old network loop to tear down before
/// giving up (leaves the app in its previous, unchanged state).
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(20);

// ---------------------------------------------------------------------------
// Manager
// ---------------------------------------------------------------------------

/// Owns the state of the active account. Commands snapshot it with
/// `current()`; `switch_account` replaces it atomically.
pub struct AccountManager {
    state: ArcSwap<AppState>,
    /// Serializes switches (hot switch + concurrent switch = disaster).
    switch_lock: tokio::sync::Mutex<()>,
}

impl AccountManager {
    pub fn new(initial: Arc<AppState>) -> Arc<Self> {
        Arc::new(Self {
            state: ArcSwap::from(initial),
            switch_lock: tokio::sync::Mutex::new(()),
        })
    }

    /// Snapshot of the currently active account's state.
    pub fn current(&self) -> Arc<AppState> {
        self.state.load_full()
    }

    fn replace(&self, next: Arc<AppState>) {
        self.state.store(next);
    }
}

// ---------------------------------------------------------------------------
// State construction
// ---------------------------------------------------------------------------

/// Build a complete AppState for the account living in `dir` (its own db,
/// identity and X25519 keys). Returns the state together with the receiver
/// end of its network command channel — the caller spawns `run_network`
/// with both. Does not touch the network, the registry or the `.active`
/// marker, so a failure here never corrupts the current session.
pub fn build_account_state(dir: &Path) -> anyhow::Result<(Arc<AppState>, mpsc::UnboundedReceiver<NetCommand>)> {
    std::fs::create_dir_all(dir)?;
    let account_id = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| crate::DEFAULT_ACCOUNT_ID.to_string());

    let database = crate::db::Database::init(&dir.join("data.db"))?;
    let identity = crate::crypto::Identity::load_or_generate(&dir.join("identity.key"))?;
    let x_secret = crate::user::load_or_generate_x_secret_at(&dir.join("x25519.key"))?;
    let x_pub = crate::user::x_public_key(&x_secret);

    // Derive the iroh identity from the same ed25519 key (32-byte seed);
    // peer_id_str is the canonical iroh hex node id everything keys on.
    let iroh_secret = iroh::SecretKey::from_bytes(identity.signing_key_bytes());
    let iroh_public = iroh_secret.public();
    let peer_id_str = iroh_public.to_string();

    let (net_tx, net_rx) = mpsc::unbounded_channel();
    // Dev telemetry cache, shared between the AppState (commands read it)
    // and the inbound pipeline's TelemetryStage (bomb 1's first real stage).
    let telemetry = std::sync::Arc::new(crate::telemetry::TelemetryCache::default());
    // Privacy-mode snapshot: the relay mode is bound when the endpoint
    // starts, so a runtime toggle only applies after a restart.
    let privacy_mode =
        crate::user::get_setting(&database, "privacy_mode").as_deref() == Some("1");
    let state = Arc::new(AppState {
        db: database,
        identity,
        iroh_secret,
        iroh_public,
        x_secret,
        x_pub,
        peer_id_str,
        net_tx,
        // Bomb 1: outbound passthrough-only; inbound walks through
        // TelemetryStage first — receive-side telemetry rides the pipeline.
        outbound_pipeline: crate::messaging::MessagePipeline::new(),
        inbound_pipeline: crate::messaging::InboundPipeline::new(telemetry.clone()),
        account_id: account_id.clone(),
        data_dir: dir.to_path_buf(),
        username: std::sync::Mutex::new(None),
        avatar: std::sync::Mutex::new(("pixel".to_string(), String::new())),
        sessions: std::sync::Mutex::new(std::collections::HashMap::new()),
        discovered: std::sync::Mutex::new(std::collections::HashMap::new()),
        online: std::sync::Mutex::new(std::collections::HashSet::new()),
        links: std::sync::Mutex::new(std::collections::HashMap::new()),
        live_ever: std::sync::Mutex::new(std::collections::HashSet::new()),
        transfers: crate::files::TransferRegistry::new(),
        pending_joins: std::sync::Mutex::new(std::collections::HashMap::new()),
        logged_in: std::sync::atomic::AtomicBool::new(false),
        relay_active: std::sync::atomic::AtomicBool::new(false),
        // Set just before the network loop tears the endpoint down, so
        // background monitors stop touching it.
        shutting_down: std::sync::atomic::AtomicBool::new(false),
        relay_fallback_notice: std::sync::Mutex::new(None),
        // Privacy-mode snapshot: the relay mode is bound when the endpoint
        // starts, so a runtime toggle only applies after a restart.
        privacy_mode_active: std::sync::atomic::AtomicBool::new(privacy_mode),
        net_status: std::sync::Mutex::new("connecting".to_string()),
        telemetry,
    });
    // 本地助手：身份文件 + friends 行。幂等，切账号时跟着新 AppState 走。
    // 放在这里而不是登录流程里，是因为助手属于"账户状态"而不是"会话状态"。
    let _ = crate::assistant::ensure(&state);

    info!(account = %account_id, "Account state built");
    Ok((state, net_rx))
}

// ---------------------------------------------------------------------------
// Account metadata (registry + per-account user row)
// ---------------------------------------------------------------------------

/// One entry of `list_accounts`: registry metadata plus the account's
/// display profile (read straight from its database, if any).
#[derive(Serialize, Clone)]
pub struct AccountInfo {
    pub account_id: String,
    pub created_at: String,
    /// The account has completed first-run setup (a user row exists).
    pub has_user: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_data: Option<String>,
    /// This account is the one currently active in the app.
    pub is_active: bool,
}

/// Data directory of a registered account (fail-closed: only registry ids).
fn account_dir(account_id: &str) -> Option<PathBuf> {
    let registry = crate::read_profiles_registry();
    registry
        .profiles
        .contains_key(account_id)
        .then(|| crate::data_dir(account_id))
}

/// Read the account's user row (username + avatar) without building a full
/// AppState. A missing database or user row simply yields `None` — listing
/// must never fail because one account is half-initialized.
fn read_account_profile(dir: &Path) -> Option<(String, String, String)> {
    let db_path = dir.join("data.db");
    if !db_path.exists() {
        return None;
    }
    let db = crate::db::Database::new(&db_path).ok()?;
    db.query_row(
        "SELECT username, avatar_type, avatar_data FROM users WHERE id = 1",
        &[],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
            ))
        },
    )
    .ok()
}

/// Verify a password against an account's stored Argon2 hash. Accounts
/// without a user row have nothing to verify and accept any password (the
/// frontend routes them to first-run setup instead of chat). A missing
/// database is an error — verification must never create files.
///
/// (P0-c note: the privileged-extension ticket flow that was the second
/// consumer went with the plugin subsystem, docs/PLUGIN_EXCISION.md; the
/// login screen remains the sole consumer.)
pub fn verify_account_password(dir: &Path, password: &str) -> Result<bool, String> {
    let db_path = dir.join("data.db");
    if !db_path.exists() {
        return Err("account database is missing".into());
    }
    let db = crate::db::Database::new(&db_path).map_err(|e| format!("account database unreadable: {e}"))?;
    let hash = match db.query_row(
        "SELECT password_hash FROM users WHERE id = 1",
        &[],
        |r| r.get::<_, String>(0),
    ) {
        Ok(hash) => hash,
        Err(_) => return Ok(true), // no user yet — nothing to check against
    };
    Ok(user_verify(password, &hash))
}

fn user_verify(password: &str, hash: &str) -> bool {
    use argon2::password_hash::PasswordVerifier;
    let Ok(parsed) = argon2::PasswordHash::new(hash) else {
        return false;
    };
    argon2::Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// All accounts in the registry, with their display profile and which one
/// is currently active. Used by the login dropdown and the account switcher.
#[tauri::command]
pub fn list_accounts(mgr: State<'_, Arc<AccountManager>>) -> Vec<AccountInfo> {
    let registry = crate::read_profiles_registry();
    let active = mgr.current().account_id.clone();
    let mut accounts: Vec<AccountInfo> = registry
        .profiles
        .into_iter()
        .map(|(account_id, entry)| {
            let dir = crate::data_dir(&account_id);
            let profile = read_account_profile(&dir);
            AccountInfo {
                has_user: profile.is_some(),
                username: profile.as_ref().map(|p| p.0.clone()),
                avatar_type: profile.as_ref().map(|p| p.1.clone()),
                avatar_data: profile.as_ref().map(|p| p.2.clone()),
                created_at: entry.created_at,
                is_active: account_id == active,
                account_id,
            }
        })
        .collect();
    // Active account first, then by creation time.
    accounts.sort_by(|a, b| b.is_active.cmp(&a.is_active).then(a.created_at.cmp(&b.created_at)));
    accounts
}

/// Create a new account in one step: a fresh folder with its own identity
/// keys plus the user row (nickname, Argon2 password hash, avatar).
///
/// The `account_id` is generated randomly by the backend (charset
/// `[A-Za-z0-9_-]`) and is used purely as the `profiles/<account_id>/`
/// folder name — it is derived from OS randomness, never from key material,
/// so it has no relation to the network-layer Peer ID (which is derived
/// from the account's own ed25519 key). The nickname is the only thing the
/// user ever sees or types.
///
/// Compliance acceptance is inherited from the currently active account
/// (the same person already accepted the terms), so a subsequent
/// `switch_account` auto-logs-in and lands straight in the chat.
#[tauri::command]
pub fn create_account(
    mgr: State<'_, Arc<AccountManager>>,
    nickname: String,
    password: String,
    avatar_type: String,
    avatar_data: String,
) -> Result<AccountInfo, String> {
    let nickname = nickname.trim();
    if nickname.len() < 2 || nickname.len() > 20 {
        return Err("nickname must be 2-20 characters".into());
    }
    if password.len() < 6 {
        return Err("password must be at least 6 characters".into());
    }

    let mut registry = crate::read_profiles_registry();

    // Random folder id: pure chance, unrelated to any key material / peer id.
    let id = generate_account_id(&registry);
    let dir = crate::data_dir(&id);

    // Materialize the account: folder + keys + schema-initialized database.
    let db = crate::db::Database::init(&dir.join("data.db")).map_err(|e| format!("cannot create account db: {e}"))?;
    let identity = crate::crypto::Identity::load_or_generate(&dir.join("identity.key"))
        .map_err(|e| format!("cannot create identity key: {e}"))?;
    crate::user::load_or_generate_x_secret_at(&dir.join("x25519.key"))
        .map_err(|e| format!("cannot create X25519 key: {e}"))?;

    // The user row, bound to this account's own identity (its peer id is
    // derived from its own fresh key — distinct from every other account).
    let peer_id_str = iroh::SecretKey::from_bytes(identity.signing_key_bytes()).public().to_string();
    let hash = crate::user::hash_password(&password).map_err(|e| format!("cannot hash password: {e}"))?;
    db.insert(
        "INSERT INTO users (username, password_hash, avatar_type, avatar_data, peer_id, public_key)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        &[
            &nickname.to_string(),
            &hash,
            &avatar_type,
            &avatar_data,
            &peer_id_str,
            &identity.public_key_bytes().to_vec(),
        ],
    )
    .map_err(|e| format!("cannot create user: {e}"))?;

    // The same person already accepted the terms for the active account.
    if crate::user::is_compliance_accepted(&mgr.current().db) {
        crate::user::accept_compliance(&db);
    }
    drop(db);

    let created_at = crate::now_string();
    registry
        .profiles
        .insert(id.clone(), crate::ProfileEntry { created_at: created_at.clone() });
    crate::write_profiles_registry(&registry).map_err(|e| format!("cannot save profile registry: {e}"))?;

    info!(account = %id, "Account created");
    Ok(AccountInfo {
        account_id: id,
        created_at,
        has_user: true,
        username: Some(nickname.to_string()),
        avatar_type: Some(avatar_type),
        avatar_data: Some(avatar_data),
        is_active: false,
    })
}

/// Random account id (`u_` + 10 alphanumeric chars) used purely as the
/// profile folder name. Generated from OS randomness — never from key
/// material — so it is guaranteed unrelated to the key-derived Peer ID.
fn generate_account_id(registry: &crate::ProfilesRegistry) -> String {
    use rand::distributions::Alphanumeric;
    use rand::Rng;
    loop {
        let suffix: String = rand::thread_rng()
            .sample_iter(&Alphanumeric)
            .take(10)
            .map(char::from)
            .collect();
        let id = format!("u_{suffix}");
        if !registry.profiles.contains_key(&id) && !crate::data_dir(&id).exists() {
            return id;
        }
    }
}

/// Phase payload of the `account-switched` event is [`events::AccountSwitchPhase`].
fn emit_switch_phase<R: tauri::Runtime>(app: &AppHandle<R>, phase: &'static str, account_id: &str) {
    let _ = app.emit(
        events::ACCOUNT_SWITCHED,
        &events::AccountSwitchPhase {
            phase: phase.to_string(),
            account_id: account_id.to_string(),
            profile: None,
            error: None,
        },
    );
}

fn emit_switch_failed<R: tauri::Runtime>(app: &AppHandle<R>, account_id: &str, error: &str) {
    let _ = app.emit(
        events::ACCOUNT_SWITCHED,
        &events::AccountSwitchPhase {
            phase: "failed".to_string(),
            account_id: account_id.to_string(),
            profile: None,
            error: Some(error.to_string()),
        },
    );
}

/// Hot-switch to another account without restarting the process.
///
/// The frontend shows a full-screen mask from `preparing` until `done`; the
/// previous account's state is untouched until the password check passes.
#[tauri::command]
pub async fn switch_account(
    mgr: State<'_, Arc<AccountManager>>,
    app: AppHandle,
    account_id: String,
    password: String,
) -> Result<(), String> {
    // One switch at a time; every other command keeps its own snapshot.
    let _guard = mgr.switch_lock.lock().await;

    let target = account_id.trim().to_string();
    if !crate::is_valid_account_id(&target) {
        return Err("invalid account id".into());
    }
    let Some(dir) = account_dir(&target) else {
        return Err("account not found".into());
    };
    if !dir.join("data.db").exists() {
        return Err("account data is missing".into());
    }
    let current = mgr.current();
    if target == current.account_id {
        return Err("this account is already active".into());
    }

    // 1. Verify the target's password before touching anything.
    let has_user = dir.join("data.db").exists()
        && read_account_profile(&dir).is_some();
    if has_user && !verify_account_password(&dir, &password)? {
        return Err("wrong password".into());
    }

    // 2. Tell the UI to clear state and raise the switch mask.
    emit_switch_phase(&app, "preparing", &target);

    // 3. Stop the old network loop and wait for full destruction so the
    //    QUIC/mDNS ports are released before the new endpoint binds.
    emit_switch_phase(&app, "teardown", &target);
    let (tx_done, rx_done) = oneshot::channel::<()>();
    match current.net_tx.send(NetCommand::Shutdown { reply: tx_done }) {
        Ok(()) => {
            if tokio::time::timeout(SHUTDOWN_TIMEOUT, rx_done).await.is_err() {
                let msg = "network shutdown timed out; please restart the app";
                emit_switch_failed(&app, &target, msg);
                return Err(msg.into());
            }
        }
        Err(_) => {
            // The loop already exited (e.g. endpoint bind failed earlier).
            warn!("Network loop was not running; skipping teardown");
        }
    }

    // 4. Build the new account's state. On failure the switch aborts with
    //    the previous account still in place (restart recommended).
    // Extensions are global, but their guests may have cached what this
    // profile told them (grants, chat ids). Drop every instance on switch so
    // the next event starts from the new profile's truth.
    crate::ext::runtime::forget_all();
    crate::ext::desktop::forget_all();
    let (new_state, net_rx) = match build_account_state(&dir) {
        Ok(built) => built,
        Err(e) => {
            let msg = format!("failed to load account: {e}");
            emit_switch_failed(&app, &target, &msg);
            return Err(msg);
        }
    };

    // 5. Backend-login when the account is set up (password already proven
    //    in step 1), re-subscribing group topics and announcing ourselves.
    let mut profile = None;
    if has_user && crate::user::is_compliance_accepted(&new_state.db) {
        match crate::user::login(&new_state, &password) {
            Ok(p) => {
                crate::commands::announce_after_login(&new_state);
                profile = Some(p);
            }
            Err(e) => warn!(error = %e, "Auto-login after switch failed; login page shown"),
        }
    }

    // 6. Flip the active marker (all global path helpers follow), swap the
    //    shared state and respawn the network loop for the new account.
    crate::set_active_account(&target)
        .map_err(|e| format!("cannot update active account marker: {e}"))?;
    mgr.replace(new_state.clone());
    let state_for_net = new_state;
    let app_for_net = app.clone();
    tauri::async_runtime::spawn(async move {
        network::run_network(state_for_net, app_for_net, net_rx).await;
    });

    info!(account = %target, "Account switched");
    let _ = app.emit(
        events::ACCOUNT_SWITCHED,
        &events::AccountSwitchPhase {
            phase: "done".to_string(),
            account_id: target,
            profile,
            error: None,
        },
    );
    Ok(())
}

/// Permanently remove one account: its whole folder (keys, database, received
/// files) and its registry row.
///
/// Split out from [`delete_account`] so the destructive step is one reviewable
/// function with no network, no UI, and an explicit home — tests can point it at
/// a temp directory. Deletion is not undoable: the ed25519/X25519 keys are gone,
/// so the peer id can never speak again, and nobody can prove they owned it in
/// order to announce a departure.
pub fn destroy_account_at(home: &Path, account_id: &str) -> anyhow::Result<()> {
    if !crate::is_valid_account_id(account_id) {
        anyhow::bail!("invalid account id");
    }
    let profiles = home.join("profiles");
    let dir = profiles.join(account_id);
    // The path is built from a validated id, but assert the shape anyway:
    // `remove_dir_all` is the one call that must never be pointed at the wrong
    // folder.
    if dir.parent() != Some(profiles.as_path()) || dir.file_name().map(|n| n.to_os_string()) != Some(account_id.into()) {
        anyhow::bail!("refusing to remove an unexpected path");
    }
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    let mut registry = crate::read_profiles_registry_at(home);
    if registry.profiles.remove(account_id).is_some() {
        crate::write_profiles_registry_at(home, &registry)?;
    }
    Ok(())
}

/// Delete an account: local destruction plus, when it is the active one, a
/// hot hand-over to the next account.
///
/// Two proofs of intent are required — the nickname (which row) and the
/// password (whose row). The last remaining account is refused: an app with no
/// account cannot start, so "delete the only one" is really "reset this device",
/// a different action with a bigger blast radius that needs its own flow.
///
/// What this deliberately does NOT do: tell peers. There is no server and no
/// protocol event for it, and a half-tested wire change is worse than an honest
/// limit (the UI says so before the user commits). Friends keep a contact who
/// will never come online again; everything already sent stays on their disk.
#[tauri::command]
pub async fn delete_account(
    mgr: State<'_, Arc<AccountManager>>,
    app: AppHandle,
    account_id: String,
    password: String,
    confirm_nickname: String,
) -> Result<(), String> {
    let _guard = mgr.switch_lock.lock().await;

    let target = account_id.trim().to_string();
    if !crate::is_valid_account_id(&target) {
        return Err("invalid account id".into());
    }
    let registry = crate::read_profiles_registry();
    if !registry.profiles.contains_key(&target) {
        return Err("account not found".into());
    }
    let dir = crate::data_dir(&target);
    if !dir.is_dir() {
        // Registry row without a folder: destructive cleanup is still allowed,
        // but only if the row is the thing being removed (nothing to lose).
        warn!(account = %target, "deleting a registry row with no account folder");
    }
    if registry.profiles.len() < 2 {
        return Err(
            "this is the only account left — an app with no account cannot start; delete data via a different flow"
                .into(),
        );
    }

    // Whose row: the nickname the user typed. Whose identity: the password.
    if let Some((name, _, _)) = read_account_profile(&dir) {
        if confirm_nickname.trim() != name.trim() {
            return Err("the typed nickname does not match this account".into());
        }
    }
    if dir.join("data.db").exists() && !verify_account_password(&dir, &password)? {
        return Err("wrong password".into());
    }

    let is_active = mgr.current().account_id == target;
    // Successor = the oldest other account (same order the switcher displays).
    let mut others: Vec<(String, String)> = registry
        .profiles
        .iter()
        .filter(|(id, _)| *id != &target)
        .map(|(id, e)| (id.clone(), e.created_at.clone()))
        .collect();
    others.sort_by(|a, b| a.1.cmp(&b.1));
    let successor = others.first().map(|(id, _)| id.clone());

    if is_active {
        emit_switch_phase(&app, "preparing", &target);
        // Move the marker first: if the process dies mid-wipe, startup finds a
        // valid account instead of regenerating an identity under a deleted id.
        if let Some(next) = &successor {
            crate::set_active_account(next).map_err(|e| e.to_string())?;
        }
        emit_switch_phase(&app, "teardown", &target);
        let current = mgr.current();
        let (tx_done, rx_done) = oneshot::channel::<()>();
        match current.net_tx.send(NetCommand::Shutdown { reply: tx_done }) {
            Ok(()) => {
                if tokio::time::timeout(SHUTDOWN_TIMEOUT, rx_done).await.is_err() {
                    let msg = "network shutdown timed out; please restart the app";
                    emit_switch_failed(&app, &target, msg);
                    return Err(msg.into());
                }
            }
            Err(_) => warn!("Network loop was not running; skipping teardown"),
        }
        crate::ext::runtime::forget_all();
        crate::ext::desktop::forget_all();
    }

    destroy_account_at(&crate::data_dir_root(), &target)
        .map_err(|e| format!("cannot remove account data: {e}"))?;
    info!(account = %target, active = is_active, "Account deleted");

    if is_active {
        let Some(next) = successor else {
            return Ok(());
        };
        let (new_state, net_rx) = match build_account_state(&crate::data_dir(&next)) {
            Ok(built) => built,
            Err(e) => {
                let msg = format!("deleted, but the next account could not be loaded: {e}");
                emit_switch_failed(&app, &next, &msg);
                return Err(msg);
            }
        };
        mgr.replace(new_state.clone());
        let app_for_net = app.clone();
        tauri::async_runtime::spawn(async move {
            network::run_network(new_state, app_for_net, net_rx).await;
        });
        // Same event the switcher already understands; profile: None means
        // "show the login page for this account" (its password was not reused).
        let _ = app.emit(
            events::ACCOUNT_SWITCHED,
            &events::AccountSwitchPhase {
                phase: "done".to_string(),
                account_id: next.clone(),
                profile: None,
                error: None,
            },
        );
        let _ = app.emit(
            events::ACCOUNT_DELETED,
            &events::AccountDeleted {
                account_id: target,
                active_after: Some(next),
            },
        );
    } else {
        let _ = app.emit(
            events::ACCOUNT_DELETED,
            &events::AccountDeleted {
                account_id: target,
                active_after: None,
            },
        );
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests (offline: temp CCHAT_HOME, no network / no UI)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Isolated data root per test. The caller must hold
    /// `crate::CCHAT_HOME_LOCK` for the whole test (the helpers read the
    /// process-global CCHAT_HOME, so these tests must never run
    /// concurrently with each other or the data-dir tests).
    struct TempHome(PathBuf);
    impl TempHome {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("cchat-acct-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::env::set_var("CCHAT_HOME", &dir);
            std::fs::create_dir_all(&dir).unwrap();
            crate::ensure_data_dir().unwrap();
            Self(dir)
        }
    }
    impl Drop for TempHome {
        fn drop(&mut self) {
            std::env::remove_var("CCHAT_HOME");
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Create a user row with a known password inside `dir`'s database.
    fn seed_user(dir: &Path, username: &str, password: &str) {
        let db = crate::db::Database::init(&dir.join("data.db")).unwrap();
        let hash = argon2::password_hash::PasswordHasher::hash_password(
            &argon2::Argon2::default(),
            password.as_bytes(),
            &argon2::password_hash::SaltString::generate(&mut argon2::password_hash::rand_core::OsRng),
        )
        .unwrap()
        .to_string();
        db.execute(
            "INSERT INTO users (username, password_hash, avatar_type, avatar_data, peer_id, public_key)
             VALUES (?1, ?2, 'pixel', '', 'peer', x'00')",
            &[&username, &hash],
        )
        .unwrap();
    }

    #[test]
    fn account_state_builder_creates_independent_identities() {
        let _guard = crate::lock_cchat_home();
        let _home = TempHome::new("build");
        let dir_a = crate::data_dir("alpha");
        let dir_b = crate::data_dir("beta");
        let (state_a, _rx_a) = build_account_state(&dir_a).unwrap();
        let (state_b, _rx_b) = build_account_state(&dir_b).unwrap();
        assert_eq!(state_a.account_id, "alpha");
        assert_eq!(state_a.data_dir, dir_a);
        // Distinct ed25519 keys -> distinct node ids, and the iroh identity
        // derives from the same seed as the signing key.
        assert_ne!(state_a.peer_id_str, state_b.peer_id_str);
        assert_eq!(
            state_a.peer_id_str,
            state_a.iroh_public.to_string()
        );
        // Rebuilding the same account reuses the persisted identity.
        let (state_a2, _rx) = build_account_state(&dir_a).unwrap();
        assert_eq!(state_a2.peer_id_str, state_a.peer_id_str);
    }

    #[test]
    fn account_password_verification_paths() {
        let _guard = crate::lock_cchat_home();
        let _home = TempHome::new("pw");
        let dir = crate::data_dir("gamma");
        std::fs::create_dir_all(&dir).unwrap();
        // No user yet: any password is accepted (routed to first-run setup).
        assert!(!dir.join("data.db").exists());
        // Verify against a half-initialized account (db missing) must fail
        // closed, not panic.
        assert!(verify_account_password(&dir, "x").is_err());

        seed_user(&dir, "gamma-user", "correct horse");
        assert!(verify_account_password(&dir, "correct horse").unwrap());
        assert!(!verify_account_password(&dir, "wrong").unwrap());
    }

    #[test]
    fn generated_account_ids_are_random_and_charset_safe() {
        let _guard = crate::lock_cchat_home();
        let _home = TempHome::new("genid");
        let mut seen = std::collections::HashSet::new();
        for _ in 0..50 {
            let id = generate_account_id(&crate::read_profiles_registry());
            // Valid folder name (charset + length) and never a duplicate.
            assert!(crate::is_valid_account_id(&id), "invalid id: {id}");
            assert!(id.starts_with("u_"));
            assert!(seen.insert(id.clone()), "duplicate id generated: {id}");
        }
    }

    #[test]
    fn registry_lookup_is_fail_closed() {
        let _guard = crate::lock_cchat_home();
        let _home = TempHome::new("reg");
        // Registered ids resolve; arbitrary (path-traversal) ids do not.
        let mut registry = crate::read_profiles_registry();
        registry.profiles.insert(
            "alice".to_string(),
            crate::ProfileEntry { created_at: "1".to_string() },
        );
        crate::write_profiles_registry(&registry).unwrap();
        assert!(account_dir("alice").is_some());
        assert!(account_dir("../evil").is_none());
        assert!(account_dir("unknown").is_none());
        // The active marker flips the global path helpers.
        crate::set_active_account("alice").unwrap();
        assert_eq!(crate::current_account_id(), "alice");
        assert_eq!(crate::current_data_dir(), crate::data_dir("alice"));
        // Invalid ids are rejected outright.
        assert!(crate::set_active_account("../evil").is_err());
    }

    /// Write a registry by hand: the struct's `scheme` field is private to
    /// `main.rs`, and a test should not need a constructor to describe state.
    fn write_registry(home: &Path, ids: &[&str]) {
        let mut entries = Vec::new();
        for (i, id) in ids.iter().enumerate() {
            entries.push(format!(r#""{id}":{{"created_at":"{}"}}"#, i + 1));
        }
        std::fs::write(
            home.join("profiles.json"),
            format!(r#"{{"scheme":1,"profiles":{{{}}}}}"#, entries.join(",")),
        )
        .unwrap();
    }

    fn seed_account(home: &Path, id: &str) {
        let dir = home.join("profiles").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("data.db"), b"db").unwrap();
        std::fs::write(dir.join("identity.key"), b"key").unwrap();
    }

    #[test]
    fn deleting_an_account_removes_its_folder_and_its_row_only() {
        let _guard = crate::lock_cchat_home();
        let home = TempHome::new("del-ok");
        seed_account(&home.0, "alpha");
        seed_account(&home.0, "beta");
        write_registry(&home.0, &["alpha", "beta"]);
        std::fs::write(home.0.join(".active"), b"beta").unwrap();

        destroy_account_at(&home.0, "alpha").unwrap();

        // Gone: folder, keys, database, registry row.
        assert!(!home.0.join("profiles").join("alpha").exists());
        let reg = crate::read_profiles_registry_at(&home.0);
        assert!(!reg.profiles.contains_key("alpha"));
        // Untouched: the other account and which one is active.
        assert!(home.0.join("profiles").join("beta").join("data.db").exists());
        assert!(reg.profiles.contains_key("beta"));
        assert_eq!(std::fs::read_to_string(home.0.join(".active")).unwrap(), "beta");
    }

    #[test]
    fn deleting_refuses_a_name_that_is_a_path() {
        let _guard = crate::lock_cchat_home();
        let home = TempHome::new("del-path");
        seed_account(&home.0, "keep");
        write_registry(&home.0, &["keep"]);

        // Everything outside `profiles/<valid-id>` is off limits — including
        // the root itself and a parent hop.
        for bad in ["..", ".", "", "a/b", "../keep", "keep/../keep", "C:\\keep", "keep"] {
            if bad == "keep" {
                continue; // the control: a valid id must work
            }
            assert!(destroy_account_at(&home.0, bad).is_err(), "`{bad}` must be refused");
        }
        assert!(home.0.join("profiles").join("keep").exists());
        // And the control case really does delete.
        destroy_account_at(&home.0, "keep").unwrap();
        assert!(!home.0.join("profiles").join("keep").exists());
    }

    #[test]
    fn a_deleted_account_is_not_resurrected_at_startup() {
        let _guard = crate::lock_cchat_home();
        let home = TempHome::new("del-boot");
        seed_account(&home.0, "beta");
        write_registry(&home.0, &["beta"]);
        // Simulating the worst crash window: the marker still names the account
        // that was deleted.
        std::fs::write(home.0.join(".active"), b"alpha").unwrap();

        crate::ensure_data_dir().unwrap();

        let reg = crate::read_profiles_registry_at(&home.0);
        assert!(
            !reg.profiles.contains_key("default"),
            "startup re-seeded the built-in default after it was deleted"
        );
        assert_eq!(
            std::fs::read_to_string(home.0.join(".active")).unwrap(),
            "beta",
            "a marker pointing at a deleted account must fall back to a real one"
        );
        // And startup must not have created a fresh identity under the dead id.
        assert!(!home.0.join("profiles").join("alpha").exists());
    }
}
