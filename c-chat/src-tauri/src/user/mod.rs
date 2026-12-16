// User management module
//
// First-launch setup (username + password + avatar), local-only login via
// argon2 password hashing, profile storage, and app settings.

use std::sync::Arc;

use argon2::password_hash::{rand_core::OsRng, SaltString};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde::{Deserialize, Serialize};
use tracing::{info, warn};
use x25519_dalek::{PublicKey, StaticSecret};

use crate::crypto::e2e;
use crate::db::Database;
use crate::logging::redact_username;
use crate::AppState;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone)]
pub struct ProfileInfo {
    pub username: String,
    pub avatar_type: String, // "pixel" | "image"
    pub avatar_data: String, // JSON pixel grid or base64 data URL
    pub peer_id: String,
}

// ---------------------------------------------------------------------------
// X25519 key (for E2E Diffie-Hellman)
// ---------------------------------------------------------------------------

/// Load or generate the X25519 static secret used for E2E key exchange.
/// Path-taking so the multi-account state builder can load an arbitrary
/// account's keys (not necessarily the active one).
pub fn load_or_generate_x_secret_at(path: &std::path::Path) -> anyhow::Result<StaticSecret> {
    if path.exists() {
        let bytes = std::fs::read(path)?;
        if bytes.len() == 32 {
            let mut key = [0u8; 32];
            key.copy_from_slice(&bytes);
            return Ok(StaticSecret::from(key));
        }
        warn!("X25519 key file has invalid size, regenerating");
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let secret = e2e::generate_x25519_secret();
    std::fs::write(path, secret.to_bytes())?;
    // Restrict file permissions to owner-only (0600) on Unix
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    info!("Generated new X25519 key for E2E encryption");
    Ok(secret)
}

pub fn x_public_key(secret: &StaticSecret) -> PublicKey {
    e2e::x25519_public_key(secret)
}

// ---------------------------------------------------------------------------
// Password hashing
// ---------------------------------------------------------------------------

pub(crate) fn hash_password(password: &str) -> anyhow::Result<String> {
    let salt = SaltString::generate(&mut OsRng);
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(|e| anyhow::anyhow!("password hash failed: {e}"))?;
    Ok(hash.to_string())
}

fn verify_password(password: &str, hash: &str) -> bool {
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

// ---------------------------------------------------------------------------
// Setup & login
// ---------------------------------------------------------------------------

pub fn has_user(db: &Database) -> bool {
    db.exists("SELECT COUNT(*) FROM users WHERE id = 1", &[])
        .unwrap_or(false)
}

/// First-launch setup: create the local user account.
pub fn setup_user(
    state: &Arc<AppState>,
    username: &str,
    password: &str,
    avatar_type: &str,
    avatar_data: &str,
) -> Result<ProfileInfo, String> {
    let username = username.trim();
    if username.len() < 2 || username.len() > 20 {
        return Err("username must be 2-20 characters".into());
    }
    if password.len() < 6 {
        return Err("password must be at least 6 characters".into());
    }
    if has_user(&state.db) {
        return Err("user already exists".into());
    }
    let hash = hash_password(password).map_err(|e| e.to_string())?;
    state.db.insert(
        "INSERT INTO users (username, password_hash, avatar_type, avatar_data, peer_id, public_key)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        &[
            &username,
            &hash,
            &avatar_type,
            &avatar_data,
            &state.peer_id_str,
            &state.identity.public_key_bytes().to_vec(),
        ],
    ).map_err(|e| e.to_string())?;

    info!(user = %redact_username(username), "User account created");
    let profile = ProfileInfo {
        username: username.to_string(),
        avatar_type: avatar_type.to_string(),
        avatar_data: avatar_data.to_string(),
        peer_id: state.peer_id_str.clone(),
    };
    state.set_logged_in(profile.clone());
    Ok(profile)
}

/// Unlock the local account with the password.
pub fn login(state: &Arc<AppState>, password: &str) -> Result<ProfileInfo, String> {
    let row = state.db.query_row(
        "SELECT username, password_hash, avatar_type, avatar_data FROM users WHERE id = 1",
        &[],
        |r| Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?.unwrap_or_default(),
        )),
    ).map_err(|_| "no user account found".to_string())?;

    if !verify_password(password, &row.1) {
        warn!("Login attempt with wrong password");
        return Err("wrong password".into());
    }
    info!(user = %redact_username(&row.0), "User logged in");
    let profile = ProfileInfo {
        username: row.0,
        avatar_type: row.2,
        avatar_data: row.3,
        peer_id: state.peer_id_str.clone(),
    };
    state.set_logged_in(profile.clone());
    Ok(profile)
}

pub fn get_profile(state: &Arc<AppState>) -> Result<ProfileInfo, String> {
    let row = state.db.query_row(
        "SELECT username, avatar_type, avatar_data FROM users WHERE id = 1",
        &[],
        |r| Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?.unwrap_or_default(),
            r.get::<_, Option<String>>(2)?.unwrap_or_default(),
        )),
    ).map_err(|_| "no user account found".to_string())?;
    Ok(ProfileInfo {
        username: row.0,
        avatar_type: row.1,
        avatar_data: row.2,
        peer_id: state.peer_id_str.clone(),
    })
}

/// Verify a password against the stored local account hash, if one exists.
/// Used by backup export so that backups are encrypted with the account
/// password (which the user can actually remember / recover with).
pub fn password_matches(state: &Arc<AppState>, password: &str) -> bool {
    let Ok(hash) = state.db.query_row(
        "SELECT password_hash FROM users WHERE id = 1",
        &[],
        |r| r.get::<_, String>(0),
    ) else {
        return true; // no account on this store yet — nothing to verify against
    };
    verify_password(password, &hash)
}

pub fn update_avatar(
    state: &Arc<AppState>,
    avatar_type: &str,
    avatar_data: &str,
) -> Result<ProfileInfo, String> {
    state.db.execute(
        "UPDATE users SET avatar_type = ?1, avatar_data = ?2 WHERE id = 1",
        &[&avatar_type, &avatar_data],
    ).map_err(|e| e.to_string())?;
    let profile = get_profile(state)?;
    state.refresh_profile(&profile);
    Ok(profile)
}

// ---------------------------------------------------------------------------
// Settings (key/value in SQLite)
// ---------------------------------------------------------------------------

pub fn get_setting(db: &Database, key: &str) -> Option<String> {
    db.query_row(
        "SELECT value FROM settings WHERE key = ?1",
        &[&key],
        |r| r.get::<_, String>(0),
    )
    .ok()
}

pub fn set_setting(db: &Database, key: &str, value: &str) {
    let _ = db.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        &[&key, &value],
    );
}

pub fn is_compliance_accepted(db: &Database) -> bool {
    get_setting(db, "compliance_accepted").as_deref() == Some("1")
}

pub fn accept_compliance(db: &Database) {
    set_setting(db, "compliance_accepted", "1");
    info!("Compliance agreement accepted");
}

/// Developer mode: a per-account, per-machine debugging stance. Stored in the
/// account's own settings table, never synced, never part of an export package.
/// It is a switch, not a key: it can only relax the `ask` state of doors named
/// in `permissions::DEV_EDITABLE`, and only while the app runs on this profile.
pub fn is_dev_mode(db: &Database) -> bool {
    get_setting(db, "dev_mode").as_deref() == Some("1")
}

pub fn set_dev_mode(db: &Database, on: bool) {
    set_setting(db, "dev_mode", if on { "1" } else { "0" });
    info!("Developer mode {}", if on { "enabled" } else { "disabled" });
}

// ---------------------------------------------------------------------------
// Helpers for the network layer
// ---------------------------------------------------------------------------

impl AppState {
    /// Build our public profile for wire exchange (None if not logged in).
    pub fn own_profile(&self) -> Option<crate::network::Profile> {
        let (avatar_type, avatar_data) = self.avatar.lock().expect("avatar mutex").clone();
        let username = self.username.lock().expect("username mutex").clone()?;
        Some(crate::network::Profile {
            username,
            avatar_type,
            avatar_data,
            ed_pub: B64.encode(self.identity.public_key_bytes()),
            x_pub: B64.encode(self.x_pub.as_bytes()),
        })
    }

    pub fn set_logged_in(&self, profile: ProfileInfo) {
        *self.username.lock().expect("username mutex") = Some(profile.username.clone());
        *self.avatar.lock().expect("avatar mutex") =
            (profile.avatar_type.clone(), profile.avatar_data.clone());
        self.logged_in.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn refresh_profile(&self, profile: &ProfileInfo) {
        *self.username.lock().expect("username mutex") = Some(profile.username.clone());
        *self.avatar.lock().expect("avatar mutex") =
            (profile.avatar_type.clone(), profile.avatar_data.clone());
    }
}
