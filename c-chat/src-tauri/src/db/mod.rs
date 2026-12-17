// Database module for SQLite operations

use rusqlite::{params, Connection, Row, ToSql};
use std::path::Path;
use std::sync::Mutex;
use thiserror::Error;
use tracing::{debug, info};

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, Error)]
pub enum DbError {
    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Migration error: {0}")]
    Migration(String),

    #[error("Data directory not found")]
    NoDataDir,
}

pub type Result<T> = std::result::Result<T, DbError>;

// ---------------------------------------------------------------------------
// Schema (embedded)
// ---------------------------------------------------------------------------

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS users (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    username TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    avatar_type TEXT NOT NULL DEFAULT 'pixel',
    avatar_data TEXT,
    peer_id TEXT,
    public_key BLOB,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS friends (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    peer_id TEXT NOT NULL UNIQUE,
    username TEXT NOT NULL,
    public_key BLOB NOT NULL,
    avatar_type TEXT,
    avatar_data TEXT,
    is_accepted INTEGER NOT NULL DEFAULT 0,
    is_incoming INTEGER NOT NULL DEFAULT 0,
    added_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS groups (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    invite_code TEXT NOT NULL UNIQUE,
    created_by TEXT,
    is_owner INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS group_members (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    group_id INTEGER NOT NULL,
    peer_id TEXT NOT NULL,
    username TEXT NOT NULL,
    joined_at TEXT NOT NULL DEFAULT (datetime('now')),
    FOREIGN KEY (group_id) REFERENCES groups(id) ON DELETE CASCADE,
    UNIQUE(group_id, peer_id)
);

CREATE TABLE IF NOT EXISTS messages (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    chat_id TEXT NOT NULL,
    chat_type TEXT NOT NULL DEFAULT 'direct',
    sender_peer_id TEXT NOT NULL,
    sender_username TEXT,
    content_type TEXT NOT NULL DEFAULT 'text',
    content TEXT NOT NULL,
    file_name TEXT,
    file_size INTEGER,
    thumbnail TEXT,
    timestamp TEXT NOT NULL DEFAULT (datetime('now')),
    is_sent INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS file_transfers (
    id TEXT PRIMARY KEY,
    peer_id TEXT NOT NULL,
    file_name TEXT NOT NULL,
    file_path TEXT,
    file_size INTEGER NOT NULL,
    transferred INTEGER NOT NULL DEFAULT 0,
    direction TEXT NOT NULL DEFAULT 'outgoing',
    status TEXT NOT NULL DEFAULT 'pending',
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_messages_chat_id ON messages(chat_id, timestamp);
CREATE INDEX IF NOT EXISTS idx_friends_peer_id ON friends(peer_id);
CREATE INDEX IF NOT EXISTS idx_group_members_group ON group_members(group_id);
"#;

// ---------------------------------------------------------------------------
// Migration tracking
// ---------------------------------------------------------------------------

const MIGRATION_TABLE_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS _migrations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    applied_at TEXT NOT NULL DEFAULT (datetime('now'))
);
"#;

// Migration 012: per-message delivery state (privacy/hardening line).
// Outgoing messages start as "pending" and only flip to "sent" once the
// transport (direct) or a group receipt confirms delivery. "failed" is
// surfaced in the UI as a retryable red exclamation mark.
const MESSAGE_DELIVERY_STATE_SQL: &str = r#"
ALTER TABLE messages ADD COLUMN delivery_state TEXT NOT NULL DEFAULT '';
UPDATE messages SET delivery_state = 'sent' WHERE is_sent = 1;
UPDATE messages SET delivery_state = 'pending' WHERE is_sent = 0;
"#;

/// Each entry is (name, sql). Migrations are applied in order, skipping any
/// whose `name` already appears in the `_migrations` table.

// Migration 019 (card H): attribution for messages sent on the user's behalf.
// `sender_peer_id` still names the conversation owner — the bubble lands on the
// right side and receipts/recalls keep working — while `via` says who drafted
// it: '' = the human, 'assistant' = the built-in assistant, 'ext:<id>' = an
// extension. Older clients ignore the extra wire field, so nothing breaks.
//
// `assistant_actions` is the audit trail: one row per act the user did not type
// himself, written when the act happens, so "who asked for this message" stays
// answerable after the fact.
const MESSAGE_VIA_SQL: &str = r#"
ALTER TABLE messages ADD COLUMN via TEXT NOT NULL DEFAULT '';
CREATE TABLE IF NOT EXISTS assistant_actions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    peer_id TEXT NOT NULL DEFAULT '',
    msg_id TEXT NOT NULL DEFAULT '',
    summary TEXT NOT NULL DEFAULT '',
    at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_assistant_actions_at ON assistant_actions(at);
"#;

// Migration 020 (卡 K): the programs the user registered, and one row per run.
//
// `size` + `mtime` are the fingerprint taken when the file was picked: a file
// replaced afterwards is not the file the user approved, so the run is refused
// once and the row has to be added again. `path` is unique — registering the
// same executable twice would make the panel answer "which one?" for no reason.
const LAUNCH_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS launch_targets (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    path TEXT NOT NULL,
    args TEXT NOT NULL DEFAULT '[]',
    cwd TEXT NOT NULL DEFAULT '',
    size INTEGER NOT NULL DEFAULT 0,
    mtime INTEGER NOT NULL DEFAULT 0,
    added_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_launch_targets_path ON launch_targets(path);

CREATE TABLE IF NOT EXISTS launch_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    target_id INTEGER NOT NULL,
    argv TEXT NOT NULL DEFAULT '[]',
    pid INTEGER NOT NULL DEFAULT 0,
    started_at TEXT NOT NULL DEFAULT (datetime('now')),
    ended_at TEXT NOT NULL DEFAULT '',
    exit_code INTEGER,
    log_path TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_launch_runs_target ON launch_runs(target_id, id DESC);
"#;

const MIGRATIONS: &[(&str, &str)] = &[
    ("001_initial_schema", SCHEMA_SQL),
    ("002_groups_v2", GROUPS_V2_SQL),
    ("003_file_transfer_ids", FILE_TRANSFER_IDS_SQL),
    ("004_known_addresses", KNOWN_ADDRESSES_SQL),
    ("005_pending_deliveries", PENDING_DELIVERIES_SQL),
    ("006_message_folding", MESSAGE_FOLDING_SQL),
    ("007_plugin_system", PLUGIN_SYSTEM_SQL),
    ("008_permission_states", PERMISSION_STATES_SQL),
    ("009_privileged_extensions", PRIVILEGED_EXTENSIONS_SQL),
    ("010_message_recall", MESSAGE_RECALL_SQL),
    ("011_message_mentions", MESSAGE_MENTIONS_SQL),
    ("012_message_delivery_state", MESSAGE_DELIVERY_STATE_SQL),
    ("013_extension_storage", EXTENSION_STORAGE_SQL),
    ("014_permission_layers", PERMISSION_LAYERS_SQL),
    ("015_extension_folders", EXTENSION_FOLDERS_SQL),
    ("016_friend_kind", FRIEND_KIND_SQL),
    ("017_assistant_tasks", ASSISTANT_TASKS_SQL),
    ("018_perm_scopes", PERM_SCOPES_SQL),
    ("019_message_via", MESSAGE_VIA_SQL),
    ("020_launch_targets", LAUNCH_SQL),
    ("021_message_reply_edit", MESSAGE_REPLY_EDIT_SQL),
];

// Migration 018 (卡 E): the circled subset.
//
// `restricted` is a fourth grant state, so the `state` CHECK has to grow a
// value — and SQLite cannot alter a CHECK. The table is rebuilt rather than
// left with a constraint that would reject the new state: a rebuild is the only
// honest way to say "this is allowed now", and it keeps the index.
//
// `perm_scopes` is that circle: one row per (package, permission, item). The
// item is a host rule for `http` (spelled exactly as the manifest declared it,
// so a restriction can only ever narrow what the package asked for) or a
// conversation id for `send:messages*` (a peer id, or a group topic).
const PERM_SCOPES_SQL: &str = r#"
CREATE TABLE plugin_grants_v2 (
    plugin_id TEXT NOT NULL,
    permission TEXT NOT NULL,
    granted_at TEXT NOT NULL DEFAULT (datetime('now')),
    host_version TEXT NOT NULL DEFAULT '',
    state TEXT NOT NULL DEFAULT 'allow'
        CHECK (state IN ('allow', 'ask', 'deny', 'restricted')),
    risk_level TEXT NOT NULL DEFAULT 'low'
        CHECK (risk_level IN ('low', 'medium', 'high', 'critical')),
    PRIMARY KEY (plugin_id, permission)
);
INSERT INTO plugin_grants_v2 (plugin_id, permission, granted_at, host_version, state, risk_level)
    SELECT plugin_id, permission, granted_at, host_version, state, risk_level FROM plugin_grants;
DROP TABLE plugin_grants;
ALTER TABLE plugin_grants_v2 RENAME TO plugin_grants;
CREATE INDEX IF NOT EXISTS idx_plugin_grants_plugin ON plugin_grants(plugin_id);

CREATE TABLE IF NOT EXISTS perm_scopes (
    plugin_id TEXT NOT NULL,
    permission TEXT NOT NULL,
    scope TEXT NOT NULL,
    added_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (plugin_id, permission, scope)
);
CREATE INDEX IF NOT EXISTS idx_perm_scopes_plugin ON perm_scopes(plugin_id);
"#;

// Migration 013 (card 6): per-extension key/value storage.
//
// Why a real table and not a JSON blob: quota enforcement needs to know the
// exact byte size of one key without parsing the whole store, and a delete
// should not rewrite every other key. Scoped by `ext_id` in the primary key,
// so one extension literally cannot address another's rows.
const EXTENSION_STORAGE_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS ext_kv (
    ext_id TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    updated_at TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (ext_id, key)
);
CREATE INDEX IF NOT EXISTS idx_ext_kv_ext ON ext_kv(ext_id);
"#;

// Migration 014 (card 11): permission layering, retro-applied.
//
// `ask` and `deny` behave identically at runtime — there are no prompts — but
// in the UI `ask` reads as "still up for grabs" while the host in fact blocks
// it. So old rows are relabelled to what the new ladder says they already were:
//
//   * write / outside (`send:messages`, `access:network`) → deny (L4)
//   * local (`storage`)                                   → allow (L1)
//   * read (`read:messages`) stays `ask` — that one really is waiting for the
//     user's answer, and enabling keeps being blocked until it is given.
//
// This grants nothing new at runtime: `ask` never allowed anything either.
/// Card 25: folders the user handed to one extension, one row per folder.
///
/// The row **is** the permission: `files:read:common` with no row here opens
/// nothing. `folder` is stored canonical, and every path a package asks for is
/// resolved and prefix-checked against it.
const EXTENSION_FOLDERS_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS extension_folders (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    plugin_id TEXT NOT NULL,
    folder TEXT NOT NULL,
    mode TEXT NOT NULL DEFAULT 'read',
    added_at TEXT NOT NULL DEFAULT (datetime('now')),
    UNIQUE (plugin_id, folder, mode)
);
CREATE INDEX IF NOT EXISTS idx_extension_folders_plugin
    ON extension_folders(plugin_id);
"#;

const PERMISSION_LAYERS_SQL: &str = r#"
UPDATE plugin_grants SET state = 'deny'
    WHERE state = 'ask' AND permission IN ('send:messages', 'access:network');
UPDATE plugin_grants SET state = 'allow'
    WHERE state = 'ask' AND permission = 'storage';
"#;

// Migration 003: link file-transfer messages to their transfer record so the
// recipient can act on (download/decline) a pending offer from the message UI.
const FILE_TRANSFER_IDS_SQL: &str = r#"
ALTER TABLE messages ADD COLUMN transfer_id TEXT NOT NULL DEFAULT '';
CREATE INDEX IF NOT EXISTS idx_file_transfers_peer ON file_transfers(peer_id);
"#;

// Group module v2: role-based groups with a random group secret, signed
// roster operations, expiring invite codes, receipts and op replay history.
// Dev-stage note: legacy groups rows (v1, keyed by invite code) are dropped.
const GROUPS_V2_SQL: &str = r#"
DROP TABLE IF EXISTS group_members;
DROP TABLE IF EXISTS groups;

CREATE TABLE groups (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    announcement TEXT NOT NULL DEFAULT '',
    secret BLOB NOT NULL,
    topic TEXT NOT NULL UNIQUE,
    owner_peer_id TEXT NOT NULL DEFAULT '',
    my_role TEXT NOT NULL DEFAULT 'member',
    roster_version INTEGER NOT NULL DEFAULT 0,
    history_sync_enabled INTEGER NOT NULL DEFAULT 1,
    history_sync_limit INTEGER NOT NULL DEFAULT 50,
    disbanded INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE group_members (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    group_id INTEGER NOT NULL,
    peer_id TEXT NOT NULL,
    username TEXT NOT NULL,
    role TEXT NOT NULL DEFAULT 'member',
    joined_at TEXT NOT NULL DEFAULT (datetime('now')),
    FOREIGN KEY (group_id) REFERENCES groups(id) ON DELETE CASCADE,
    UNIQUE(group_id, peer_id)
);

CREATE TABLE invite_codes (
    group_id INTEGER NOT NULL,
    code TEXT PRIMARY KEY,
    created_by TEXT NOT NULL,
    issued_at TEXT NOT NULL DEFAULT (datetime('now')),
    expires_at TEXT NOT NULL,
    max_uses INTEGER NOT NULL DEFAULT 1,
    used INTEGER NOT NULL DEFAULT 0,
    revoked INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (group_id) REFERENCES groups(id) ON DELETE CASCADE
);

CREATE TABLE group_ops (
    op_id TEXT PRIMARY KEY,
    group_id INTEGER NOT NULL,
    applied_order INTEGER NOT NULL,
    payload TEXT NOT NULL,
    applied_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE group_receipts (
    message_id INTEGER NOT NULL,
    peer_id TEXT NOT NULL,
    received_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (message_id, peer_id)
);

ALTER TABLE messages ADD COLUMN msg_id TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS idx_group_members_group ON group_members(group_id);
CREATE INDEX IF NOT EXISTS idx_group_ops_group ON group_ops(group_id, applied_order);
CREATE INDEX IF NOT EXISTS idx_messages_msg_id ON messages(msg_id);
"#;

// Migration 004: persist peer multiaddresses so cross-network discovery
// survives restarts.  On startup the network loop loads these and seeds the
// endpoint's known addresses, giving a fast-path to reach previously-seen
// peers without waiting for discovery again.
const KNOWN_ADDRESSES_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS known_addresses (
    peer_id TEXT NOT NULL,
    address TEXT NOT NULL,
    source TEXT NOT NULL DEFAULT 'identify',
    last_seen TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (peer_id, address)
);
CREATE INDEX IF NOT EXISTS idx_known_addresses_peer ON known_addresses(peer_id);
"#;

// Migration 005: persist the in-memory deliver_on_connect queue so that
// fire-and-forget requests (friend requests, file offers, encrypted messages)
// survive restarts.  On startup the network loop loads these and replays them.
const PENDING_DELIVERIES_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS pending_deliveries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    peer_id TEXT NOT NULL,
    request_json TEXT NOT NULL,
    msg_id INTEGER,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_pending_deliveries_peer ON pending_deliveries(peer_id);
"#;

// Migration 006: message folding (UI-only hiding of clutter). `is_folded`
// never removes a row — history queries still return folded messages and
// the frontend collapses consecutive runs into a slim placeholder bar.
const MESSAGE_FOLDING_SQL: &str = r#"
ALTER TABLE messages ADD COLUMN is_folded INTEGER NOT NULL DEFAULT 0;
"#;

// Migration 011: @-mentions. `messages.mentions` stores the
// `metadata.mentions` JSON array — @-mentioned Peer IDs (canonical hex)
// and/or the "all" sentinel (@所有人). Drives the bubble's highlighted
// @names and the high-priority (mute-bypassing) desktop notification.
const MESSAGE_MENTIONS_SQL: &str = r#"
ALTER TABLE messages ADD COLUMN mentions TEXT NOT NULL DEFAULT '';
"#;

// Migration 010: message recall. `messages.is_recalled` flags a recalled row
// (the bubble renders as a compact notice; the body is cleared but the row is
// NEVER deleted, so the timeline keeps its shape), `recalled_at` records when.
// `message_recalls` caches recalls whose target message has not arrived yet
// (P2P out-of-order delivery: Recall lands before the original) — the moment
// the original is stored it is flipped to recalled, guaranteeing eventual
// consistency. Rows are dropped once consumed (or superseded).
const MESSAGE_RECALL_SQL: &str = r#"
ALTER TABLE messages ADD COLUMN is_recalled INTEGER NOT NULL DEFAULT 0;
ALTER TABLE messages ADD COLUMN recalled_at TEXT;
CREATE TABLE IF NOT EXISTS message_recalls (
    target_msg_id TEXT PRIMARY KEY,
    chat_id TEXT NOT NULL DEFAULT '',
    chat_type TEXT NOT NULL DEFAULT '',
    sender_peer_id TEXT NOT NULL,
    recalled_at TEXT NOT NULL DEFAULT (datetime('now'))
);
"#;

// Migration 021: quoted replies + edited messages.
// `reply_to` is a JSON snapshot of the quoted message ({msg_id, sender,
// content}) so history stays readable even if the original is later recalled
// or no longer in the loaded page. `is_edited`/`edited_at` drive the small
// "edited" marker on a bubble.
const MESSAGE_REPLY_EDIT_SQL: &str = r#"
ALTER TABLE messages ADD COLUMN reply_to TEXT NOT NULL DEFAULT '';
ALTER TABLE messages ADD COLUMN is_edited INTEGER NOT NULL DEFAULT 0;
ALTER TABLE messages ADD COLUMN edited_at TEXT;
"#;

// Migration 008: three-state permission control (P0-b). Every grant row
// carries the runtime state the host should enforce:
//   * allow — run the host call without asking;
//   * ask   — suspend the plugin (tokio oneshot, 30s timeout) and let the
//             user decide per call via the permission-request dialog;
//   * deny  — refuse at the gate. Permissions with NO row are denied too
//             (absence of a grant has always meant "not granted"), so the
//             install-time subset check keeps its meaning.
// Existing rows default to 'allow': they were explicitly granted at install
// time by the two-step confirm dialog.
const PERMISSION_STATES_SQL: &str = r#"
ALTER TABLE plugin_grants ADD COLUMN state TEXT NOT NULL DEFAULT 'allow'
    CHECK (state IN ('allow', 'ask', 'deny'));
CREATE INDEX IF NOT EXISTS idx_plugin_grants_plugin ON plugin_grants(plugin_id);
"#;

// Migration 007: plugin system registry. `plugins` records every installed
// plugin for this account (files live in the global <data-root>/plugins dir,
// keyed by id), `plugin_grants` the permissions the user granted at install
// time. Plugin messages need no migration — they reuse the existing
// `messages` table with content_type = "plugin:<id>/<type>".
const PLUGIN_SYSTEM_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS plugins (
    id TEXT PRIMARY KEY,
    version TEXT NOT NULL,
    manifest_json TEXT NOT NULL,
    dir TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'disabled',
    installed_at TEXT NOT NULL DEFAULT (datetime('now')),
    fault_note TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS plugin_grants (
    plugin_id TEXT NOT NULL,
    permission TEXT NOT NULL,
    granted_at TEXT NOT NULL DEFAULT (datetime('now')),
    host_version TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (plugin_id, permission)
);
"#;

// Migration 009: privileged extensions (L4) + four-level risk grading.
//   * `plugins.tier`        — 1 (sandbox plugin) or 4 (privileged extension);
//   * `plugins.ext_kind`    — 'plugin' | 'extension';
//   * `plugin_grants.risk_level` — snapshot of the STATIC code-side grading
//     (low/medium/high/critical) so the audit trail shows what the user
//     actually agreed to even if the grading ever changes in a future host;
//   * `ext_fingerprints`    — SHA-256 of every native library and every file
//     in a takeover `dist/` recorded at INSTALL time; activation re-verifies
//     and refuses to run a swapped payload;
//   * `plugin_audit`        — append-only security log of the dangerous
//     moments: installs of critical-granting packages, critical→allow
//     transitions (with the ticket id that authorized them), emergency
//     exits and safe-mode triggers.
const PRIVILEGED_EXTENSIONS_SQL: &str = r#"
ALTER TABLE plugins ADD COLUMN tier INTEGER NOT NULL DEFAULT 1;
ALTER TABLE plugins ADD COLUMN ext_kind TEXT NOT NULL DEFAULT 'plugin';
ALTER TABLE plugin_grants ADD COLUMN risk_level TEXT NOT NULL DEFAULT 'low'
    CHECK (risk_level IN ('low', 'medium', 'high', 'critical'));
CREATE TABLE IF NOT EXISTS ext_fingerprints (
    plugin_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('native-lib', 'ui-dist', 'package')),
    path TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    bytes INTEGER NOT NULL,
    recorded_at TEXT NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (plugin_id, path)
);
CREATE TABLE IF NOT EXISTS plugin_audit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    plugin_id TEXT NOT NULL,
    action TEXT NOT NULL,
    detail TEXT NOT NULL DEFAULT '',
    at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_plugin_audit_plugin ON plugin_audit(plugin_id, at);
"#;

// Migration 016 (卡 A): contact kind. The local assistant is stored as an
// ordinary accepted friend row — that is what makes the whole chat surface
// (session, wallpaper, quoting, search, unread) work without a single special
// case. `kind` is the only marker that separates it from a real peer, and it
// is a persisted classification, not a lookup of the "assistant peer" setting:
// the frontend must be able to badge a row that arrives in a friend list
// snapshot, without knowing any account-level secret.
const FRIEND_KIND_SQL: &str = r#"
ALTER TABLE friends ADD COLUMN kind TEXT NOT NULL DEFAULT 'friend'
    CHECK (kind IN ('friend', 'assistant'));
"#;

// Migration 017 (卡 B): assistant scheduled tasks.
//
// Two tables, because they answer two different questions:
//   * assistant_tasks     — "下一次该在什么时候、现在是什么状态"（可变，一行一个任务）
//   * assistant_task_runs — "这一班到底处理过没有"（只增不改，run_key 主键）
//
// The run log is what makes catch-up idempotent: a crash between "message sent"
// and "next_run_at advanced" replays into a primary-key conflict instead of a
// duplicate message. `state` carries the persisted 待处理 flag (`pending`) plus
// how many runs were missed, so a restart still shows the same pending work.
const ASSISTANT_TASKS_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS assistant_tasks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL DEFAULT '',
    chat_id TEXT NOT NULL,
    chat_type TEXT NOT NULL DEFAULT 'direct',
    prompt TEXT NOT NULL,
    schedule TEXT NOT NULL,
    next_run_at TEXT NOT NULL,
    last_run_at TEXT,
    state TEXT NOT NULL DEFAULT 'active'
        CHECK (state IN ('active', 'pending', 'paused', 'done')),
    missed INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_assistant_tasks_state ON assistant_tasks(state, next_run_at);
CREATE TABLE IF NOT EXISTS assistant_task_runs (
    run_key TEXT PRIMARY KEY,
    task_id TEXT NOT NULL,
    planned_at TEXT NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('sent', 'skipped')),
    at TEXT NOT NULL DEFAULT (datetime('now'))
);
"#;

// ---------------------------------------------------------------------------
// Database
// ---------------------------------------------------------------------------

pub struct Database {
    conn: Mutex<Connection>,
}

// Safety: the Mutex serialises all access, so Database is safe to share.
unsafe impl Send for Database {}
unsafe impl Sync for Database {}

impl Database {
    /// Open (or create) a database at the given path and run pending
    /// migrations.
    pub fn new(path: &Path) -> Result<Self> {
        info!(?path, "Opening database");

        let conn = Connection::open(path)?;

        // Pragmas – must be set on every connection open.
        conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        conn.execute_batch("PRAGMA foreign_keys=ON;")?;
        debug!("Pragmas applied (WAL, foreign_keys)");

        let db = Self {
            conn: Mutex::new(conn),
        };
        db.run_migrations()?;

        Ok(db)
    }

    /// Convenience constructor: ensure the parent directory of the given path
    /// exists (typically `crate::db_path()`), then open the database there.
    pub fn init(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Self::new(db_path)
    }

    // -----------------------------------------------------------------------
    // Migrations
    // -----------------------------------------------------------------------

    fn run_migrations(&self) -> Result<()> {
        let conn = self.conn.lock().expect("db mutex poisoned");

        // Ensure the bookkeeping table exists.
        conn.execute_batch(MIGRATION_TABLE_SQL)?;

        for &(name, sql) in MIGRATIONS {
            let already_applied: bool = conn
                .prepare("SELECT COUNT(*) FROM _migrations WHERE name = ?1")?
                .query_row(params![name], |row| row.get::<_, i64>(0))
                .map(|c| c > 0)?;

            if already_applied {
                debug!(name, "Migration already applied, skipping");
                continue;
            }

            info!(name, "Applying migration");
            conn.execute_batch(sql).map_err(|e| {
                DbError::Migration(format!("Failed to apply {name}: {e}"))
            })?;
            conn.execute(
                "INSERT INTO _migrations (name) VALUES (?1)",
                params![name],
            )?;
            info!(name, "Migration applied successfully");
        }

        Ok(())
    }

    // -----------------------------------------------------------------------
    // Generic helpers
    // -----------------------------------------------------------------------

    /// Execute a statement that modifies rows. Returns the number of rows
    /// changed.
    pub fn execute(&self, sql: &str, params: &[&dyn ToSql]) -> Result<usize> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        let n = conn.execute(sql, params)?;
        Ok(n)
    }

    /// Execute a statement and return the `last_insert_rowid`.
    pub fn insert(&self, sql: &str, params: &[&dyn ToSql]) -> Result<i64> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        conn.execute(sql, params)?;
        Ok(conn.last_insert_rowid())
    }

    /// Query exactly one row, mapping it with `f`.
    pub fn query_row<T>(
        &self,
        sql: &str,
        params: &[&dyn ToSql],
        f: impl FnOnce(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<T> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        let val = conn.query_row(sql, params, f)?;
        Ok(val)
    }

    /// Query all rows, collecting them via the mapping closure.
    pub fn query_all<T>(
        &self,
        sql: &str,
        params: &[&dyn ToSql],
        f: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        let mut stmt = conn.prepare(sql)?;
        let rows = stmt.query_map(params, f)?;
        let mut results = Vec::new();
        for row in rows {
            results.push(row?);
        }
        Ok(results)
    }

    /// Check whether a row exists for the given query.
    pub fn exists(&self, sql: &str, params: &[&dyn ToSql]) -> Result<bool> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        let count: i64 = conn.query_row(sql, params, |row| row.get(0))?;
        Ok(count > 0)
    }

    /// Run raw SQL batch (no params). Useful for pragma re-application or
    /// vacuum.
    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        conn.execute_batch(sql)?;
        Ok(())
    }

    /// Run `f` on the raw connection inside a single IMMEDIATE transaction.
    /// Any `Err` returned by `f` (or a failing COMMIT) rolls every statement
    /// back — the database is left exactly as it was. Used by the config
    /// import apply path (B1/D9: one transaction, all-or-nothing).
    pub fn transaction<T>(
        &self,
        f: impl FnOnce(&Connection) -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        let conn = self.conn.lock().expect("db mutex poisoned");
        conn.execute_batch("BEGIN IMMEDIATE").map_err(|e| e.to_string())?;
        match f(&conn) {
            Ok(v) => {
                conn.execute_batch("COMMIT").map_err(|e| {
                    let _ = conn.execute_batch("ROLLBACK");
                    e.to_string()
                })?;
                Ok(v)
            }
            Err(e) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    // -----------------------------------------------------------------------
    // Known peer addresses
    // -----------------------------------------------------------------------

    /// Upsert a peer's multiaddress (e.g. from identify or mDNS).
    pub fn save_peer_address(&self, peer_id: &str, address: &str, source: &str) {
        let _ = self.execute(
            "INSERT INTO known_addresses (peer_id, address, source, last_seen)
             VALUES (?1, ?2, ?3, datetime('now'))
             ON CONFLICT(peer_id, address) DO UPDATE SET
                 last_seen = datetime('now'), source = excluded.source",
            &[&peer_id, &address, &source],
        );
    }

    /// Load all known addresses for a peer.
    pub fn load_peer_addresses(&self, peer_id: &str) -> Vec<String> {
        self.query_all(
            "SELECT address FROM known_addresses WHERE peer_id = ?1 ORDER BY last_seen DESC",
            &[&peer_id],
            |r| r.get::<_, String>(0),
        )
        .unwrap_or_default()
    }

    /// Load all known peer addresses (peer_id, address) for startup seeding.
    pub fn load_all_known_addresses(&self) -> Vec<(String, String)> {
        self.query_all(
            "SELECT peer_id, address FROM known_addresses ORDER BY last_seen DESC",
            &[],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .unwrap_or_default()
    }

    /// Prune addresses older than 30 days to avoid unbounded growth.
    pub fn prune_stale_addresses(&self) {
        let _ = self.execute(
            "DELETE FROM known_addresses WHERE last_seen < datetime('now', '-30 days')",
            &[],
        );
    }

    // -----------------------------------------------------------------------
    // Pending deliveries (deliver_on_connect persistence)
    // -----------------------------------------------------------------------

    /// Persist a queued request so it survives restarts.  `msg_id` is the
    /// local database row id for chat messages (used for idempotent marking).
    pub fn save_pending_delivery(&self, peer_id: &str, request_json: &str, msg_id: Option<i64>) {
        let _ = self.execute(
            "INSERT INTO pending_deliveries (peer_id, request_json, msg_id) VALUES (?1, ?2, ?3)",
            &[&peer_id, &request_json, &msg_id],
        );
    }

    /// Load all pending deliveries grouped by peer.
    pub fn load_pending_deliveries(&self) -> Vec<(String, String, Option<i64>)> {
        self.query_all(
            "SELECT peer_id, request_json, msg_id FROM pending_deliveries ORDER BY id ASC",
            &[],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<i64>>(2)?)),
        )
        .unwrap_or_default()
    }

    /// Remove a specific pending delivery after successful send.
    pub fn remove_pending_delivery(&self, peer_id: &str, request_json: &str) {
        let _ = self.execute(
            "DELETE FROM pending_deliveries WHERE peer_id = ?1 AND request_json = ?2",
            &[&peer_id, &request_json],
        );
    }

    /// Clear all pending deliveries for a peer (e.g. after flushing).
    pub fn clear_pending_deliveries_for(&self, peer_id: &str) {
        let _ = self.execute(
            "DELETE FROM pending_deliveries WHERE peer_id = ?1",
            &[&peer_id],
        );
    }

    /// Replace a peer's persisted pending deliveries with the given requests
    /// (used when removing entries that were already flushed).
    pub fn save_pending_delivery_filtered(&self, peer_id: &str, requests: &[crate::network::WireRequest]) {
        let _ = self.execute(
            "DELETE FROM pending_deliveries WHERE peer_id = ?1",
            &[&peer_id],
        );
        for req in requests {
            if let Ok(json) = serde_json::to_string(req) {
                self.save_pending_delivery(peer_id, &json, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_addresses_persist_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "cchat-db-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");

        {
            let db = Database::new(&path).unwrap();
            db.save_peer_address("12D3KooWP1", "/ip4/10.0.0.1/tcp/4001", "identify");
            db.save_peer_address("12D3KooWP1", "/ip6/::1/tcp/4002", "mdns");
            db.save_peer_address("12D3KooWP2", "/ip4/10.0.0.2/tcp/4001", "relay");

            let addrs1 = db.load_peer_addresses("12D3KooWP1");
            assert_eq!(addrs1.len(), 2);
            assert!(addrs1.contains(&"/ip4/10.0.0.1/tcp/4001".to_string()));
            assert!(addrs1.contains(&"/ip6/::1/tcp/4002".to_string()));

            let all = db.load_all_known_addresses();
            assert_eq!(all.len(), 3);
        }

        // Reopen: data must survive a restart (simulates the DB being closed
        // and the app relaunched).
        {
            let db = Database::new(&path).unwrap();
            let addrs1 = db.load_peer_addresses("12D3KooWP1");
            assert_eq!(addrs1.len(), 2);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn permission_layers_migration_relabels_old_ask_rows() {
        // Reproduce an old database: 013 applied, grants still defaulted to
        // `ask`, and 014 not yet recorded. Re-running the batch on top must
        // relabel by the new ladder without inventing a grant.
        let dir = std::env::temp_dir().join(format!(
            "cchat-db-layers-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("layers.db");
        let db = Database::new(&path).unwrap();
        db.execute_batch(
            "INSERT INTO plugins (id, version, manifest_json, dir, state, tier, ext_kind)
             VALUES ('cc.old', '1.0.0', '{}', '/t/x', 'disabled', 1, 'extension');
             INSERT INTO plugin_grants (plugin_id, permission, host_version, state, risk_level) VALUES
                 ('cc.old', 'send:messages', '0.9.0', 'ask', 'high'),
                 ('cc.old', 'access:network', '0.9.0', 'ask', 'high'),
                 ('cc.old', 'storage', '0.9.0', 'ask', 'low'),
                 ('cc.old', 'read:messages', '0.9.0', 'ask', 'medium');",
        )
        .unwrap();
        db.execute_batch(PERMISSION_LAYERS_SQL).unwrap();

        let states: Vec<(String, String)> = db
            .query_all(
                "SELECT permission, state FROM plugin_grants WHERE plugin_id='cc.old' ORDER BY permission",
                &[],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .unwrap();
        assert_eq!(
            states,
            vec![
                ("access:network".to_string(), "deny".to_string()),
                ("read:messages".to_string(), "ask".to_string()),
                ("send:messages".to_string(), "deny".to_string()),
                ("storage".to_string(), "allow".to_string()),
            ],
            "L4 → deny, L3 stays ask, L1 → allow"
        );
    }

    #[test]
    fn perm_scopes_migration_keeps_grants_and_widens_the_check() {
        // 018 rebuilds `plugin_grants` to allow a fourth state. Two things must
        // survive that: the rows (a rebuild that loses grants would silently
        // revoke every permission on upgrade) and the constraint (a state the
        // host would honour must be storable, garbage must not).
        let dir = std::env::temp_dir().join(format!(
            "cchat-db-scopes-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::new(&dir.join("scopes.db")).unwrap();
        db.execute_batch(
            "INSERT INTO plugin_grants (plugin_id, permission, host_version, state, risk_level) VALUES
                 ('cc.old', 'http', '0.9.0', 'allow', 'high'),
                 ('cc.old', 'storage', '0.9.0', 'ask', 'low');",
        )
        .unwrap();

        // Re-run the rebuild on top of existing rows, which is exactly what an
        // upgrading database does.
        db.execute_batch(PERM_SCOPES_SQL).unwrap();

        let states: Vec<(String, String)> = db
            .query_all(
                "SELECT permission, state FROM plugin_grants ORDER BY permission",
                &[],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .unwrap();
        assert_eq!(
            states,
            vec![
                ("http".to_string(), "allow".to_string()),
                ("storage".to_string(), "ask".to_string()),
            ],
            "the rebuild must carry every grant across untouched"
        );

        db.execute(
            "UPDATE plugin_grants SET state = 'restricted' WHERE permission = 'http'",
            &[],
        )
        .unwrap();
        assert!(
            db.execute(
                "UPDATE plugin_grants SET state = 'maybe' WHERE permission = 'storage'",
                &[],
            )
            .is_err(),
            "garbage states still fail the CHECK"
        );

        // And the circle table takes the same shape an install would write.
        db.execute(
            "INSERT INTO perm_scopes (plugin_id, permission, scope) VALUES ('cc.old', 'http', 'https://a.example')",
            &[],
        )
        .unwrap();
        assert!(
            db.execute(
                "INSERT INTO perm_scopes (plugin_id, permission, scope) VALUES ('cc.old', 'http', 'https://a.example')",
                &[],
            )
            .is_err(),
            "the same item twice is one item"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
